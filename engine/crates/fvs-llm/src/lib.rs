//! Model calls through headless Claude Code (`claude -p`), each run inside its
//! own workspace folder with file tools confined to it.
//!
//! Isolation flags:
//! - `--restricted`: ignores user/project settings and confines file tools to
//!   the working directory (plus `--add-dir`); Bash only if named in `--tools`.
//! - `--safe-mode`, `--strict-mcp-config`: no CLAUDE.md, skills, plugins, hooks or MCP servers.
//! - Bash may run only the exact commands in `AgentReq::allowed_commands`;
//!   `--permission-prompts none` denies everything else. `"*"` in the list
//!   allows every command except git and `AgentReq::denied_commands`.
//! - `AgentReq::sandbox`: the whole session (and every command it runs) under
//!   macOS `sandbox-exec`, unable to read files in the denied folders.
//!
//! **Cache.** The key is the model, prompt, tool settings, repeat index and
//! the hash of every file in the workspace. A hit restores the files the
//! original call wrote and returns its saved result; the call's original cost
//! is kept but counted as not spent again. Repeat runs of an experiment use
//! different repeat indexes, so they never share answers.

pub mod audit;

/// The only tools an agent may have: file tools confined to its workspace,
/// and Bash limited to exact commands. No web tools, no MCP servers.
pub const ALLOWED_TOOLS: &[&str] = &["Read", "Write", "Edit", "Glob", "Grep", "Bash"];

/// Model for every condition (drafting, proving, baselines, back-translation).
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";

use anyhow::{bail, Context, Result};
use fvs_core::Cost;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct AgentReq {
    pub workspace: PathBuf,
    pub prompt: String,
    pub model: String,
    /// Continue an earlier session (feedback rounds).
    pub resume: Option<String>,
    /// Extra folders the agent may read.
    pub add_dirs: Vec<PathBuf>,
    /// Exact shell commands the agent may run (e.g. the check tool). `"*"`
    /// allows every command (except git and `denied_commands`).
    pub allowed_commands: Vec<String>,
    /// Commands to block, as permission patterns without `Bash(...)`, e.g. `lake:*`.
    pub denied_commands: Vec<String>,
    /// Folders the session may not read, with exceptions inside them.
    pub sandbox: Option<ReadSandbox>,
    /// Environment for the agent's process (inherited by the check tool).
    pub env: Vec<(String, String)>,
    pub max_usd: f64,
    pub timeout: Duration,
    pub repeat: u32,
    /// Where the full event stream is saved.
    pub log_path: PathBuf,
    /// For a fork of a run: (the fork's run folder, the original's). Files are
    /// hashed for the cache key as if the fork's path were the original's, so
    /// a fork replays the original run's calls (the lakefile names the run folder).
    pub key_alias: Option<(String, String)>,
}

/// Read limits for a session that may run any command. The paths should be
/// canonical (macOS resolves `/tmp` to `/private/tmp` before checking).
#[derive(Clone, Debug, Default)]
pub struct ReadSandbox {
    pub deny: Vec<PathBuf>,
    /// Folders or files inside a denied folder the session may still read.
    pub allow: Vec<PathBuf>,
}

impl ReadSandbox {
    /// A `sandbox-exec` profile: everything allowed, except reading file
    /// contents or listing folders under `deny`, unless under `allow` (the
    /// last matching rule wins). File metadata stays readable, so paths resolve.
    pub fn profile(&self) -> String {
        let q = |p: &PathBuf| format!("(subpath \"{}\")", p.display().to_string().replace('\\', "\\\\").replace('"', "\\\""));
        let mut s = "(version 1)\n(allow default)\n".to_string();
        if !self.deny.is_empty() {
            s += &format!("(deny file-read-data {})\n", self.deny.iter().map(q).collect::<Vec<_>>().join(" "));
        }
        if !self.allow.is_empty() {
            s += &format!("(allow file-read-data {})\n", self.allow.iter().map(q).collect::<Vec<_>>().join(" "));
        }
        s
    }
}

