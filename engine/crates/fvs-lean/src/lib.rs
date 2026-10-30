//! Lean, driven through a pool of REPL processes (leanprover-community/repl,
//! JSON over stdin/stdout). Every process runs under `tools/memcap.py`.

pub mod hygiene;

use anyhow::{anyhow, bail, Context, Result};
use fvs_core::Paths;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Deserialize)]
pub struct Pos {
    pub line: u64,
    pub column: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Message {
    pub severity: String,
    pub data: String,
    pub pos: Option<Pos>,
}

/// Answer to one command.
#[derive(Clone, Debug)]
pub struct ReplOut {
    pub messages: Vec<Message>,
    pub has_sorry: bool,
    pub env: Option<u64>,
    pub cpu_seconds: f64,
    pub wall_seconds: f64,
    pub raw: Value,
}

impl ReplOut {
    pub fn errors(&self) -> Vec<&Message> {
        self.messages.iter().filter(|m| m.severity == "error").collect()
    }
    pub fn ok(&self) -> bool {
        self.errors().is_empty() && !self.has_sorry
    }
    pub fn infos(&self) -> Vec<&str> {
        self.messages.iter().filter(|m| m.severity == "info").map(|m| m.data.as_str()).collect()
    }
}

#[derive(Clone, Debug)]
pub struct PoolConfig {
    /// Lean package whose imports the commands use (its `.lake` must be built).
    pub package: PathBuf,
    /// Run once in each new process; later commands start from its environment.
    pub header: String,
    pub size: usize,
    pub mem_gb: f64,
}

struct Repl {
    child: Child,
    stdin: ChildStdin,
    out: Receiver<String>,
    /// Process group of the REPL itself (memcap starts it in its own session).
    pgid: Option<u32>,
    base_env: u64,
}

impl Repl {
    fn spawn(paths: &Paths, cfg: &PoolConfig, timeout: Duration) -> Result<Repl> {
        let repl = paths.repl_bin();
        if !repl.is_file() {
            bail!("no REPL at {}; build it with `lake build` in .toolchain/repl", repl.display());
        }
        let cmd = format!("cd {} && exec lake env {}", sh_quote(&cfg.package), sh_quote(&repl));
        let mut child = Command::new("python3")
            .arg(paths.memcap())
            .args(["--gb", &cfg.mem_gb.to_string(), "--", &cmd])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .context("starting the Lean REPL")?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            // Responses are JSON objects separated by blank lines.
            let mut buf = String::new();
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    if !buf.trim().is_empty() && tx.send(std::mem::take(&mut buf)).is_err() {
                        break;
                    }
                } else {
                    buf.push_str(&line);
                    buf.push('\n');
                }
            }
            if !buf.trim().is_empty() {
                let _ = tx.send(buf);
            }
        });
        let mut r = Repl { child, stdin, out: rx, pgid: None, base_env: 0 };
        let first = r.send(&json!({ "cmd": cfg.header }), timeout)?;
        r.pgid = child_of(r.child.id());
        if !first.ok() {
            r.kill();
            bail!("REPL header failed: {:?}", first.errors());
        }
        r.base_env = first.env.ok_or_else(|| anyhow!("REPL header returned no env"))?;
        Ok(r)
    }

    fn send(&mut self, req: &Value, timeout: Duration) -> Result<ReplOut> {
        let cpu0 = self.pgid.map(group_cpu_seconds).unwrap_or(0.0);
        let t0 = Instant::now();
        writeln!(self.stdin, "{}\n", req)?;
        self.stdin.flush()?;
        let text = match self.out.recv_timeout(timeout) {
            Ok(t) => t,
            Err(RecvTimeoutError::Timeout) => bail!("timeout after {:?}", timeout),
            Err(RecvTimeoutError::Disconnected) => bail!("REPL exited"),
        };
        let raw: Value = serde_json::from_str(&text).with_context(|| format!("bad REPL output: {text}"))?;
        let messages: Vec<Message> = raw
            .get("messages")
            .map(|m| serde_json::from_value(m.clone()))
            .transpose()?
            .unwrap_or_default();
        let has_sorry = raw.get("sorries").and_then(|s| s.as_array()).is_some_and(|a| !a.is_empty());
        if let Some(msg) = raw.get("message").and_then(|m| m.as_str()) {
            // The REPL reports its own failures (bad JSON, unknown env) this way.
            bail!("REPL error: {msg}");
        }
        Ok(ReplOut {
            env: raw.get("env").and_then(|e| e.as_u64()),
            messages,
            has_sorry,
            cpu_seconds: self.pgid.map(group_cpu_seconds).unwrap_or(0.0) - cpu0,
            wall_seconds: t0.elapsed().as_secs_f64(),
            raw,
        })
    }

    fn kill(&mut self) {
        // SIGTERM lets memcap kill the REPL's process group too.
        let _ = Command::new("kill").args(["-TERM", &self.child.id().to_string()]).status();
        let _ = self.child.wait();
    }
}

