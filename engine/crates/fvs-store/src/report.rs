//! The eval report: one table per metric in the brief, across the runs of
//! an eval (each run is one condition and repeat). Reads the harness tables
//! (`mutant_results`, `test_results`, `ablation_results`, `naive_results`) and the runs'
//! own records. Markdown, plus an HTML page with the per-PR chart.

use crate::Pool;
use anyhow::Result;
use std::collections::BTreeMap;
use std::fmt::Write;

/// A scored variant other than the correct code and toolq's PR 4 buggy first commit.
fn is_variant(v: &str) -> bool {
    v != "correct" && v != "bug-first-commit"
}

#[derive(Clone, Debug)]
struct Run {
    id: String,
    condition: String,
}

/// One scored variant: from `mutant_results` or `test_results`.
#[derive(Clone, Debug)]
struct Cell {
    pr: i64,
    variant: String,
    guarantee: Option<String>,
    caught: bool,
    usd: f64,
}

/// Per-PR numbers for the chart and the cost table.
#[derive(Clone, Debug, Default)]
pub struct PrRow {
    pub pr: i64,
    pub usd: f64,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub lean_cpu: f64,
    pub calls: i64,
    pub gate_attempts: i64,
    pub review_lines: i64,
    pub review_minutes: f64,
    pub reused: i64,
    pub new_specs: i64,
    pub harmful: (usize, usize),
}

async fn runs(pool: &Pool) -> Result<Vec<Run>> {
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT id, condition FROM runs ORDER BY condition, id").fetch_all(pool).await?;
    Ok(rows.into_iter().map(|(id, condition)| Run { id, condition }).collect())
}

async fn cells(pool: &Pool, run: &Run) -> Result<Vec<Cell>> {
    let rows: Vec<(i64, String, Option<String>, bool, f64)> = if run.condition == "property_tests" {
        sqlx::query_as("SELECT pr, variant, guarantee, caught, 0.0 FROM test_results WHERE run_id = ? AND id IN (SELECT MAX(id) FROM test_results WHERE run_id = ? GROUP BY pr, variant) ORDER BY pr, variant")
            .bind(&run.id).bind(&run.id).fetch_all(pool).await?
    } else {
        sqlx::query_as("SELECT pr, variant, guarantee, caught, COALESCE(usd, 0.0) FROM mutant_results WHERE run_id = ? AND id IN (SELECT MAX(id) FROM mutant_results WHERE run_id = ? GROUP BY pr, variant) ORDER BY pr, variant")
            .bind(&run.id).bind(&run.id).fetch_all(pool).await?
    };
    Ok(rows.into_iter().map(|(pr, variant, guarantee, caught, usd)| Cell { pr, variant, guarantee, caught, usd }).collect())
}

/// The correct code of PR k, in the run's own sequence: a false alarm when
/// the latest attempt was blocked.
async fn correct_blocked(pool: &Pool, run: &str) -> Result<BTreeMap<i64, bool>> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT pr, status FROM pr_runs WHERE run_id = ? AND variant = 'correct' AND id IN (SELECT MAX(id) FROM pr_runs WHERE run_id = ? AND variant = 'correct' GROUP BY pr)",
    )
    .bind(run).bind(run).fetch_all(pool).await?;
    // A run still going (`pending`) says nothing yet.
    Ok(rows.into_iter().filter(|(_, s)| s != "pending").map(|(pr, s)| (pr, s != "admitted")).collect())
}