/// The `--allowedTools` and `--disallowedTools` lists for Bash.
pub fn bash_permissions(allowed: &[String], denied: &[String]) -> (Vec<String>, Vec<String>) {
    let allow = allowed.iter().map(|c| if c == "*" { "Bash".to_string() } else { format!("Bash({c})") }).collect();
    // Read-only commands run without approval inside the workspace, and git is
    // one of them. The workspace has no history the agent needs (diff.patch has it).
    let mut deny = vec!["Bash(git:*)".to_string(), "Bash(git *)".to_string()];
    deny.extend(denied.iter().map(|c| format!("Bash({c})")));
    (allow, deny)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AgentOut {
    pub session_id: String,
    pub result_text: String,
    pub ok: bool,
    pub num_turns: u64,
    pub cost: Cost,
    pub cache_key: String,
    pub cache_hit: bool,
    pub audit: audit::Audit,
}

/// Saved with each cache entry.
#[derive(Serialize, Deserialize)]
struct Entry {
    out: AgentOut,
    /// Workspace files the call created or changed (copies kept in `files/`).
    written: Vec<String>,
    deleted: Vec<String>,
}

#[derive(Clone)]
pub struct Runner {
    pub cache_dir: PathBuf,
    /// The `claude` binary; tests point this at a fake.
    pub claude_bin: String,
}

impl Runner {
    pub fn new(cache_dir: PathBuf) -> Runner {
        let claude_bin = std::env::var("FVS_CLAUDE_BIN").unwrap_or_else(|_| "claude".into());
        Runner { cache_dir, claude_bin }
    }

    /// Whether `run` would answer `req` from the cache (so no session runs).
    pub fn is_cached(&self, req: &AgentReq) -> Result<bool> {
        let key = cache_key(req, &hash_tree(&req.workspace, req.key_alias.as_ref())?);
        Ok(self.cache_dir.join(&key).join("entry.json").is_file())
    }

    pub fn run(&self, req: &AgentReq) -> Result<AgentOut> {
        let before = hash_tree(&req.workspace, req.key_alias.as_ref())?;
        let key = cache_key(req, &before);
        let entry_dir = self.cache_dir.join(&key);
        if entry_dir.join("entry.json").is_file() {
            return restore(&entry_dir, req);
        }
        let mut out = self.call(req)?;
        out.cache_key = key;
        if out.ok {
            let after = hash_tree(&req.workspace, req.key_alias.as_ref())?;
            save(&entry_dir, req, &before, &after, &out)?;
        }
        Ok(out)
    }

    fn call(&self, req: &AgentReq) -> Result<AgentOut> {
        no_git_above(&req.workspace)?;
        let mut cmd = match &req.sandbox {
            Some(sb) => {
                let mut c = Command::new("sandbox-exec");
                c.arg("-p").arg(sb.profile()).arg(&self.claude_bin);
                c
            }
            None => Command::new(&self.claude_bin),
        };
        cmd.current_dir(&req.workspace)
            .arg("-p")
            .args(["--model", &req.model])
            .args(["--output-format", "stream-json", "--verbose"])
            .args(["--restricted", "--safe-mode", "--strict-mcp-config"])
            .args(["--tools", if req.allowed_commands.is_empty() { "Read,Write,Edit,Glob,Grep" } else { "Read,Write,Edit,Glob,Grep,Bash" }])
            .args(["--permission-mode", "acceptEdits"])
            .args(["--permission-prompts", "none"])
            .args(["--max-budget-usd", &format!("{:.2}", req.max_usd)]);
        if !req.allowed_commands.is_empty() {
            let (allow, deny) = bash_permissions(&req.allowed_commands, &req.denied_commands);
            cmd.arg("--allowedTools").args(allow);
            cmd.arg("--disallowedTools").args(deny);
        }
        for d in &req.add_dirs {
            cmd.arg("--add-dir").arg(d);
        }
        if let Some(s) = &req.resume {
            cmd.args(["--resume", s]);
        }
        cmd.envs(req.env.iter().map(|(k, v)| (k, v)));
        // Second layer: git may not look for a repository above the workspace.
        if let Some(parent) = req.workspace.parent() {
            cmd.env("GIT_CEILING_DIRECTORIES", parent);
        }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(d) = req.log_path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(req.log_path.with_extension("prompt.txt"), &req.prompt)?;
        let t0 = Instant::now();
        let mut child = cmd.spawn().with_context(|| format!("starting {}", self.claude_bin))?;
        child.stdin.take().unwrap().write_all(req.prompt.as_bytes())?;
        let stdout = child.stdout.take().unwrap();
        let pid = child.id();
        let timeout = req.timeout;
        let watchdog = std::thread::spawn(move || {
            let start = Instant::now();
            while start.elapsed() < timeout {
                std::thread::sleep(Duration::from_millis(500));
                if Command::new("kill").args(["-0", &pid.to_string()]).stderr(Stdio::null()).status().map(|s| !s.success()).unwrap_or(true) {
                    return false;
                }
            }
            let _ = Command::new("kill").args(["-TERM", &pid.to_string()]).status();
            true
        });
        let mut log = std::fs::File::create(&req.log_path)?;
        let mut events = vec![];
        for line in BufReader::new(stdout).lines() {
            let line = line?;
            writeln!(log, "{line}")?;
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                events.push(v);
            }
        }
        let status = child.wait()?;
        let timed_out = watchdog.join().unwrap_or(false);
        let mut out = parse_result(&events);
        out.cost.wall_seconds = t0.elapsed().as_secs_f64();
        out.audit = audit::audit(&events, &req.workspace, &req.add_dirs, &req.allowed_commands);
        let bad = out.audit.forbidden_tools();
        if out.audit.tools.is_empty() || !bad.is_empty() {
            // Not cached (ok = false): the session could have reached outside the workspace.
            out.ok = false;
            out.result_text = format!("refused: session tools {:?}, forbidden {:?}", out.audit.tools, bad);
        } else if timed_out {
            out.ok = false;
            out.result_text = format!("timeout after {:?}", req.timeout);
        } else if !status.success() && out.session_id.is_empty() {
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                std::io::Read::read_to_string(&mut e, &mut err)?;
            }
            bail!("claude failed ({status}): {err}");
        }
        Ok(out)
    }
}

