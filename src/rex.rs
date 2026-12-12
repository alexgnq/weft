//! The only module that talks to Rex, through the `rex` CLI (Rex doesn't document its socket
//! protocol). One long-lived `rex events --all --json` tells when something changed; one `rex do`
//! script reads every session, block, process, title and status record at once; `rex api call` does
//! the rest. Every call passes --autostart=false: mission control never starts a Rex server.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex, mpsc};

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
    pub id: String,
    pub app: String,
    pub state: String,
    pub msg: Option<String>,
    pub updated_at: String,
}

impl World {
    pub fn block(&self, id: &str) -> Option<(&Session, &Block)> {
        self.sessions.iter().find_map(|s| s.blocks.iter().find(|b| same_id(id, &b.id)).map(|b| (s, b)))
    }

    pub fn block_mut(&mut self, id: &str) -> Option<&mut Block> {
        self.sessions.iter_mut().find_map(|s| s.blocks.iter_mut().find(|b| same_id(id, &b.id)))
    }

    /// Applies an incremental Rex event to the cached world.
    /// Returns true if applied in place; false if a full world read is needed.
    pub fn apply(&mut self, change: &Change) -> bool {
        match change {
            Change::Status { block, record } => {
                let Some(b) = self.block_mut(block) else { return false };
                if let Some(existing) = b.records.iter_mut().find(|r| r.id == record.id) {
                    *existing = record.clone();
                } else {
                    b.records.push(record.clone());
                }
                true
            }
            Change::StatusRemoved { block, ids } => {
                let Some(b) = self.block_mut(block) else { return false };
                if ids.is_empty() {
                    return false;
                }
                b.records.retain(|r| !ids.contains(&r.id));
                true
            }
            Change::Title { block, title } => {
                let Some(b) = self.block_mut(block) else { return false };
                b.title = title.clone();
                true
            }
            Change::Process { block, process } => {
                let Some(b) = self.block_mut(block) else { return false };
                b.process = process.clone();
                true
            }
            Change::BlockClosed { session, block } => {
                let mut removed = false;
                for s in &mut self.sessions {
                    if session.is_empty() || same_id(session, &s.id) {
                        let before = s.blocks.len();
                        s.blocks.retain(|b| !same_id(block, &b.id));
                        if s.blocks.len() != before {
                            removed = true;
                        }
                    }
                }
                removed
            }
            Change::World | Change::Lost(_) => false,
        }
    }
}

/// Persistent `rex do -e` worker: keeps one Rex socket connection and session attachments alive,
/// serving JSON-line requests (`world`, `capture`, `capture_many`, `api`, `focus`) over stdin/stdout.
const WORKER_LUA: &str = r#"
local T = "com.superlogical.terminal"
local attached = {}

local function ensure_attached(sid)
  if not sid or sid == "" then return true, nil end
  if attached[sid] then return true, nil end
  local ok, err = rex.session.attach{ session_id = sid }
  if ok == nil and err then return false, tostring(err) end
  attached[sid] = true
  return true, nil
end

local function tail_lines(s, n)
  if not s or s == "" then return "" end
  s = s:gsub("\n+$", "")
  if not n or n <= 0 then return "" end
  local pos = #s
  local found = 0
  while pos > 0 do
    if s:byte(pos) == 10 then
      found = found + 1
      if found == n then
        return s:sub(pos + 1)
      end
    end
    pos = pos - 1
  end
  return s
end

