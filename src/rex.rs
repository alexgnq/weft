//! The only module that talks to Rex, through the `rex` CLI (Rex doesn't document its socket
//! protocol). One long-lived `rex events --all --json` tells when something changed; one `rex do`
//! script reads every session, block, process, title and status record at once; `rex api call` does
//! the rest. Every call passes --autostart=false: mission control never starts a Rex server.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

pub const TERMINAL: &str = "com.superlogical.terminal";
const APP_BIN: &str =
    "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex";

/// REX_BIN, else `rex` on PATH, else the copy inside the Mac app.
pub fn find_bin() -> PathBuf {
    if let Ok(b) = std::env::var("REX_BIN") {
        return b.into();
    }
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let p = dir.join("rex");
            if p.is_file() {
                return p;
            }
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join(APP_BIN)
}

/// A session's short id, as `rex ls` shows it: "session:01a2…-…a1b2c3" -> "a1b2c3".
pub fn short_id(id: &str) -> String {
    let s: String = id.split_once(':').map_or(id, |x| x.1).chars().filter(|c| *c != '-').collect();
    s[s.len().saturating_sub(6)..].to_string()
}

/// Whether `id` (full, or a suffix as rex accepts) names `full`.
pub fn same_id(id: &str, full: &str) -> bool {
    !id.is_empty() && !full.is_empty() && full.ends_with(id)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct World {
    pub sessions: Vec<Session>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Session {
    pub id: String,
    pub short: String,
    pub label: String,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Block {
    pub id: String,
    pub session: String,
    pub label: String,
    pub window: Option<String>,
    /// False for a block on another machine: its folders mean nothing here.
    pub local: bool,
    pub terminal: bool,
    pub process: Option<Process>,
    pub title: String,
    pub records: Vec<Record>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Process {
    pub name: String,
    pub argv0: String,
    pub script: String,
    pub cwd: Option<String>,
}

/// A program status record (OSC 7501).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Record {
    pub app: String,
    pub state: String,
    pub msg: Option<String>,
    pub updated_at: String,
}

impl World {
    pub fn block(&self, id: &str) -> Option<(&Session, &Block)> {
        self.sessions.iter().find_map(|s| s.blocks.iter().find(|b| same_id(id, &b.id)).map(|b| (s, b)))
    }
}

/// Every session, block, process, title and status record, in one script.
const WORLD_LUA: &str = r#"
local T = "com.superlogical.terminal"
local st = rex.call("server.status", {}) or {}
local out = { host = st.host_id, sessions = {} }
local list = rex.call("session.list", {}) or {}
for _, s in ipairs(list.sessions or {}) do
  local sess = { id = s.session_id, label = s.label, blocks = {} }
  -- A script sees a session's blocks only once it is attached to it.
  rex.session.attach{ session_id = s.session_id }
  local lb = rex.call("session.list_blocks", { session_id = s.session_id }) or {}
  for _, b in ipairs(lb.blocks or {}) do
    local blk = { id = b.block_id, label = b.label, creator = b.creator_name, host = b.host_id,
      window = b.window_id, records = {} }
    if b.creator_name == T and b.block_id then
      local function m(name) return rex.call("block.method", { session_id = s.session_id, block_id = b.block_id, method = name }) end
      local p = m("process")
      local fg = p and p.foreground
      if fg then blk.process = { name = fg.name, argv0 = fg.argv0, cwd = fg.cwd, script = fg.script } end
      local t = m("title")
      blk.title = t and t.title
      local ps = m("program_status")
      for _, r in ipairs((ps and ps.records) or {}) do
        table.insert(blk.records, { app = r.effective_app or r.app, state = r.state, msg = r.msg, updated_at = r.updated_at })
      end
    end
    table.insert(sess.blocks, blk)
  end
  table.insert(out.sessions, sess)
end
return out
"#;

fn arr(v: Option<&Value>) -> Vec<Value> {
    // Lua gives an empty table back as {} rather than [].
    v.and_then(|x| x.as_array()).cloned().unwrap_or_default()
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or_default().to_string()
}

pub fn parse_world(raw: &Value) -> World {
    let host = raw.get("host").and_then(|h| h.as_str());
    World {
        sessions: arr(raw.get("sessions"))
            .iter()
            .map(|sv| {
                let id = s(sv, "id");
                Session {
                    short: short_id(&id),
                    label: s(sv, "label"),
                    blocks: arr(sv.get("blocks"))
                        .iter()
                        .filter(|b| b.get("id").is_some())
                        .map(|b| {
                            let bh = b.get("host").and_then(|h| h.as_str());
                            Block {
                                id: s(b, "id"),
                                session: id.clone(),
                                label: s(b, "label"),
                                window: b.get("window").and_then(|w| w.as_str()).map(String::from),
                                local: host.is_none() || bh.is_none() || host == bh,
                                terminal: s(b, "creator") == TERMINAL,
                                process: b.get("process").filter(|p| p.is_object()).map(|p| Process {
                                    name: s(p, "name"),
                                    argv0: s(p, "argv0"),
                                    script: s(p, "script"),
                                    cwd: p.get("cwd").and_then(|c| c.as_str()).map(String::from),
                                }),
                                title: s(b, "title"),
                                records: arr(b.get("records"))
                                    .iter()
                                    .map(|r| Record {
                                        app: s(r, "app"),
                                        state: s(r, "state"),
                                        msg: r.get("msg").and_then(|m| m.as_str()).map(String::from),
                                        updated_at: s(r, "updated_at"),
                                    })
                                    .collect(),
                            }
                        })
                        .collect(),
                    id,
                }
            })
            .collect(),
    }
}

/// What a change in Rex means for mission control.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// Something about blocks or sessions changed: read the world again.
    World,
    /// A program reported its status: (block, state).
    Status(String, String),
    /// The event stream ended (Rex quit, or the server restarted).
    Lost(String),
}

/// One `rex events --all --json` line -> what it means, or None for events that change nothing here
/// (clients coming and going, bells, sizes).
pub fn classify(line: &str) -> Option<Change> {
    let v: Value = serde_json::from_str(line).ok()?;
    match v.get("type")?.as_str()? {
        "session_created" | "session_destroyed" | "session_moved" => Some(Change::World),
        "session_event" => {
            let e = v.pointer("/payload/event")?;
            match e.get("type")?.as_str()? {
                "block_created" | "block_closed" | "window_created" | "window_closed" | "session_label_changed"
                | "block_owner_changed" | "window_label_changed" => Some(Change::World),
                "block_event" => {
                    let p = e.get("payload")?;
                    match p.get("name")?.as_str()? {
                        "program_status_changed" => Some(Change::Status(
                            s(p, "block_id"),
                            p.pointer("/payload/record/state").and_then(|x| x.as_str()).unwrap_or("").into(),
                        )),
                        "program_status_removed" | "process_changed" | "title_changed" | "pwd_changed"
                        | "child_exited" => Some(Change::World),
                        _ => None,
                    }
                }
                _ => None,
            }
        }
        _ => None,
    }
}

#[derive(Clone)]
pub struct Rex {
    pub bin: PathBuf,
}

impl Rex {
    pub fn new() -> Self {
        Rex { bin: find_bin() }
    }

    async fn run(&self, args: &[&str], input: Option<String>, timeout: u64) -> Result<String> {
        let mut cmd = Command::new(&self.bin);
        cmd.arg("--autostart=false").args(args);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let mut child = cmd.spawn().with_context(|| format!("Can't start rex ({})", self.bin.display()))?;
        let mut stdin = child.stdin.take().unwrap();
        if let Some(i) = input {
            stdin.write_all(i.as_bytes()).await?;
        }
        drop(stdin);
        let out = tokio::time::timeout(Duration::from_secs(timeout), child.wait_with_output())
            .await
            .map_err(|_| anyhow!("rex {} took too long", args[0]))??;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            bail!("{}", err.trim().lines().next().unwrap_or(&format!("rex {} failed", args[0])).trim_start_matches("Error: "));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Calls a server method; `rex api call` attaches to the session in the arguments first.
    pub async fn api(&self, method: &str, args: Value) -> Result<Value> {
        let out = self.run(&["api", "call", method, "-"], Some(args.to_string()), 15).await?;
        Ok(serde_json::from_str(out.trim()).unwrap_or(Value::Null))
    }

    /// Everything mission control needs to know about Rex, in one process.
    pub async fn world(&self) -> Result<World> {
        let out = self.run(&["do", "-", "--json"], Some(WORLD_LUA.into()), 20).await?;
        Ok(parse_world(&serde_json::from_str(&out).context("rex do gave no JSON")?))
    }

    /// A terminal's scrollback, unwrapped, cut to its last `lines` lines.
    pub async fn capture(&self, block: &str, lines: usize) -> Result<String> {
        let text = self.run(&["capture", "-b", block, "--format", "text", "--unwrap", "--trim"], None, 30).await?;
        let all: Vec<&str> = text.trim_end_matches('\n').split('\n').collect();
        Ok(all[all.len().saturating_sub(lines)..].join("\n"))
    }

    /// Presses keys, one process per key and 50 ms apart: agents that read a whole chunk as one key
    /// don't know "down down enter" in one write.
    pub async fn keys(&self, session: &str, block: &str, keys: &[&str]) -> Result<()> {
        for (i, k) in keys.iter().enumerate() {
            if i > 0 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            self.run(&["send-key", "-s", session, "-b", block, k], None, 10).await?;
        }
        Ok(())
    }

    /// Pastes text as one paste (bracketed when the program asks for it, so newlines don't submit),
    /// then presses Enter.
    pub async fn say(&self, session: &str, block: &str, text: &str) -> Result<()> {
        self.api(
            "block.event",
            json!({ "session_id": session, "block_id": block, "event": { "type": "paste", "payload": { "text": text } } }),
        )
        .await?;
        tokio::time::sleep(Duration::from_millis(80)).await;
        self.keys(session, block, &["enter"]).await
    }

    /// Focuses the block and asks each Rex app to show its session and window.
    pub async fn focus(&self, session: &str, block: &str, window: Option<&str>) -> Result<()> {
        self.api("session.focus_block", json!({ "session_id": session, "block_id": block })).await?;
        let clients = self.api("client.list", json!({})).await.unwrap_or(Value::Null);
        let mut args = json!({ "session_id": session });
        if let Some(w) = window {
            args["window_id"] = w.into();
        }
        for c in arr(clients.get("clients")) {
            if c.pointer("/info/kind").and_then(|k| k.as_str()) != Some("app") {
                continue;
            }
            let id = s(&c, "client_id");
            let _ = self
                .api("client.perform", json!({ "client_id": id, "action": "session.select", "args": args }))
                .await;
        }
        Ok(())
    }

    /// Starts `cmd` in a new window of `session`, without focusing it: (block, window).
    pub async fn new_window(&self, session: &str, cwd: &str, label: &str, cmd: &[String]) -> Result<(String, String)> {
        let mut args: Vec<&str> =
            vec!["run", "-s", session, "-c", cwd, "--label", label, "--focus=false", "--interactive", "--json", "--"];
        args.extend(cmd.iter().map(String::as_str));
        let v: Value = serde_json::from_str(&self.run(&args, None, 20).await?)?;
        let block = v.pointer("/block_ids/0").and_then(|b| b.as_str()).ok_or_else(|| anyhow!("rex run made no block"))?;
        let window = v.get("window_id").and_then(|b| b.as_str()).unwrap_or_default().to_string();
        if !window.is_empty() {
            let _ = self
                .api("session.set_window_label", json!({ "session_id": session, "window_id": window, "label": label }))
                .await;
        }
        Ok((block.into(), window))
    }

    /// Starts `cmd` in a split beside `anchor`, without focusing it: the new block.
    pub async fn split(&self, session: &str, anchor: &str, dir: &str, cwd: &str, label: &str, cmd: &[String]) -> Result<String> {
        let mut args: Vec<&str> = vec![
            "split", "-s", session, "-b", anchor, "--split", dir, "-c", cwd, "--label", label, "--focus=false",
            "--interactive", "--json", "--",
        ];
        args.extend(cmd.iter().map(String::as_str));
        let v: Value = serde_json::from_str(&self.run(&args, None, 20).await?)?;
        Ok(v.pointer("/block_ids/0").and_then(|b| b.as_str()).ok_or_else(|| anyhow!("rex split made no block"))?.into())
    }

    pub async fn close(&self, session: &str, block: &str) -> Result<()> {
        self.api("block.close", json!({ "session_id": session, "block_id": block })).await.map(|_| ())
    }

    /// Follows every session's events until the stream ends, then reports Lost and returns.
    pub async fn follow(&self, tx: mpsc::UnboundedSender<Change>) {
        let child = Command::new(&self.bin)
            .args(["--autostart=false", "events", "--all", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(Change::Lost(format!("Can't start rex: {e}")));
                return;
            }
        };
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(c) = classify(&line) {
                if tx.send(c).is_err() {
                    return;
                }
            }
        }
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            use tokio::io::AsyncReadExt;
            let _ = e.read_to_string(&mut err).await;
        }
        let _ = tx.send(Change::Lost(err.trim().lines().next().unwrap_or("Rex closed the event stream").into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_and_same_ids() {
        assert_eq!(short_id("session:01a208b2-3fc6-7606-b798-1621277a1b2c3"), "a1b2c3");
        assert!(same_id("a1b2c3", "session:01a2-a1b2c3"));
        assert!(!same_id("", "x"));
    }

    #[test]
    fn parses_a_world_with_empty_lua_tables() {
        let raw: Value = serde_json::from_str(
            r#"{"host":"h1","sessions":[{"id":"session:01-aaaaaa","label":"work","blocks":[
                {"id":"block:1","label":"shell","creator":"com.superlogical.terminal","host":"h1","window":"window:1",
                 "process":{"name":"claude","cwd":"/src/acme"},"title":"⠋ Fixing","records":{}},
                {"id":"block:2","creator":"com.superlogical.terminal","host":"h2","records":[{"app":"codex","state":"blocked","updated_at":"t"}]}]}]}"#,
        )
        .unwrap();
        let w = parse_world(&raw);
        let b = &w.sessions[0].blocks;
        assert_eq!(w.sessions[0].short, "aaaaaa");
        assert!(b[0].local && b[0].terminal && b[0].records.is_empty());
        assert_eq!(b[0].process.as_ref().unwrap().cwd.as_deref(), Some("/src/acme"));
        assert!(!b[1].local);
        assert_eq!(b[1].records[0].state, "blocked");
    }

    #[test]
    fn classifies_events() {
        let status = r#"{"type":"session_event","payload":{"session_id":"s","event":{"type":"block_event","payload":{"block_id":"block:9","name":"program_status_changed","payload":{"record":{"state":"blocked"}}}}}}"#;
        assert_eq!(classify(status), Some(Change::Status("block:9".into(), "blocked".into())));
        let created = r#"{"type":"session_event","payload":{"event":{"type":"block_created","payload":{}}}}"#;
        assert_eq!(classify(created), Some(Change::World));
        let client = r#"{"type":"session_event","payload":{"event":{"type":"client_connected","payload":{}}}}"#;
        assert_eq!(classify(client), None);
        assert_eq!(classify(r#"{"type":"client_joined"}"#), None);
        assert_eq!(classify("not json"), None);
    }
}