impl Drop for Repl {
    fn drop(&mut self) {
        self.kill();
    }
}

/// A fixed-size pool. A process that times out or crashes is killed and
/// replaced on the next request.
pub struct ReplPool {
    paths: Paths,
    cfg: PoolConfig,
    idle: Mutex<(Vec<Repl>, usize)>, // (idle processes, processes alive)
    freed: Condvar,
    pub start_timeout: Duration,
}

impl ReplPool {
    pub fn new(paths: Paths, cfg: PoolConfig) -> ReplPool {
        ReplPool { paths, cfg, idle: Mutex::new((vec![], 0)), freed: Condvar::new(), start_timeout: Duration::from_secs(600) }
    }

    fn checkout(&self) -> Result<Repl> {
        let mut g = self.idle.lock().unwrap();
        loop {
            if let Some(r) = g.0.pop() {
                return Ok(r);
            }
            if g.1 < self.cfg.size {
                g.1 += 1;
                drop(g);
                return Repl::spawn(&self.paths, &self.cfg, self.start_timeout).inspect_err(|_| {
                    self.idle.lock().unwrap().1 -= 1;
                    self.freed.notify_one();
                });
            }
            g = self.freed.wait(g).unwrap();
        }
    }

    /// Run `cmd` in the environment left by the header.
    pub fn run(&self, cmd: &str, timeout: Duration) -> Result<ReplOut> {
        self.send(cmd, true, timeout)
    }

    /// Run a whole file (it may start with `import`) in a new environment.
    pub fn run_file(&self, src: &str, timeout: Duration) -> Result<ReplOut> {
        self.send(src, false, timeout)
    }

    fn send(&self, cmd: &str, in_base: bool, timeout: Duration) -> Result<ReplOut> {
        let mut r = self.checkout()?;
        let req = if in_base { json!({ "cmd": cmd, "env": r.base_env }) } else { json!({ "cmd": cmd }) };
        match r.send(&req, timeout) {
            Ok(out) => {
                self.idle.lock().unwrap().0.push(r);
                self.freed.notify_one();
                Ok(out)
            }
            Err(e) => {
                drop(r);
                self.idle.lock().unwrap().1 -= 1;
                self.freed.notify_one();
                Err(e)
            }
        }
    }

    pub fn alive(&self) -> usize {
        self.idle.lock().unwrap().1
    }
}

fn sh_quote(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', "'\\''"))
}

/// The process memcap started (memcap gives it its own process group).
fn child_of(pid: u32) -> Option<u32> {
    let out = Command::new("pgrep").args(["-P", &pid.to_string()]).output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().next()?.trim().parse().ok()
}

/// CPU time used so far by every process in a process group.
fn group_cpu_seconds(pgid: u32) -> f64 {
    let Ok(out) = Command::new("ps").args(["-A", "-o", "pgid=,time="]).output() else { return 0.0 };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let g: u32 = it.next()?.parse().ok()?;
            let t = it.next()?;
            (g == pgid).then(|| parse_cputime(t))
        })
        .sum()
}

/// `ps` time: `[[dd-]hh:]mm:ss.cc`.
fn parse_cputime(s: &str) -> f64 {
    let (days, rest) = match s.split_once('-') {
        Some((d, r)) => (d.parse::<f64>().unwrap_or(0.0), r),
        None => (0.0, s),
    };
    let secs = rest.split(':').fold(0.0, |acc, part| acc * 60.0 + part.parse::<f64>().unwrap_or(0.0));
    days * 86400.0 + secs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cputime_formats() {
        assert_eq!(parse_cputime("0:01.50"), 1.5);
        assert_eq!(parse_cputime("1:02:03.00"), 3723.0);
        assert_eq!(parse_cputime("1-00:00:01.00"), 86401.0);
    }
}
