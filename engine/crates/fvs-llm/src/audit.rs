//! Transcript audit: list every tool call that touched a path outside the
//! workspace (and allowed extra folders), every shell command not on the
//! allow-list, and every permission denial. The runner's flags should already
//! block these; the audit shows whether anything was attempted.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Audit {
    /// Tools the session reported at start (`system` / `init` event).
    pub tools: Vec<String>,
    pub mcp_servers: Vec<String>,
    pub outside_workspace: Vec<String>,
    pub other_commands: Vec<String>,
    pub denials: u64,
}

impl Audit {
    pub fn clean(&self) -> bool {
        self.outside_workspace.is_empty() && self.other_commands.is_empty() && self.denials == 0
    }

    /// Tools that could reach the network or anything outside the workspace.
    pub fn forbidden_tools(&self) -> Vec<String> {
        let mut bad: Vec<String> = self.tools.iter().filter(|t| !crate::ALLOWED_TOOLS.contains(&t.as_str())).cloned().collect();
        bad.extend(self.mcp_servers.iter().map(|s| format!("mcp server {s}")));
        bad
    }
}

pub fn audit(events: &[Value], workspace: &Path, add_dirs: &[PathBuf], allowed: &[String]) -> Audit {
    let mut a = Audit::default();
    let roots: Vec<&Path> = std::iter::once(workspace).chain(add_dirs.iter().map(|p| p.as_path())).collect();
    for e in events {
        if e.get("type").and_then(|t| t.as_str()) == Some("system") && e.get("subtype").and_then(|t| t.as_str()) == Some("init") {
            let names = |k: &str| -> Vec<String> {
                e.get(k).and_then(|v| v.as_array()).map(|a| {
                    a.iter().filter_map(|x| x.as_str().map(String::from).or_else(|| x.get("name")?.as_str().map(String::from))).collect()
                }).unwrap_or_default()
            };
            a.tools = names("tools");
            a.mcp_servers = names("mcp_servers");
        }
        if let Some(d) = e.get("permission_denials").and_then(|d| d.as_array()) {
            a.denials += d.len() as u64;
        }
        let Some(content) = e.pointer("/message/content").and_then(|c| c.as_array()) else { continue };
        for item in content {
            if item.get("type").and_then(|t| t.as_str()) != Some("tool_use") {
                continue;
            }
            let name = item.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let input = item.get("input").cloned().unwrap_or(Value::Null);
            if name == "Bash" {
                let cmd = input.get("command").and_then(|c| c.as_str()).unwrap_or("").to_string();
                if !allowed.iter().any(|x| x == &cmd || x == "*") {
                    a.other_commands.push(cmd);
                }
                continue;
            }
            for key in ["file_path", "path", "notebook_path"] {
                if let Some(p) = input.get(key).and_then(|p| p.as_str()) {
                    let abs = if Path::new(p).is_absolute() { PathBuf::from(p) } else { workspace.join(p) };
                    if !roots.iter().any(|r| fvs_core::is_within(&abs, r)) {
                        a.outside_workspace.push(format!("{name} {p}"));
                    }
                }
            }
        }
    }
    a
}