local function capture_one(sid, bid, lines)
  local ok_a, err_a = ensure_attached(sid)
  if not ok_a then return nil, err_a end
  local r, err = rex.call("block.method", {
    session_id = sid,
    block_id = bid,
    method = "com.superlogical.terminal.format",
    args = { format = "text", unwrap = true, trim = true, max_bytes = 524288 },
  })
  if not r then
    attached[sid] = nil
    local ok2, err2 = ensure_attached(sid)
    if not ok2 then return nil, err2 or tostring(err) end
    r, err = rex.call("block.method", {
      session_id = sid,
      block_id = bid,
      method = "com.superlogical.terminal.format",
      args = { format = "text", unwrap = true, trim = true, max_bytes = 524288 },
    })
    if not r then return nil, tostring(err) end
  end
  local text = r.content or ""
  if r.id ~= nil then
    local parts = { text }
    local offset = #text
    local id = r.id
    while true do
      local chunk, cerr = rex.call("block.method", {
        session_id = sid,
        block_id = bid,
        method = "com.superlogical.terminal.blob_read",
        args = { id = id, offset = offset, max_bytes = 524288 },
      })
      if not chunk then return nil, tostring(cerr) end
      local d = chunk.data or ""
      if #d > 0 then
        table.insert(parts, d)
        offset = offset + #d
      end
      if chunk.eof or #d == 0 then break end
    end
    text = table.concat(parts)
  end
  return tail_lines(text, lines or 400), nil
end

local function handle(req)
  local op = req.op
  if op == "world" then
    local st, st_err = rex.call("server.status", {})
    if not st then return { ok = false, err = tostring(st_err or "server.status failed"), fatal = true } end
    local list, l_err = rex.call("session.list", {})
    if not list then return { ok = false, err = tostring(l_err or "session.list failed"), fatal = true } end
    local out = { host = st.host_id, sessions = {} }
    local alive = {}
    for _, s in ipairs(list.sessions or {}) do
      alive[s.session_id] = true
      local sess = { id = s.session_id, label = s.label, blocks = {} }
      ensure_attached(s.session_id)
      local lb = rex.call("session.list_blocks", { session_id = s.session_id })
      if not lb then
        attached[s.session_id] = nil
        ensure_attached(s.session_id)
        lb = rex.call("session.list_blocks", { session_id = s.session_id }) or {}
      end
      for _, b in ipairs(lb.blocks or {}) do
        local blk = {
          id = b.block_id, label = b.label, creator = b.creator_name, host = b.host_id,
          window = b.window_id, records = {}
        }
        if b.creator_name == T and b.block_id then
          local function m(name)
            return rex.call("block.method", { session_id = s.session_id, block_id = b.block_id, method = name })
          end
          local p = m("process")
          local fg = p and p.foreground
          if fg then blk.process = { name = fg.name, argv0 = fg.argv0, cwd = fg.cwd, script = fg.script } end
          local t = m("title")
          blk.title = t and t.title
          local ps = m("program_status")
          for _, r in ipairs((ps and ps.records) or {}) do
            table.insert(blk.records, {
              id = r.id or "",
              app = r.effective_app or r.app,
              state = r.state,
              msg = r.msg,
              updated_at = r.updated_at,
            })
          end
        end
        table.insert(sess.blocks, blk)
      end
      table.insert(out.sessions, sess)
    end
    for sid in pairs(attached) do
      if not alive[sid] then attached[sid] = nil end
    end
    return { ok = true, data = out }
  elseif op == "capture" then
    local text, err = capture_one(req.session_id, req.block_id, req.lines)
    if text == nil then return { ok = false, err = err } end
    return { ok = true, data = text }
  elseif op == "capture_many" then
    local res = {}
    for _, item in ipairs(req.items or {}) do
      local text, err = capture_one(item.session_id, item.block_id, item.lines)
      if text == nil then
        table.insert(res, { ok = false, err = err })
      else
        table.insert(res, { ok = true, text = text })
      end
    end
    return { ok = true, data = res }
  elseif op == "api" then
    local args = req.args or {}
    local sid = req.session_id or args.session_id
    if sid then
      local ok_a, err_a = ensure_attached(sid)
      if not ok_a then return { ok = false, err = err_a } end
    end
    local r, err = rex.call(req.method, args)
    if r == nil and err then return { ok = false, err = tostring(err) } end
    return { ok = true, data = r }
  elseif op == "focus" then
    local ok_a, err_a = ensure_attached(req.session_id)
    if not ok_a then return { ok = false, err = err_a } end
    local r, err = rex.call("session.focus_block", { session_id = req.session_id, block_id = req.block_id })
    if r == nil and err then return { ok = false, err = tostring(err) } end
    local clients = rex.call("client.list", {}) or {}
    local args = { session_id = req.session_id }
    if req.window_id then args.window_id = req.window_id end
    for _, c in ipairs(clients.clients or {}) do
      if c.info and c.info.kind == "app" and c.client_id then
        rex.call("client.perform", { client_id = c.client_id, action = "session.select", args = args })
      end
    end
    return { ok = true, data = {} }
  else
    return { ok = false, err = "unknown op: " .. tostring(op) }
  end