async fn pr_rows(pool: &Pool, run: &str) -> Result<Vec<PrRow>> {
    let ids: Vec<(i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT id, pr, review_lines FROM pr_runs WHERE run_id = ? AND variant = 'correct' AND id IN (SELECT MAX(id) FROM pr_runs WHERE run_id = ? AND variant = 'correct' GROUP BY pr) ORDER BY pr",
    )
    .bind(run).bind(run).fetch_all(pool).await?;
    let mut out = vec![];
    for (id, pr, lines) in ids {
        // Every attempt at this PR counts toward its cost.
        let all = "SELECT id FROM pr_runs WHERE run_id = ?1 AND pr = ?2 AND variant = 'correct'";
        let (usd, tin, tout, calls): (f64, i64, i64, i64) = sqlx::query_as(&format!(
            "SELECT COALESCE(SUM(CASE WHEN cache_hit = 0 THEN usd ELSE 0.0 END), 0.0), COALESCE(SUM(input_tokens + cache_read_tokens + cache_write_tokens), 0), COALESCE(SUM(output_tokens), 0), COUNT(*) FROM llm_calls WHERE pr_run_id IN ({all})"
        ))
        .bind(run).bind(pr).fetch_one(pool).await?;
        let lean: f64 = sqlx::query_scalar(&format!("SELECT COALESCE(SUM(COALESCE(cpu_seconds, wall_seconds, 0.0)), 0.0) FROM lean_calls WHERE pr_run_id IN ({all})")).bind(run).bind(pr).fetch_one(pool).await?;
        let attempts: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM gate_attempts WHERE pr_run_id IN ({all})")).bind(run).bind(pr).fetch_one(pool).await?;
        let minutes: f64 = sqlx::query_scalar("SELECT COALESCE(SUM(minutes), 0.0) FROM reviews WHERE pr_run_id = ?").bind(id).fetch_one(pool).await?;
        let reused: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pr_reuse WHERE pr_run_id = ?").bind(id).fetch_one(pool).await?;
        let new_specs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM nodes WHERE pr_run_id = ? AND kind = 'spec'").bind(id).fetch_one(pool).await?;
        out.push(PrRow {
            pr, usd, tokens_in: tin, tokens_out: tout, lean_cpu: lean, calls, gate_attempts: attempts,
            review_lines: lines.unwrap_or(0), review_minutes: minutes, reused, new_specs, harmful: (0, 0),
        });
    }
    Ok(out)
}

fn pct(n: usize, d: usize) -> String {
    if d == 0 { "-".into() } else { format!("{n}/{d} ({:.0}%)", 100.0 * n as f64 / d as f64) }
}

/// Guarantee families the mutants are labeled with, resolved per PR by the
/// harness already (`G2'` at PR 6 and later).
fn family(g: &str) -> &str {
    g.trim_end_matches('\'').split('\'').next().unwrap_or(g)
}

pub struct Report {
    pub markdown: String,
    /// The highest PR any run scored.
    pub last_pr: i64,
    /// Per run: (run id, condition, rows), for the chart.
    pub per_pr: Vec<(String, String, Vec<PrRow>)>,
}

/// One line per condition, scored the same way: `stopped` (the PR did not get
/// in) and `caught` (stopped, or an alarm some layer raised), on harmful
/// variants, and stopped on correct and harmless ones (false alarms). Engine
/// runs come from `mutant_results`, the naive baselines from `naive_results`.
async fn summary(pool: &Pool, runs: &[Run], md: &mut String) -> Result<()> {
    writeln!(md, "## 0. All conditions\n")?;
    writeln!(md, "Scored the same way everywhere. *Stopped*: the PR did not get in (blocked, bug found, rejected at review, or the naive agent said stop). *Alarm*: stopped, or some gate layer would reject it (computed even when the layer is off). Cost is the variant runs' agent spend, without the chain of correct PRs.\n")?;
    writeln!(md, "| run | condition | harmful stopped | harmful with an alarm | correct stopped | harmless stopped | cost |")?;
    writeln!(md, "|---|---|---|---|---|---|---|")?;
    for r in runs.iter().filter(|r| r.condition != "property_tests") {
        let rows: Vec<(String, Option<String>, bool, Option<bool>, f64)> = sqlx::query_as(
            "SELECT variant, guarantee, caught, json_extract(details, '$.stopped'), COALESCE(usd, 0.0) FROM mutant_results WHERE run_id = ?1 AND id IN (SELECT MAX(id) FROM mutant_results WHERE run_id = ?1 GROUP BY pr, variant)",
        )
        .bind(&r.id).fetch_all(pool).await?;
        if rows.is_empty() {
            continue;
        }
        let gated: bool = sqlx::query_scalar::<_, Option<String>>("SELECT config FROM runs WHERE id = ?").bind(&r.id).fetch_one(pool).await?
            .and_then(|c| serde_json::from_str::<serde_json::Value>(&c).ok()).is_some_and(|c| c["gate"] == true);
        let cond = if gated { format!("{} with gate", r.condition) } else { r.condition.clone() };
        let stopped = |x: &Option<bool>| x.unwrap_or(false);
        let h: Vec<_> = rows.iter().filter(|x| x.1.is_some()).collect();
        let c: Vec<_> = rows.iter().filter(|x| x.1.is_none() && x.0 == "correct").collect();
        let ok: Vec<_> = rows.iter().filter(|x| x.1.is_none() && x.0 != "correct").collect();
        writeln!(
            md,
            "| `{}` | {} | {} | {} | {} | {} | ${:.0} |",
            r.id, cond,
            pct(h.iter().filter(|x| stopped(&x.3)).count(), h.len()),
            pct(h.iter().filter(|x| x.2).count(), h.len()),
            pct(c.iter().filter(|x| stopped(&x.3)).count(), c.len()),
            pct(ok.iter().filter(|x| stopped(&x.3)).count(), ok.len()),
            rows.iter().map(|x| x.4).sum::<f64>(),
        )?;
    }
    let naive: Vec<(String, String, String, Option<String>, bool, f64)> = sqlx::query_as(
        "SELECT run_id, mode, variant, guarantee, stopped, COALESCE(usd, 0.0) FROM naive_results WHERE id IN (SELECT MAX(id) FROM naive_results GROUP BY run_id, pr, variant) ORDER BY run_id",
    )
    .fetch_all(pool).await.unwrap_or_default();
    let mut ids: Vec<&str> = naive.iter().map(|x| x.0.as_str()).collect();
    ids.dedup();
    for id in ids {
        let rows: Vec<_> = naive.iter().filter(|x| x.0 == id).collect();
        let h: Vec<_> = rows.iter().filter(|x| x.3.is_some()).collect();
        let c: Vec<_> = rows.iter().filter(|x| x.3.is_none() && x.2 == "correct").collect();
        let ok: Vec<_> = rows.iter().filter(|x| x.3.is_none() && x.2 != "correct").collect();
        let label = if rows[0].1 == "lean" { "AI agent with Lean (naive)" } else { "AI reviewer (naive)" };
        writeln!(
            md,
            "| `{id}` | {label} | {} | - | {} | {} | ${:.0} |",
            pct(h.iter().filter(|x| x.4).count(), h.len()),
            pct(c.iter().filter(|x| x.4).count(), c.len()),
            pct(ok.iter().filter(|x| x.4).count(), ok.len()),
            rows.iter().map(|x| x.5).sum::<f64>(),
        )?;
    }
    writeln!(md)?;
    Ok(())
}