/// Read session id, final text, turns and cost from the stream's events.
fn parse_result(events: &[Value]) -> AgentOut {
    let mut out = AgentOut::default();
    for e in events {
        if let Some(s) = e.get("session_id").and_then(|s| s.as_str()) {
            out.session_id = s.to_string();
        }
        if e.get("type").and_then(|t| t.as_str()) == Some("result") {
            out.ok = !e.get("is_error").and_then(|b| b.as_bool()).unwrap_or(true);
            out.result_text = e.get("result").and_then(|r| r.as_str()).unwrap_or("").to_string();
            out.num_turns = e.get("num_turns").and_then(|n| n.as_u64()).unwrap_or(0);
            out.cost.usd = e.get("total_cost_usd").and_then(|n| n.as_f64()).unwrap_or(0.0);
            if let Some(u) = e.get("usage") {
                let n = |k: &str| u.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
                out.cost.input_tokens = n("input_tokens");
                out.cost.output_tokens = n("output_tokens");
                out.cost.cache_read_tokens = n("cache_read_input_tokens");
                out.cost.cache_write_tokens = n("cache_creation_input_tokens");
            }
        }
    }
    // No result event (the session was killed, e.g. at the timeout): count the
    // tokens from each assistant message instead. The dollar cost stays 0,
    // since only the result event carries it.
    if out.cost.input_tokens + out.cost.output_tokens + out.cost.cache_read_tokens == 0 {
        let mut seen = std::collections::BTreeSet::new();
        for e in events {
            if e.get("type").and_then(|t| t.as_str()) != Some("assistant") {
                continue;
            }
            let m = &e["message"];
            let id = m.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string();
            if !id.is_empty() && !seen.insert(id) {
                continue;
            }
            if let Some(u) = m.get("usage") {
                let n = |k: &str| u.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
                out.cost.input_tokens += n("input_tokens");
                out.cost.output_tokens += n("output_tokens");
                out.cost.cache_read_tokens += n("cache_read_input_tokens");
                out.cost.cache_write_tokens += n("cache_creation_input_tokens");
            }
        }
    }
    out
}