end

while true do
  local line = io.read("*l")
  if not line then break end
  if #line > 0 then
    local ok_dec, req = pcall(rex.json.decode, line)
    local resp
    if not ok_dec or type(req) ~= "table" then
      resp = { ok = false, err = "invalid request json" }
    else
      local ok_h, r = pcall(handle, req)
      if ok_h then resp = r else resp = { ok = false, err = tostring(r) } end
    end
    io.write(rex.json.encode(resp) .. "\n")
    io.flush()
  end
end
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
                                        id: s(r, "id"),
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
    /// Something structural about blocks or sessions changed: read the world again.
    World,
    /// A program reported its status.
    Status { block: String, record: Record },
    /// One or more program status records were removed from a block.
    StatusRemoved { block: String, ids: Vec<String> },
    /// A terminal's title changed.
    Title { block: String, title: String },
    /// A terminal's foreground process changed.
    Process { block: String, process: Option<Process> },
    /// A block was closed.
    BlockClosed { session: String, block: String },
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
            let sid = v.pointer("/payload/session_id").and_then(|x| x.as_str()).unwrap_or_default().to_string();
            let e = v.pointer("/payload/event")?;
            match e.get("type")?.as_str()? {
                "block_closed" => match e.pointer("/payload/block_id").and_then(|x| x.as_str()) {
                    Some(bid) if !bid.is_empty() => Some(Change::BlockClosed { session: sid, block: bid.into() }),
                    _ => Some(Change::World),
                },
                "block_created" | "window_created" | "window_closed" | "session_label_changed"
                | "block_owner_changed" | "window_label_changed" => Some(Change::World),
                "block_event" => {
                    let p = e.get("payload")?;
                    let bid = s(p, "block_id");
                    match p.get("name")?.as_str()? {
                        "program_status_changed" => {
                            let Some(rec) = p.pointer("/payload/record").filter(|r| r.is_object()) else {
                                return Some(Change::World);
                            };
                            let id = p.pointer("/payload/id").and_then(|x| x.as_str()).unwrap_or_default().to_string();
                            let app = rec
                                .get("effective_app")
                                .and_then(|x| x.as_str())
                                .filter(|x| !x.is_empty())
                                .or_else(|| rec.get("app").and_then(|x| x.as_str()))
                                .unwrap_or_default()
                                .to_string();
                            Some(Change::Status {
                                block: bid,
                                record: Record {
                                    id,
                                    app,
                                    state: s(rec, "state"),
                                    msg: rec.get("msg").and_then(|m| m.as_str()).map(String::from),
                                    updated_at: s(rec, "updated_at"),
                                },
                            })
                        }
                        "program_status_removed" => {
                            let ids: Vec<String> = p
                                .pointer("/payload/ids")
                                .and_then(|x| x.as_array())
                                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                                .unwrap_or_default();
                            if ids.is_empty() || bid.is_empty() {
                                Some(Change::World)
                            } else {
                                Some(Change::StatusRemoved { block: bid, ids })
                            }
                        }
                        "title_changed" => match p.pointer("/payload/title").and_then(|x| x.as_str()) {
                            Some(title) if !bid.is_empty() => Some(Change::Title { block: bid, title: title.into() }),
                            _ => Some(Change::World),
                        },
                        "process_changed" => {
                            let Some(inner) = p.get("payload").filter(|x| x.is_object()) else {
                                return Some(Change::World);
                            };
                            if bid.is_empty() {
                                return Some(Change::World);
                            }
                            let process = inner.get("foreground").filter(|f| f.is_object()).map(|fg| Process {
                                name: s(fg, "name"),
                                argv0: s(fg, "argv0"),
                                script: s(fg, "script"),
                                cwd: fg.get("cwd").and_then(|c| c.as_str()).map(String::from),
                            });
                            Some(Change::Process { block: bid, process })
                        }
                        "pwd_changed" | "child_exited" => Some(Change::World),
                        _ => None,
                    }
                }
                _ => None,
            }
        }
        _ => None,
    }
}