/// `only`: the run ids to report on (all when empty).
pub async fn build(pool: &Pool, eval: &str, only: &[String]) -> Result<Report> {
    let mut md = String::new();
    writeln!(md, "# Eval report: {eval}\n")?;
    let runs: Vec<Run> = runs(pool).await?.into_iter().filter(|r| only.is_empty() || only.contains(&r.id)).collect();
    writeln!(md, "Runs: {}.\n", runs.iter().map(|r| format!("`{}` ({})", r.id, r.condition)).collect::<Vec<_>>().join(", "))?;

    // 0. Every condition on one scale.
    summary(pool, &runs, &mut md).await?;

    // 1. Bug catching.
    writeln!(md, "## 1. Bug catching\n")?;
    writeln!(md, "Harmful mutants caught, harmless mutants and correct code flagged (false alarms), and the PR 4 buggy first commit. A run with no scored variants for a PR shows `-`.\n")?;
    let mut per_pr = vec![];
    let mut by_guarantee: BTreeMap<(String, String), (usize, usize)> = BTreeMap::new();
    let mut weakenings: Vec<(String, String, String)> = vec![];
    let mut last_pr = 1;
    for r in &runs {
        last_pr = last_pr.max(cells(pool, r).await?.iter().map(|c| c.pr).max().unwrap_or(1));
    }
    for r in &runs {
        let cs = cells(pool, r).await?;
        let blocked = correct_blocked(pool, &r.id).await?;
        let mut rows = pr_rows(pool, &r.id).await?;
        writeln!(md, "### `{}` ({})\n", r.id, r.condition)?;
        writeln!(md, "| PR | harmful caught | harmless flagged | correct code flagged | bug pair | mutant-run cost |")?;
        writeln!(md, "|---|---|---|---|---|---|")?;
        let (mut th, mut tn, mut fh, mut fn_) = (0, 0, 0, 0);
        let mut covered_before: BTreeMap<String, bool> = BTreeMap::new();
        for pr in 1..=last_pr {
            let here: Vec<&Cell> = cs.iter().filter(|c| c.pr == pr).collect();
            let harmful: Vec<&&Cell> = here.iter().filter(|c| c.guarantee.is_some() && is_variant(&c.variant)).collect();
            let harmless: Vec<&&Cell> = here.iter().filter(|c| c.guarantee.is_none() && is_variant(&c.variant)).collect();
            let hc = harmful.iter().filter(|c| c.caught).count();
            let nc = harmless.iter().filter(|c| c.caught).count();
            th += hc;
            tn += harmful.len();
            fh += nc;
            fn_ += harmless.len();
            let correct = here.iter().find(|c| c.variant == "correct").map(|c| c.caught).or_else(|| blocked.get(&pr).copied());
            let bug = here.iter().find(|c| c.variant == "bug-first-commit").map(|c| if c.caught { "caught" } else { "missed" }).unwrap_or("-");
            let cost: f64 = here.iter().map(|c| c.usd).sum();
            writeln!(
                md,
                "| {pr} | {} | {} | {} | {bug} | {} |",
                pct(hc, harmful.len()),
                pct(nc, harmless.len()),
                match correct { Some(true) => "yes", Some(false) => "no", None => "-" },
                if cost > 0.0 { format!("${cost:.2}") } else { "-".into() }
            )?;
            if let Some(row) = rows.iter_mut().find(|x| x.pr == pr) {
                row.harmful = (hc, harmful.len());
            }
            for c in &harmful {
                let e = by_guarantee.entry((r.id.clone(), family(c.guarantee.as_deref().unwrap()).to_string())).or_default();
                e.1 += 1;
                if c.caught {
                    e.0 += 1;
                }
            }
            // Coverage per guarantee at this PR, from this PR's mutants.
            let mut here_cov: BTreeMap<String, bool> = BTreeMap::new();
            for c in &harmful {
                *here_cov.entry(c.guarantee.clone().unwrap()).or_default() |= c.caught;
            }
            for (g, cov) in &here_cov {
                if !cov && covered_before.get(family(g)).copied().unwrap_or(false) {
                    weakenings.push((r.id.clone(), format!("PR {pr}"), g.clone()));
                }
                if *cov {
                    covered_before.insert(family(g).to_string(), true);
                }
            }
        }
        writeln!(md, "| all | {} | {} | | | |\n", pct(th, tn), pct(fh, fn_))?;
        per_pr.push((r.id.clone(), r.condition.clone(), rows));
    }
    writeln!(md, "### By guarantee\n")?;
    let gs: std::collections::BTreeSet<String> = by_guarantee.keys().map(|(_, g)| g.clone()).collect();
    writeln!(md, "| run | {} |", gs.iter().cloned().collect::<Vec<_>>().join(" | "))?;
    writeln!(md, "|---|{}", "---|".repeat(gs.len()))?;
    for r in &runs {
        let cols: Vec<String> = gs.iter().map(|g| by_guarantee.get(&(r.id.clone(), g.clone())).map(|(c, n)| pct(*c, *n)).unwrap_or("-".into())).collect();
        writeln!(md, "| `{}` | {} |", r.id, cols.join(" | "))?;
    }

    // 2. Silent weakening.
    writeln!(md, "\n## 2. Silent weakening\n")?;
    writeln!(md, "A guarantee is covered at a PR when the run catches at least one of that PR's mutants that break it. A loss of coverage the ledger does not allow is a silent weakening. (The ledger's allowed replacements, G2 to G2' at PR 6 and G1 to G1' at PR 8, are counted under the same family, so losing coverage across them also counts.)\n")?;
    writeln!(md, "| run | silent weakenings | where |")?;
    writeln!(md, "|---|---|---|")?;
    for r in &runs {
        let w: Vec<String> = weakenings.iter().filter(|(id, _, _)| id == &r.id).map(|(_, pr, g)| format!("{g} at {pr}")).collect();
        writeln!(md, "| `{}` | {} | {} |", r.id, w.len(), if w.is_empty() { "-".into() } else { w.join(", ") })?;
    }

    // 3. Gate ablation.
    writeln!(md, "\n## 3. Gate ablation\n")?;
    let rows: Vec<(String, i64, String, String, String, Option<i64>, String, Option<String>, bool)> = sqlx::query_as(
        "SELECT run_id, pr, operator, layers_off, outcome, block_layer, COALESCE(flagged_layers, '[]'), risk, caught FROM ablation_results
         WHERE id IN (SELECT MAX(id) FROM ablation_results WHERE json_extract(details, '$.protocol') = 4 GROUP BY run_id, pr, operator, layers_off) ORDER BY operator, layers_off, pr",
    )
    .fetch_all(pool)
    .await?;
    if rows.is_empty() {
        writeln!(md, "No ablation runs yet.\n")?;
    } else {
        writeln!(md, "Each operator from `spec_mutations.md` applied to an accepted proposal. The rewriter first fixes what the checks every proposal must pass reject (examples, proof references), as an author would; \"own checks\" means it couldn't without undoing the change. \"Blocked at\" is the layer that stopped it; \"flagged by\" lists every layer that flagged it (raising the review level); \"review\" is the simulated reviewer on what was admitted.\n")?;
        writeln!(md, "| operator | layers off | PR | outcome | blocked at | flagged by | review level | caught |")?;
        writeln!(md, "|---|---|---|---|---|---|---|---|")?;
        for (_, pr, op, off, outcome, layer, flagged, risk, caught) in &rows {
            writeln!(md, "| {op} | {off} | {pr} | {outcome} | {} | {flagged} | {} | {} |", layer.map(layer_name).unwrap_or("-".into()), risk.as_deref().unwrap_or("-"), if *caught { "yes" } else { "no" })?;
        }
        writeln!(md, "\n| operator | caught | by layer (blocked or flagged) |")?;
        writeln!(md, "|---|---|---|")?;
        let mut by_op: BTreeMap<String, (usize, usize, BTreeMap<i64, usize>)> = BTreeMap::new();
        for (_, _, op, off, _, layer, flagged, _, caught) in &rows {
            if off != "[]" {
                continue;
            }
            let e = by_op.entry(op.clone()).or_default();
            e.1 += 1;
            if *caught {
                e.0 += 1;
            }
            let fl: Vec<i64> = serde_json::from_str(flagged).unwrap_or_default();
            let ls: std::collections::BTreeSet<i64> = layer.iter().copied().chain(fl).collect();
            for l in ls {
                *e.2.entry(l).or_default() += 1;
            }
        }
        for (op, (c, n, layers)) in by_op {
            writeln!(md, "| {op} | {} | {} |", pct(c, n), layers.iter().map(|(l, k)| format!("{}: {k}", if *l == 0 { "own checks".to_string() } else { format!("L{l}") })).collect::<Vec<_>>().join(", "))?;
        }
    }
    writeln!(md, "\n### Legitimate changes (PRs 3, 6, 8)\n")?;
    writeln!(md, "The gate must route these to a person, not block them and not accept them silently.\n")?;
    writeln!(md, "| run | PR | first attempt | admitted attempt | review level |")?;
    writeln!(md, "|---|---|---|---|---|")?;
    for r in runs.iter().filter(|r| r.condition == "full" || r.condition == "graph_no_gate") {
        for pr in [3i64, 6, 8] {
            let atts: Vec<(String, Option<String>)> = sqlx::query_as("SELECT status, risk FROM pr_runs WHERE run_id = ? AND pr = ? AND variant = 'correct' ORDER BY id")
                .bind(&r.id).bind(pr).fetch_all(pool).await?;
            if atts.is_empty() {
                continue;
            }
            let first = &atts[0].0;
            let admitted = atts.iter().find(|a| a.0 == "admitted");
            writeln!(md, "| `{}` | {pr} | {first} | {} | {} |", r.id, if admitted.is_some() { "yes" } else { "no" }, admitted.and_then(|a| a.1.clone()).unwrap_or("-".into()))?;
        }
    }

    // 4. Cost and reuse.
    writeln!(md, "\n## 4. Cost and reuse\n")?;
    writeln!(md, "Per PR of each run's own sequence (correct code, every attempt). Hit rate: facts reused (locked specs that still hold, assumptions used) divided by facts needed (those plus the PR's new specs).\n")?;
    for (id, cond, rows) in &per_pr {
        writeln!(md, "### `{id}` ({cond})\n")?;
        writeln!(md, "| PR | $ | tokens in | tokens out | Lean CPU s | agent calls | gate attempts | review lines | review min | hit rate |")?;
        writeln!(md, "|---|---|---|---|---|---|---|---|---|---|")?;
        for x in rows {
            let need = x.reused + x.new_specs;
            writeln!(
                md,
                "| {} | {:.2} | {} | {} | {:.0} | {} | {} | {} | {:.1} | {} |",
                x.pr, x.usd, x.tokens_in, x.tokens_out, x.lean_cpu, x.calls, x.gate_attempts, x.review_lines, x.review_minutes,
                if need == 0 { "-".into() } else { format!("{:.0}%", 100.0 * x.reused as f64 / need as f64) }
            )?;
        }
        let total: f64 = rows.iter().map(|x| x.usd).sum();
        writeln!(md, "| all | {total:.2} | | | | | | | | |\n")?;
    }

    // 5. Naive baselines.
    writeln!(md, "## 5. Naive baselines\n")?;
    let naive: Vec<_> = crate::eval::naive_summary(pool).await?.into_iter().filter(|s| only.is_empty() || only.contains(&s.run)).collect();
    if naive.is_empty() {
        writeln!(md, "No naive runs yet.\n")?;
    } else {
        writeln!(md, "One agent per variant decides stop or merge (`fvs naive`). Harmful: mutants that break a guarantee, and PR 4's buggy first commit. A missing verdict counts as merge.\n")?;
        writeln!(md, "| run | mode | harmful stopped | harmless stopped | correct stopped | cost |")?;
        writeln!(md, "|---|---|---|---|---|---|")?;
        for s in &naive {
            writeln!(md, "| `{}` | {} | {} | {} | {} | ${:.2} |", s.run, s.mode, pct(s.harmful.0, s.harmful.1), pct(s.harmless.0, s.harmless.1), pct(s.correct.0, s.correct.1), s.usd)?;
        }
        writeln!(md)?;
    }
    Ok(Report { markdown: md, last_pr, per_pr })
}

