//! Reveal the event vocabulary one PR at a time: a line ending in
//! `-- @since N` is dropped from the copy for PRs before N.

pub fn strip_since(src: &str, pr: u32) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.split_inclusive('\n') {
        if since(line).is_some_and(|n| n > pr) {
            continue;
        }
        out.push_str(line);
    }
    out
}

/// Drop entries of a YAML list (each starting with `- id:`) whose `since:` is
/// later than `pr`. Text outside the entries (the header) is kept.
pub fn strip_since_yaml(src: &str, pr: u32) -> String {
    let mut out = String::new();
    let mut entry = String::new();
    let flush = |entry: &mut String, out: &mut String| {
        let since = entry.lines().find_map(|l| l.trim().strip_prefix("since:").and_then(|v| v.trim().parse::<u32>().ok()));
        if since.map_or(true, |n| n <= pr) {
            out.push_str(entry);
        }
        entry.clear();
    };
    for line in src.split_inclusive('\n') {
        if line.starts_with("- id:") {
            flush(&mut entry, &mut out);
        }
        if entry.is_empty() && !line.starts_with("- id:") {
            out.push_str(line);
        } else {
            entry.push_str(line);
        }
    }
    flush(&mut entry, &mut out);
    out
}

fn since(line: &str) -> Option<u32> {
    let t = line.trim_end();
    let i = t.rfind("-- @since ")?;
    t[i + "-- @since ".len()..].trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Words that name a feature, by the PR that adds it.
    const FEATURES: &[(u32, &[&str])] = &[
        (4, &["retr", "requeue"]),
        (5, &["batch"]),
        (6, &["priorit", "heap"]),
        (7, &["group", "callback"]),
        (8, &["queuefull", "max_pending", "maxpending", "put_many", "why.full", "| full"]),
        (10, &["dispatcher", "inbox"]),
    ];

    /// Every interface file, stripped for each PR, mentions no feature of a later PR
    /// (in code or comments). Revision 3 found `WF.lean` mentioning group calls.
    #[test]
    fn interface_reveals_no_later_feature() {
        let dir = fvs_core::Paths::discover().unwrap().bench().join("interface");
        let files = [("Toolq/Events.lean", false), ("Toolq/WF.lean", false), ("assumptions.yaml", true)];
        for pr in 1..=crate::Bench::new(&fvs_core::Paths::discover().unwrap().bench()).pr_count() {
            for (f, yaml) in files {
                let src = std::fs::read_to_string(dir.join(f)).unwrap();
                let text = if yaml { strip_since_yaml(&src, pr) } else { strip_since(&src, pr) }.to_lowercase();
                for (from, words) in FEATURES.iter().filter(|(from, _)| *from > pr) {
                    for w in *words {
                        let at = text.lines().find(|l| l.contains(w));
                        assert!(at.is_none(), "PR {pr} copy of {f} mentions `{w}` (a PR {from} feature): {}", at.unwrap());
                    }
                }
            }
        }
    }

    #[test]
    fn keeps_lines_up_to_the_pr() {
        let src = "inductive Opt where\n  | retries (k : Nat)  -- @since 4\n  | priority (p : Int)  -- @since 6\n  deriving Repr\n";
        assert_eq!(strip_since(src, 1), "inductive Opt where\n  deriving Repr\n");
        assert_eq!(strip_since(src, 4), "inductive Opt where\n  | retries (k : Nat)  -- @since 4\n  deriving Repr\n");
        assert_eq!(strip_since(src, 8), src);
    }

    #[test]
    fn assumptions_revealed_per_pr() {
        let src = include_str!("../../../../toolq-bench/interface/assumptions.yaml");
        let pr1 = strip_since_yaml(src, 1);
        assert!(pr1.contains("Lock.atomic") && pr1.contains("Attribute.atomic"));
        assert!(!pr1.contains("Heapq") && !pr1.contains("callbacks") && !pr1.contains("heap"));
        assert!(strip_since_yaml(src, 6).contains("Heapq.order"));
        assert!(!strip_since_yaml(src, 6).contains("Future.callbacks"));
        assert_eq!(strip_since_yaml(src, 8), src);
    }

    #[test]
    fn real_vocabulary_hides_later_features() {
        let src = include_str!("../../../../toolq-bench/interface/Toolq/Events.lean");
        let pr1 = strip_since(src, 1);
        for word in ["retries", "priority", "group", "Group", "full", "Full", "requeue", "workers (n", "batch", "maxPending", "put_many"] {
            assert!(!pr1.contains(word), "PR 1 copy mentions {word}");
        }
        assert!(pr1.contains("created"));
        assert!(strip_since(src, 3).contains("workers (n") && !strip_since(src, 3).contains("batchSize"));
        assert!(strip_since(src, 7).contains("groupAccepted"));
        assert!(!strip_since(src, 7).contains("full"));
    }
}