struct Worker {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    stderr: Arc<std::sync::Mutex<String>>,
}

impl Worker {
    fn spawn(bin: &PathBuf) -> Result<Self> {
        let mut cmd = Command::new(bin);
        cmd.args(["--autostart=false", "do", "-e", WORKER_LUA]);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let mut child = cmd.spawn().with_context(|| format!("Can't start rex ({})", bin.display()))?;
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let stderr = Arc::new(std::sync::Mutex::new(String::new()));
        let stderr_buf = stderr.clone();
        if let Some(mut err_pipe) = child.stderr.take() {
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                while let Ok(n) = err_pipe.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    if let Ok(mut s) = stderr_buf.lock() {
                        if s.len() < 4096 {
                            s.push_str(&String::from_utf8_lossy(&buf[..n]));
                        }
                    }
                }
            });
        }
        Ok(Worker { _child: child, stdin, stdout, stderr })
    }

    async fn call(&mut self, req: &Value, timeout_secs: u64) -> Result<Value> {
        let mut line = req.to_string();
        line.push('\n');
        tokio::time::timeout(Duration::from_secs(timeout_secs), async {
            self.stdin.write_all(line.as_bytes()).await?;
            self.stdin.flush().await?;
            let mut resp = String::new();
            let n = self.stdout.read_line(&mut resp).await?;
            if n == 0 {
                // Give stderr reader a brief moment to collect the exit message.
                tokio::time::sleep(Duration::from_millis(5)).await;
                let err = self.stderr.lock().map(|s| s.clone()).unwrap_or_default();
                let msg = err
                    .trim()
                    .lines()
                    .next()
                    .unwrap_or("rex worker closed")
                    .trim_start_matches("Error: ");
                bail!("{msg}");
            }
            serde_json::from_str::<Value>(resp.trim()).context("rex worker gave invalid JSON")
        })
        .await
        .map_err(|_| anyhow!("rex worker took too long"))?
    }
}

#[derive(Clone)]
pub struct Rex {
    pub bin: PathBuf,
    worker: Arc<Mutex<Option<Worker>>>,
}

impl Rex {
    pub fn new() -> Self {
        Rex { bin: find_bin(), worker: Arc::new(Mutex::new(None)) }
    }