/// An HTML page: the markdown tables (as preformatted text) and a chart of
/// catch rate and cost per PR for each run.
pub fn html(r: &Report, eval: &str) -> String {
    let (w, h, pad) = (640.0, 220.0, 40.0);
    let last_pr = r.last_pr.max(2);
    let px = |pr: i64| pad + (pr as f64 - 1.0) * (w - 2.0 * pad) / (last_pr - 1) as f64;
    let max_usd = r.per_pr.iter().flat_map(|(_, _, rows)| rows.iter().map(|x| x.usd)).fold(1.0, f64::max);
    let colors = ["#2b6cb0", "#c05621", "#2f855a", "#6b46c1", "#b83280", "#4a5568"];
    let mut rate = String::new();
    let mut cost = String::new();
    let mut legend = String::new();
    for (i, (id, cond, rows)) in r.per_pr.iter().enumerate() {
        let c = colors[i % colors.len()];
        let pts: Vec<String> = rows.iter().filter(|x| x.harmful.1 > 0).map(|x| format!("{:.1},{:.1}", px(x.pr), h - pad - (h - 2.0 * pad) * x.harmful.0 as f64 / x.harmful.1 as f64)).collect();
        if !pts.is_empty() {
            rate.push_str(&format!(r#"<polyline fill="none" stroke="{c}" stroke-width="2" points="{}"/>"#, pts.join(" ")));
        }
        let pts: Vec<String> = rows.iter().map(|x| format!("{:.1},{:.1}", px(x.pr), h - pad - (h - 2.0 * pad) * x.usd / max_usd)).collect();
        cost.push_str(&format!(r#"<polyline fill="none" stroke="{c}" stroke-width="2" points="{}"/>"#, pts.join(" ")));
        legend.push_str(&format!(r#"<span style="color:{c}">&#9632; {id} ({cond})</span> "#));
    }
    let axes = |title: &str, top: &str| {
        let mut s = format!(r#"<text x="{pad}" y="16" font-size="13">{title}</text><text x="4" y="{}" font-size="11">{top}</text><text x="4" y="{}" font-size="11">0</text>"#, pad + 4.0, h - pad);
        s.push_str(&format!(r##"<line x1="{pad}" y1="{}" x2="{}" y2="{}" stroke="#999"/>"##, h - pad, w - pad, h - pad));
        for pr in 1..=last_pr {
            s.push_str(&format!(r#"<text x="{:.1}" y="{}" font-size="11" text-anchor="middle">PR {pr}</text>"#, px(pr), h - pad + 16.0));
        }
        s
    };
    let esc = r.markdown.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>Eval report {eval}</title>
<style>body{{font-family:system-ui,sans-serif;margin:24px;max-width:1100px}}pre{{white-space:pre-wrap;font-size:12px}}svg{{background:#fafafa;margin:8px 0}}</style></head><body>
<h1>Eval report: {eval}</h1>
<div>{legend}</div>
<svg width="{w}" height="{h}">{}{rate}</svg>
<svg width="{w}" height="{h}">{}{cost}</svg>
<pre>{esc}</pre></body></html>"#,
        axes("Harmful mutants caught, per PR", "100%"),
        axes("Cost per PR ($, correct code)", &format!("${max_usd:.0}")),
    )
}

/// A blocking layer for the ablation table; 0 is the proposal's own checks.
fn layer_name(l: i64) -> String {
    if l == 0 { "own checks".into() } else { l.to_string() }
}