/// sha256 of every file under `dir`, by relative path.
fn hash_tree(dir: &Path, alias: Option<&(String, String)>) -> Result<BTreeMap<String, String>> {
    fn walk(root: &Path, dir: &Path, alias: Option<&(String, String)>, out: &mut BTreeMap<String, String>) -> Result<()> {
        for e in std::fs::read_dir(dir)? {
            let p = e?.path();
            let name = p.file_name().unwrap().to_string_lossy();
            if name == ".git" || name == ".lake" {
                continue;
            }
            if p.is_dir() {
                walk(root, &p, alias, out)?;
            } else {
                let rel = p.strip_prefix(root)?.to_string_lossy().into_owned();
                let mut bytes = std::fs::read(&p)?;
                if let Some((from, to)) = alias {
                    if let Ok(text) = std::str::from_utf8(&bytes) {
                        if text.contains(from.as_str()) {
                            bytes = text.replace(from.as_str(), to).into_bytes();
                        }
                    }
                }
                out.insert(rel, hex::encode(Sha256::digest(&bytes)));
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, alias, &mut out)?;
    Ok(out)
}

fn cache_key(req: &AgentReq, files: &BTreeMap<String, String>) -> String {
    let mut h = Sha256::new();
    let mut field = |s: &str| {
        h.update((s.len() as u64).to_le_bytes());
        h.update(s.as_bytes());
    };
    field("fvs-agent-v1");
    field(&req.model);
    field(&req.prompt);
    field(req.resume.as_deref().unwrap_or(""));
    field(&req.repeat.to_string());
    field(&format!("{:.2}", req.max_usd));
    for c in &req.allowed_commands {
        field(c);
    }
    // Only when set, so keys made before the field existed still match.
    for c in &req.denied_commands {
        field(&format!("deny {c}"));
    }
    for d in &req.add_dirs {
        field(&d.display().to_string());
    }
    for (p, hash) in files {
        field(p);
        field(hash);
    }
    hex::encode(h.finalize())
}

fn save(dir: &Path, req: &AgentReq, before: &BTreeMap<String, String>, after: &BTreeMap<String, String>, out: &AgentOut) -> Result<()> {
    let tmp = dir.with_extension("tmp");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("files"))?;
    let written: Vec<String> = after.iter().filter(|(p, h)| before.get(*p) != Some(h)).map(|(p, _)| p.clone()).collect();
    let deleted: Vec<String> = before.keys().filter(|p| !after.contains_key(*p)).cloned().collect();
    for p in &written {
        let dst = tmp.join("files").join(p);
        std::fs::create_dir_all(dst.parent().unwrap())?;
        std::fs::copy(req.workspace.join(p), dst)?;
    }
    std::fs::copy(&req.log_path, tmp.join("transcript.jsonl"))?;
    let entry = Entry { out: out.clone(), written, deleted };
    std::fs::write(tmp.join("entry.json"), serde_json::to_string_pretty(&entry)?)?;
    let _ = std::fs::remove_dir_all(dir);
    std::fs::rename(&tmp, dir)?;
    Ok(())
}

fn restore(dir: &Path, req: &AgentReq) -> Result<AgentOut> {
    let entry: Entry = serde_json::from_str(&std::fs::read_to_string(dir.join("entry.json"))?)?;
    for p in &entry.written {
        let dst = req.workspace.join(p);
        std::fs::create_dir_all(dst.parent().unwrap())?;
        std::fs::copy(dir.join("files").join(p), dst)?;
    }
    for p in &entry.deleted {
        let _ = std::fs::remove_file(req.workspace.join(p));
    }
    if let Some(d) = req.log_path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::copy(dir.join("transcript.jsonl"), &req.log_path)?;
    let mut out = entry.out;
    out.cache_hit = true;
    Ok(out)
}

/// Refuse to start an agent in a folder from which git finds a repository: the
/// folder itself, or any folder above it (such as the fvs checkout, whose history
/// holds the answer key).
pub fn no_git_above(ws: &Path) -> Result<()> {
    let o = Command::new("git").arg("-C").arg(ws).args(["rev-parse", "--absolute-git-dir"]).env_remove("GIT_CEILING_DIRECTORIES").env_remove("GIT_DIR").output()?;
    if o.status.success() {
        bail!(
            "refusing to run an agent in {}: git finds the repository {} from there, and its history may hold held-out files",
            ws.display(),
            String::from_utf8_lossy(&o.stdout).trim()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_a_workspace_that_can_see_a_git_repo() {
        let d = tempfile::tempdir().unwrap();
        let ws = d.path().join("a/ws");
        std::fs::create_dir_all(&ws).unwrap();
        no_git_above(&ws).unwrap();
        // A repository above the workspace, like the fvs checkout above runs/.
        assert!(Command::new("git").arg("-C").arg(d.path()).args(["init", "-q"]).status().unwrap().success());
        let e = no_git_above(&ws).unwrap_err().to_string();
        assert!(e.contains("refusing to run an agent"), "{e}");
    }

    /// A fake `claude` that writes a file into the workspace and prints a result event.
    fn fake_claude(dir: &Path) -> String {
        let p = dir.join("fake-claude.sh");
        std::fs::write(
            &p,
            r#"#!/bin/sh
cat > /dev/null
echo "spec $(date +%s%N)" > Spec.lean
echo '{"type":"system","subtype":"init","session_id":"s1","tools":["Read","Write"],"mcp_servers":[]}'
echo '{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"file_path":"/etc/passwd"}}]}}'
echo '{"type":"result","is_error":false,"result":"done","num_turns":2,"total_cost_usd":0.25,"usage":{"input_tokens":10,"output_tokens":5},"session_id":"s1"}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        p.display().to_string()
    }

    fn req(ws: &Path, logs: &Path, repeat: u32) -> AgentReq {
        AgentReq {
            workspace: ws.to_path_buf(),
            prompt: "write a spec".into(),
            model: "claude-sonnet-5-5".into(),
            resume: None,
            add_dirs: vec![],
            allowed_commands: vec![],
            denied_commands: vec![],
            sandbox: None,
            env: vec![],
            max_usd: 1.0,
            timeout: Duration::from_secs(30),
            repeat,
            log_path: logs.join(format!("call{repeat}.jsonl")),
            key_alias: None,
        }
    }

    #[test]
    fn caches_and_restores() {
        let d = tempfile::tempdir().unwrap();
        let ws = d.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("ticket.md"), "R1").unwrap();
        let mut r = Runner::new(d.path().join("cache"));
        r.claude_bin = fake_claude(d.path());

        let a = r.run(&req(&ws, &d.path().join("logs"), 0)).unwrap();
        assert!(a.ok && !a.cache_hit);
        assert_eq!(a.cost.usd, 0.25);
        assert_eq!(a.audit.outside_workspace.len(), 1, "reading /etc/passwd should be flagged");
        let first = std::fs::read_to_string(ws.join("Spec.lean")).unwrap();

        // Same workspace as before the first call -> cache hit restores the same file.
        std::fs::remove_file(ws.join("Spec.lean")).unwrap();
        let b = r.run(&req(&ws, &d.path().join("logs"), 0)).unwrap();
        assert!(b.cache_hit);
        assert_eq!(b.cache_key, a.cache_key);
        assert_eq!(std::fs::read_to_string(ws.join("Spec.lean")).unwrap(), first);

        // A different repeat index never shares an answer.
        std::fs::remove_file(ws.join("Spec.lean")).unwrap();
        let c = r.run(&req(&ws, &d.path().join("logs"), 1)).unwrap();
        assert!(!c.cache_hit);
    }

    #[test]
    fn star_allows_every_command_but_git_and_the_denied_ones() {
        let (allow, deny) = bash_permissions(&["*".into(), "/x/fvs-lean".into()], &["lake:*".into(), "lake *".into()]);
        assert_eq!(allow, vec!["Bash", "Bash(/x/fvs-lean)"]);
        assert_eq!(deny, vec!["Bash(git:*)", "Bash(git *)", "Bash(lake:*)", "Bash(lake *)"]);
        let (allow, deny) = bash_permissions(&["/x/fvs-check model".into()], &[]);
        assert_eq!(allow, vec!["Bash(/x/fvs-check model)"]);
        assert_eq!(deny, vec!["Bash(git:*)", "Bash(git *)"]);
    }

    #[test]
    fn sandbox_blocks_reads_outside_the_allowed_paths() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("secret")).unwrap();
        std::fs::create_dir_all(root.join("ok")).unwrap();
        std::fs::write(root.join("secret/key"), "answer").unwrap();
        std::fs::write(root.join("ok/file"), "fine").unwrap();
        let sb = ReadSandbox { deny: vec![root.clone()], allow: vec![root.join("ok")] };
        let run = |what: &str| Command::new("sandbox-exec").arg("-p").arg(sb.profile()).args(["cat", what]).output().unwrap();
        let ok = run(&root.join("ok/file").display().to_string());
        assert_eq!(String::from_utf8_lossy(&ok.stdout), "fine");
        let no = run(&root.join("secret/key").display().to_string());
        assert!(!no.status.success() && no.stdout.is_empty());
    }

    #[test]
    fn audit_does_not_list_commands_when_all_are_allowed() {
        let ev: Vec<Value> = vec![serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"python3 x.py"}}]}})];
        assert_eq!(audit::audit(&ev, Path::new("/w"), &[], &["*".into()]).other_commands.len(), 0);
        assert_eq!(audit::audit(&ev, Path::new("/w"), &[], &["ls".into()]).other_commands, vec!["python3 x.py"]);
    }
}