    /// Sends one JSON request to the persistent `rex do -e` worker, starting it lazily and
    /// retrying once if an already-running worker died mid-call.
    async fn rpc(&self, req: Value, timeout_secs: u64) -> Result<Value> {
        let mut guard = self.worker.lock().await;
        for attempt in 0..2 {
            let was_alive = guard.is_some();
            if guard.is_none() {
                *guard = Some(Worker::spawn(&self.bin)?);
            }
            match guard.as_mut().unwrap().call(&req, timeout_secs).await {
                Ok(resp) => {
                    if resp.get("fatal").and_then(|v| v.as_bool()) == Some(true) {
                        *guard = None;
                    }
                    if resp.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                        return Ok(resp.get("data").cloned().unwrap_or(Value::Null));
                    }
                    let msg = resp.get("err").and_then(|e| e.as_str()).unwrap_or("rex call failed");
                    if was_alive && attempt == 0 && resp.get("fatal").and_then(|v| v.as_bool()) == Some(true) {
                        continue;
                    }
                    bail!("{msg}");
                }
                Err(e) => {
                    *guard = None;
                    if was_alive && attempt == 0 {
                        continue;
                    }
                    return Err(e);
                }
            }
        }
        bail!("rex worker failed")
    }

    /// Drops any live worker so the next call reconnects cleanly (used after `Change::Lost`).
    pub async fn reset_worker(&self) {
        *self.worker.lock().await = None;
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

    /// Calls a server method through the persistent worker (attaching to args.session_id first).
    pub async fn api(&self, method: &str, args: Value) -> Result<Value> {
        self.rpc(json!({ "op": "api", "method": method, "args": args }), 15).await
    }

    /// Everything mission control needs to know about Rex, in one RPC.
    pub async fn world(&self) -> Result<World> {
        let raw = self.rpc(json!({ "op": "world" }), 20).await?;
        Ok(parse_world(&raw))
    }

    /// A terminal's scrollback, unwrapped, cut to its last `lines` lines.
    pub async fn capture(&self, session: &str, block: &str, lines: usize) -> Result<String> {
        let data = self
            .rpc(json!({ "op": "capture", "session_id": session, "block_id": block, "lines": lines }), 30)
            .await?;
        Ok(data.as_str().unwrap_or_default().to_string())
    }

    /// Captures multiple terminals in one worker round-trip. Each slot is `Some(text)` on success.
    pub async fn capture_many(&self, items: &[(String, String, usize)]) -> Result<Vec<Option<String>>> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let req_items: Vec<Value> = items
            .iter()
            .map(|(sid, bid, lines)| json!({ "session_id": sid, "block_id": bid, "lines": lines }))
            .collect();
        let data = self.rpc(json!({ "op": "capture_many", "items": req_items }), 30).await?;
        let mut out = Vec::with_capacity(items.len());
        for entry in arr(Some(&data)) {
            if entry.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                out.push(Some(entry.get("text").and_then(|t| t.as_str()).unwrap_or_default().to_string()));
            } else {
                out.push(None);
            }
        }
        Ok(out)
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

    /// Focuses the block and asks each Rex app to show its session and window, in one RPC.
    pub async fn focus(&self, session: &str, block: &str, window: Option<&str>) -> Result<()> {
        let mut req = json!({ "op": "focus", "session_id": session, "block_id": block });
        if let Some(w) = window {
            req["window_id"] = w.into();
        }
        self.rpc(req, 15).await.map(|_| ())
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
        let status = r#"{"type":"session_event","payload":{"session_id":"s","event":{"type":"block_event","payload":{"block_id":"block:9","name":"program_status_changed","payload":{"id":"","record":{"app":"claude","effective_app":"claude-code","state":"blocked","msg":"Allow?","updated_at":"2026-01-01T00:00:00Z"}}}}}}"#;
        assert_eq!(
            classify(status),
            Some(Change::Status {
                block: "block:9".into(),
                record: Record {
                    id: String::new(),
                    app: "claude-code".into(),
                    state: "blocked".into(),
                    msg: Some("Allow?".into()),
                    updated_at: "2026-01-01T00:00:00Z".into(),
                }
            })
        );
        let removed = r#"{"type":"session_event","payload":{"session_id":"s","event":{"type":"block_event","payload":{"block_id":"block:9","name":"program_status_removed","payload":{"ids":["","sub"]}}}}}"#;
        assert_eq!(
            classify(removed),
            Some(Change::StatusRemoved { block: "block:9".into(), ids: vec!["".into(), "sub".into()] })
        );
        let title = r#"{"type":"session_event","payload":{"session_id":"s","event":{"type":"block_event","payload":{"block_id":"block:9","name":"title_changed","payload":{"title":"Fixing auth"}}}}}"#;
        assert_eq!(classify(title), Some(Change::Title { block: "block:9".into(), title: "Fixing auth".into() }));
        let proc_ev = r#"{"type":"session_event","payload":{"session_id":"s","event":{"type":"block_event","payload":{"block_id":"block:9","name":"process_changed","payload":{"foreground":{"name":"claude","argv0":"claude","cwd":"/src/acme"}}}}}}"#;
        assert_eq!(
            classify(proc_ev),
            Some(Change::Process {
                block: "block:9".into(),
                process: Some(Process { name: "claude".into(), argv0: "claude".into(), script: String::new(), cwd: Some("/src/acme".into()) }),
            })
        );
        let closed = r#"{"type":"session_event","payload":{"session_id":"session:1","event":{"type":"block_closed","payload":{"block_id":"block:9"}}}}"#;
        assert_eq!(classify(closed), Some(Change::BlockClosed { session: "session:1".into(), block: "block:9".into() }));
        let created = r#"{"type":"session_event","payload":{"event":{"type":"block_created","payload":{}}}}"#;
        assert_eq!(classify(created), Some(Change::World));
        let client = r#"{"type":"session_event","payload":{"event":{"type":"client_connected","payload":{}}}}"#;
        assert_eq!(classify(client), None);
        assert_eq!(classify(r#"{"type":"client_joined"}"#), None);
        assert_eq!(classify("not json"), None);
    }

    #[test]
    fn applies_incremental_changes_to_world() {
        let mut w = World {
            sessions: vec![Session {
                id: "session:01-aaaaaa".into(),
                short: "aaaaaa".into(),
                label: "work".into(),
                blocks: vec![Block {
                    id: "block:1".into(),
                    session: "session:01-aaaaaa".into(),
                    terminal: true,
                    local: true,
                    title: "old".into(),
                    ..Default::default()
                }],
            }],
        };
        // Status upsert (insert, then replace same id, then add second id, then remove first)
        assert!(w.apply(&Change::Status {
            block: "block:1".into(),
            record: Record { id: "".into(), app: "claude-code".into(), state: "working".into(), msg: None, updated_at: "t1".into() },
        }));
        assert_eq!(w.sessions[0].blocks[0].records.len(), 1);
        assert!(w.apply(&Change::Status {
            block: "block:1".into(),
            record: Record { id: "".into(), app: "claude-code".into(), state: "blocked".into(), msg: Some("Ok?".into()), updated_at: "t2".into() },
        }));
        assert_eq!(w.sessions[0].blocks[0].records.len(), 1);
        assert_eq!(w.sessions[0].blocks[0].records[0].state, "blocked");
        assert!(w.apply(&Change::Status {
            block: "block:1".into(),
            record: Record { id: "sub".into(), app: "claude-code".into(), state: "working".into(), msg: None, updated_at: "t3".into() },
        }));
        assert_eq!(w.sessions[0].blocks[0].records.len(), 2);
        assert!(w.apply(&Change::StatusRemoved { block: "block:1".into(), ids: vec!["".into()] }));
        assert_eq!(w.sessions[0].blocks[0].records.len(), 1);
        assert_eq!(w.sessions[0].blocks[0].records[0].id, "sub");
        // Title and Process
        assert!(w.apply(&Change::Title { block: "block:1".into(), title: "new".into() }));
        assert_eq!(w.sessions[0].blocks[0].title, "new");
        assert!(w.apply(&Change::Process {
            block: "block:1".into(),
            process: Some(Process { name: "zsh".into(), ..Default::default() }),
        }));
        assert_eq!(w.sessions[0].blocks[0].process.as_ref().unwrap().name, "zsh");
        // Unknown block returns false (forces full refresh)
        assert!(!w.apply(&Change::Title { block: "block:unknown".into(), title: "x".into() }));
        // BlockClosed removes block
        assert!(w.apply(&Change::BlockClosed { session: "session:01-aaaaaa".into(), block: "block:1".into() }));
        assert!(w.sessions[0].blocks.is_empty());
    }
}
