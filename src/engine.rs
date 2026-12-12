//! The core: one task that owns everything Weft knows, and the only one that changes it.
//! It reads Rex when an event says something changed, asks GitHub when something is in flight,
//! moves missions along, and publishes a `View` for the UI. Slow work (GitHub, git, starting agents)
//! runs in spawned tasks that report back as `Internal` messages.
//!
//! Cheap by design: Rex is read on events (debounced), with a slow timer as fallback; a terminal's
//! text is read only when its program's status changed and it isn't working; GitHub is one GraphQL
//! request for every PR and branch followed, every 30 s while something is in flight, every 5 min
//! otherwise, never with nothing to follow.

use crate::board::{self, Entry, Group, Pane};
use crate::board::inbox;
use crate::github::{BranchAsk, Gh, Issue, Pr};
use crate::mission::{self, Judged, Mission, Next, Note, Role, Stage, Status, Waiting};
use crate::rex::{Change, Rex, World, short_id};
use crate::rounds::{self, Choice, Thread, Verdict};
use crate::settings::{Settings, expand};
use crate::urls;
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

const ACTIVE: Duration = Duration::from_secs(30);
const SETTLED: Duration = Duration::from_secs(300);
const FALLBACK: Duration = Duration::from_secs(20);
const DEBOUNCE: Duration = Duration::from_millis(40);
const THREAD_RETRY_BACKOFF: Duration = Duration::from_secs(30);
const KEEP_MS: i64 = 14 * board::DAY_MS;
const REJECTED_MS: i64 = 7 * board::DAY_MS;
/// Part of the signature each terminal was last read at: raise it when reading finds more.
const READ_VERSION: u32 = 1;
const FIRST_LINES: usize = 4000;
const LATER_LINES: usize = 400;
const BATCH: usize = 40;

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// What the UI asks for.
#[derive(Debug, Clone)]
pub enum Cmd {
    Refresh,
    Triage,
    Focus { block: String },
    Question { block: String },
    Answer { block: String, n: u32 },
    Say { block: String, text: String },
    CiRound { url: String },
    ThreadsRound { url: String },
    NewMission(Draft),
    Dispatch { id: String },
    Discard { id: String },
    Review { id: String },
    Verdict { id: String, thread: String, verdict: Option<Verdict>, note: String },
    SendRound { id: String },
    CloseOut { id: String },
    Open { url: String },
}

/// A mission before it exists: what the New mission form collects.
#[derive(Debug, Clone, Default)]
pub struct Draft {
    pub title: String,
    pub repo: String,
    pub branch: String,
    pub source: Option<String>,
    pub body: String,
    pub implementer: String,
    pub reviewer: String,
}

/// What the core tells the UI besides the view.
#[derive(Debug, Clone)]
pub enum UiMsg {
    Info(String),
    Error(String),
    DraftError(String),
    Question { block: String, name: String, screen: String, options: Vec<Choice> },
    /// A message to send, for the person to check and address.
    Preview { title: String, text: String, url: String },
    /// Open this brief in the editor, then ask whether to dispatch.
    Edit { id: String, path: String },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionView {
    pub id: String,
    pub short: String,
    pub label: String,
    pub groups: Vec<Group>,
    pub older: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MissionView {
    pub m: Mission,
    pub status: Status,
    pub pr: Option<Pr>,
    pub threads: Vec<Thread>,
    pub implementer: Option<String>,
    pub reviewer: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    pub own_session: Option<String>,
    pub sessions: Vec<SessionView>,
    pub missions: Vec<MissionView>,
    pub issues: Vec<Issue>,
    pub issues_state: String,
    pub error: Option<String>,
    pub inbox: Vec<inbox::Item>,
    pub connected: bool,
    pub settings: Settings,
}

impl View {
    pub fn needs_count(&self) -> usize {
        self.inbox.len()
    }

    /// The agent a block belongs to, wherever it is.
    pub fn pane(&self, block: &str) -> Option<&Pane> {
        self.sessions.iter().flat_map(|s| &s.groups).filter_map(|g| g.agent.as_ref()).find(|p| p.block == block)
    }
}

/// Saved between runs in board.json.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    first_seen: BTreeMap<String, i64>,
    /// PRs each session's terminals produced: session -> url -> entry.
    found: BTreeMap<String, BTreeMap<String, Entry>>,
    /// Merged and closed PRs: final, never asked about again.
    closed: BTreeMap<String, Pr>,
    /// References GitHub has no PR for, and when that was learned.
    rejected: BTreeMap<String, i64>,
    /// "owner/name" of each folder's origin ("" when none).
    remotes: BTreeMap<String, String>,
    /// Agents' last names, for groups of agents that have ended.
    names: BTreeMap<String, (String, Option<String>)>,
    /// The signature each terminal was last read at.
    sigs: BTreeMap<String, String>,
}

enum Internal {
    Github { info: BTreeMap<String, Option<Pr>>, by_branch: BTreeMap<BranchAsk, Option<String>>, error: Option<String> },
    /// A mission's review threads; an error keeps what was known, so a failed read never looks
    /// like a clean review.
    Threads { id: String, threads: Result<Vec<Thread>, String>, clear: Option<Waiting> },
    Issues(Result<Vec<Issue>, String>),
    Dispatched { id: String, result: Result<(String, String), String> },
    ReviewStarted { id: String, result: Result<Option<String>, String> },
    RoundSent { id: String, threads: Vec<String>, result: Result<(), String> },
    ClosedOut { id: String, notes: Vec<String> },
}

pub struct Core {
    rex: Rex,
    gh: Gh,
    settings: Settings,
    dir: PathBuf,
    saved: Saved,
    missions: Vec<Mission>,
    info: HashMap<String, Pr>,
    branch_pr: HashMap<String, Option<String>>,
    mission_pr: HashMap<String, Option<String>>,
    threads: HashMap<String, Vec<Thread>>,
    branches: HashMap<String, (Instant, Option<String>)>,
    /// block -> (state, since ms)
    since: HashMap<String, (String, i64)>,
    /// (mission, role) that has been seen working since it was last prompted.
    worked: HashSet<(String, Waiting)>,
    /// Missions whose threads are being read.
    fetching: HashSet<String>,
    /// Backoff deadline after a failed `fetch_threads` call, per mission.
    thread_retry_after: HashMap<String, Instant>,
    world: World,
    issues: Vec<Issue>,
    issues_state: String,
    error: Option<String>,
    connected: bool,
    initialized: bool,
    next_github: Option<Instant>,
    asking: bool,
    dirty_saved: bool,
    dirty_missions: bool,
    own_block: Option<String>,
    own_session_env: Option<String>,
    ui: mpsc::UnboundedSender<UiMsg>,
    view: watch::Sender<View>,
    internal_tx: mpsc::UnboundedSender<Internal>,
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// Finds the git directory (`.git` dir or worktree `gitdir:`) for `cwd`.
fn find_gitdir(cwd: &Path) -> Option<PathBuf> {
    let mut dir = Some(cwd);
    while let Some(d) = dir {
        let dotgit = d.join(".git");
        if dotgit.is_dir() {
            return Some(dotgit);
        }
        if let Ok(t) = std::fs::read_to_string(&dotgit) {
            if let Some(g) = t.lines().find_map(|l| l.strip_prefix("gitdir:")) {
                return Some(d.join(g.trim()));
            }
        }
        dir = d.parent();
    }
    None
}

/// The branch a folder's checkout is on, from its HEAD file: "HEAD" when detached, None outside a repo.
pub fn read_branch(cwd: &Path) -> Option<String> {
    let g = find_gitdir(cwd)?;
    let head = std::fs::read_to_string(g.join("HEAD")).ok()?;
    Some(head.trim().strip_prefix("ref: refs/heads/").unwrap_or("HEAD").to_string())
}

/// Parses `origin`'s GitHub `"owner/name"` from git config text.
/// Returns `None` if the config uses `[include]`/`[includeIf]` or `[url "..."]` rules that need `git`.
pub fn parse_git_config_origin(config: &str) -> Option<String> {
    let mut in_origin = false;
    let mut origin = String::new();
    for raw in config.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let inner = line[1..line.len() - 1].trim();
            let low = inner.to_ascii_lowercase();
            if low.starts_with("include") || low.starts_with("url ") || low.starts_with("url\t") {
                return None;
            }
            in_origin = if let Some(rest) = inner.strip_prefix("remote").or_else(|| inner.strip_prefix("REMOTE")) {
                rest.trim() == "\"origin\""
            } else {
                false
            };
            continue;
        }
        if in_origin {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case("url") {
                    let v = v.trim().trim_matches('"');
                    origin = urls::parse_remote(v).unwrap_or_default();
                }
            }
        }
    }
    Some(origin)
}

/// Reads `origin`'s `"owner/name"` directly from `.git/config` (handling worktree `commondir`).
/// Returns `Some("")` when `cwd` is outside a git repo or has no GitHub origin, and `None` when
/// `git` should be consulted (e.g. `[include]` or unreadable config).
pub fn read_origin_remote(cwd: &Path) -> Option<String> {
    let Some(g) = find_gitdir(cwd) else {
        return Some(String::new());
    };
    let config_path = match std::fs::read_to_string(g.join("commondir")) {
        Ok(rel) if !rel.trim().is_empty() => g.join(rel.trim()).join("config"),
        _ => g.join("config"),
    };
    let text = std::fs::read_to_string(&config_path).ok()?;
    parse_git_config_origin(&text)
}

async fn resolve_remote(cwd: &str) -> String {
    if let Some(r) = read_origin_remote(Path::new(cwd)) {
        return r;
    }
    git(cwd, &["remote", "get-url", "origin"])
        .await
        .ok()
        .and_then(|r| urls::parse_remote(&r))
        .unwrap_or_default()
}

async fn git(dir: &str, args: &[&str]) -> Result<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().await.context("git isn't installed")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("git {}: {}", args[0], err.trim().lines().last().unwrap_or("failed"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The clone of `repo` ("owner/name"): settings' `repos`, else <code dir>/<name> with that origin.
pub async fn find_clone(settings: &Settings, repo: &str) -> Result<String> {
    if let Some(p) = settings.repos.get(repo) {
        let path = expand(p);
        if !path.join(".git").exists() {
            bail!("No clone of {repo} at {}", path.display());
        }
        return Ok(path.to_string_lossy().into());
    }
    let name = repo.split('/').nth(1).ok_or_else(|| anyhow!("Name the repo as owner/name"))?;
    for d in &settings.code_dirs {
        let p = expand(d).join(name);
        if !p.join(".git").exists() {
            continue;
        }
        let p = p.to_string_lossy().to_string();
        let r = resolve_remote(&p).await;
        if !r.is_empty() && r.eq_ignore_ascii_case(repo) {
            return Ok(p);
        }
    }
    bail!("No clone of {repo} in {}. Clone it there, or add it under \"repos\" in settings.json", settings.code_dirs.join(", "))
}

impl Core {
    pub fn start(settings: Settings, dir: PathBuf, gh: Gh) -> (mpsc::UnboundedSender<Cmd>, watch::Receiver<View>, mpsc::UnboundedReceiver<UiMsg>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ui_tx, ui_rx) = mpsc::unbounded_channel();
        let (view_tx, view_rx) = watch::channel(View { settings: settings.clone(), ..Default::default() });
        let (internal_tx, internal_rx) = mpsc::unbounded_channel();
        let saved: Saved = read_json(&dir.join("board.json"));
        let missions: Vec<Mission> = read_json(&dir.join("missions.json"));
        let core = Core {
            rex: Rex::new(),
            gh,
            settings,
            saved,
            missions,
            info: HashMap::new(),
            branch_pr: HashMap::new(),
            mission_pr: HashMap::new(),
            threads: HashMap::new(),
            branches: HashMap::new(),
            since: HashMap::new(),
            worked: HashSet::new(),
            fetching: HashSet::new(),
            thread_retry_after: HashMap::new(),
            world: World::default(),
            issues: Vec::new(),
            issues_state: "Not loaded yet".into(),
            error: None,
            connected: false,
            initialized: false,
            next_github: Some(Instant::now()),
            asking: false,
            dirty_saved: false,
            dirty_missions: false,
            own_block: std::env::var("REX_BLOCK").ok().filter(|s| !s.is_empty()),
            own_session_env: std::env::var("REX_SESSION").ok().filter(|s| !s.is_empty()),
            ui: ui_tx,
            view: view_tx,
            internal_tx,
            dir,
        };
        tokio::spawn(core.run(cmd_rx, internal_rx));
        (cmd_tx, view_rx, ui_rx)
    }

    async fn run(mut self, mut cmds: mpsc::UnboundedReceiver<Cmd>, mut internal: mpsc::UnboundedReceiver<Internal>) {
        // Warm up the configured githubUser token in the background without blocking startup.
        if self.settings.github_user.is_some() {
            let gh = self.gh.clone();
            let ui = self.ui.clone();
            tokio::spawn(async move {
                if let Err(e) = gh.ensure_token().await {
                    let _ = ui.send(UiMsg::Error(e.to_string()));
                }
            });
        }
        let (ev_tx, mut events) = mpsc::unbounded_channel();
        let rex = self.rex.clone();
        // The event stream, restarted a few seconds after it ends.
        let ev_tx2 = ev_tx.clone();
        tokio::spawn(async move {
            loop {
                rex.follow(ev_tx2.clone()).await;
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });
        self.refresh().await;
        let mut pending: Option<Instant> = None;
        let mut fallback = tokio::time::interval_at(tokio::time::Instant::now() + FALLBACK, FALLBACK);
        fallback.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let debounce = async {
                match pending {
                    Some(at) => tokio::time::sleep_until(at.into()).await,
                    None => std::future::pending().await,
                }
            };
            let github_due = async {
                match self.next_github {
                    Some(at) if !self.asking => tokio::time::sleep_until(at.into()).await,
                    _ => std::future::pending().await,
                }
            };
            tokio::select! {
                Some(c) = events.recv() => {
                    self.handle_change(c, &mut pending).await;
                }
                _ = debounce => { pending = None; self.refresh().await; }
                Some(cmd) = cmds.recv() => { self.command(cmd).await; self.publish(None); }
                Some(msg) = internal.recv() => { self.internal(msg); self.advance(); self.publish(None); }
                _ = fallback.tick() => { self.refresh().await; }
                _ = github_due => { self.ask_github(); }
            }
        }
    }

    async fn handle_change(&mut self, c: Change, pending: &mut Option<Instant>) {
        if crate::timing::enabled() {
            let tag = match &c {
                Change::World => "world",
                Change::Status { .. } => "status",
                Change::StatusRemoved { .. } => "status_removed",
                Change::Title { .. } => "title",
                Change::Process { .. } => "process",
                Change::BlockClosed { .. } => "block_closed",
                Change::Lost(_) => "lost",
            };
            crate::timing::mark("rex_event", tag);
        }
        match c {
            Change::Lost(why) => {
                self.rex.reset_worker().await;
                self.connected = false;
                self.error = Some(format!("Lost Rex: {why}"));
                self.publish(None);
            }
            Change::World => {
                self.connected = true;
                pending.get_or_insert(Instant::now() + DEBOUNCE);
            }
            Change::Title { ref block, .. } => {
                self.connected = true;
                let bid = block.clone();
                let old_name = self.world.block(&bid).map(|(_, b)| {
                    let app = board::agent_of(b).map(|a| a.app);
                    board::name_of(b, app.as_deref())
                });
                if !self.world.apply(&c) {
                    pending.get_or_insert(Instant::now() + DEBOUNCE);
                    return;
                }
                let updated = self.world.block(&bid).map(|(_, b)| {
                    let a = board::agent_of(b);
                    let app = a.as_ref().map(|x| x.app.clone());
                    let name = board::name_of(b, app.as_deref());
                    (a.is_some(), name, app)
                });
                let Some((is_agent, new_name, app)) = updated else { return };
                // Spinner-only title changes clean to the same name: skip work and redraw.
                if old_name.as_deref() == Some(new_name.as_str()) {
                    return;
                }
                if is_agent {
                    let next = (new_name, app);
                    if self.saved.names.get(&bid) != Some(&next) {
                        self.saved.names.insert(bid, next);
                        self.dirty_saved = true;
                    }
                }
                self.publish(None);
            }
            Change::BlockClosed { ref block, .. } => {
                self.connected = true;
                let bid = block.clone();
                if !self.world.apply(&c) {
                    pending.get_or_insert(Instant::now() + DEBOUNCE);
                    return;
                }
                self.since.remove(&bid);
                self.advance();
                self.publish(None);
            }
            Change::Status { ref block, .. } | Change::StatusRemoved { ref block, .. } | Change::Process { ref block, .. } => {
                self.connected = true;
                let bid = block.clone();
                if !self.world.apply(&c) {
                    pending.get_or_insert(Instant::now() + DEBOUNCE);
                    return;
                }
                self.apply_block_update(&bid).await;
            }
        }
    }

    /// Processes an in-memory update to one block (status/process change): updates names,
    /// tracks mission work transitions, resolves remote if new cwd, captures only this block
    /// if its read signature changed and it isn't working, then advances, saves, and publishes.
    async fn apply_block_update(&mut self, bid: &str) {
        let info = self.world.block(bid).and_then(|(s, b)| {
            if !b.terminal || Some(&b.id) == self.own_block.as_ref() {
                return None;
            }
            let agent = board::agent_of(b);
            let state = agent.as_ref().map(|a| a.state.clone());
            let app = agent.as_ref().map(|a| a.app.clone());
            let name = board::name_of(b, app.as_deref());
            let cwd = b.process.as_ref().and_then(|p| p.cwd.clone());
            let at = b.records.iter().map(|r| r.updated_at.clone()).max().unwrap_or_default();
            Some((s.id.clone(), b.id.clone(), b.local, state, app, name, cwd, at))
        });
        let Some((sid, bid, local, state, app, name, cwd, at)) = info else {
            self.publish(None);
            return;
        };
        if state.is_some() {
            let next = (name, app);
            if self.saved.names.get(&bid) != Some(&next) {
                self.saved.names.insert(bid.clone(), next);
                self.dirty_saved = true;
            }
            if local {
                if let Some(c) = cwd.as_deref() {
                    if !self.saved.remotes.contains_key(c) {
                        let r = resolve_remote(c).await;
                        self.saved.remotes.insert(c.to_string(), r);
                        self.dirty_saved = true;
                    }
                }
            }
        }
        self.note_work_for(&bid, state.as_deref());
        if local && state.as_deref() != Some("working") {
            let word = match state.as_deref() { Some("done") => "idle", s => s.unwrap_or("") };
            let sig = format!("{READ_VERSION}|{word}|{at}");
            let first = !self.saved.sigs.contains_key(&bid);
            if self.saved.sigs.get(&bid) != Some(&sig) {
                self.saved.sigs.insert(bid.clone(), sig);
                self.dirty_saved = true;
                let lines = if first { FIRST_LINES } else { LATER_LINES };
                if let Ok(text) = self.rex.capture(&sid, &bid, lines).await {
                    let owners = self.session_owners(&sid);
                    self.ingest_capture(&sid, &bid, &text, &owners);
                    self.next_github = Some(Instant::now());
                }
            }
        }
        self.advance();
        self.publish(None);
    }

    fn session_owners(&self, sid: &str) -> Vec<String> {
        let Some(s) = self.world.sessions.iter().find(|s| s.id == sid) else { return Vec::new() };
        s.blocks
            .iter()
            .filter_map(|b| b.process.as_ref().and_then(|p| p.cwd.as_ref()))
            .filter_map(|c| self.saved.remotes.get(c))
            .filter(|r| !r.is_empty())
            .filter_map(|r| r.split('/').next().map(String::from))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect()
    }

    fn ingest_capture(&mut self, sid: &str, bid: &str, text: &str, owners: &[String]) {
        for url in urls::pr_refs(text, owners) {
            self.remember(sid, &url, bid, false);
        }
        for url in urls::created_links(text) {
            if let Some(e) = self.saved.found.get_mut(sid).and_then(|f| f.get_mut(&url)) {
                if e.creator.is_none() {
                    e.creator = Some(bid.to_string());
                    self.dirty_saved = true;
                }
            }
        }
        // A mission's implementer that says READY <url> has opened its PR.
        if let Some(url) = urls::ready_link(text) {
            if let Some(m) = self.missions.iter_mut().find(|m| m.implementer.block.as_deref() == Some(bid) && m.pr.is_none()) {
                m.pr = Some(url.clone());
                m.log.push(Note { at: now_ms(), text: format!("PR opened: {url}") });
                self.dirty_missions = true;
            }
        }
    }

    fn err(&self, e: impl std::fmt::Display) {
        let _ = self.ui.send(UiMsg::Error(e.to_string()));
    }

    fn info_msg(&self, s: impl Into<String>) {
        let _ = self.ui.send(UiMsg::Info(s.into()));
    }

    fn own_session(&self) -> Option<String> {
        let w = &self.world;
        self.own_block
            .as_ref()
            .and_then(|b| w.sessions.iter().find(|s| s.blocks.iter().any(|x| &x.id == b)))
            .or_else(|| self.own_session_env.as_ref().and_then(|e| w.sessions.iter().find(|s| crate::rex::same_id(e, &s.id))))
            .map(|s| s.id.clone())
    }

    /// Every terminal as a pane, per session.
    fn panes(&mut self) -> Vec<(String, Vec<Pane>)> {
        let now = now_ms();
        let mut out = Vec::new();
        let sessions = self.world.sessions.clone();
        for s in &sessions {
            let mut panes = Vec::new();
            for b in &s.blocks {
                if !b.terminal || Some(&b.id) == self.own_block.as_ref() {
                    continue;
                }
                let agent = board::agent_of(b);
                let state = agent.as_ref().map(|a| a.state.clone());
                let at = agent.as_ref().and_then(|a| board::parse_ms(&a.updated_at)).unwrap_or(now);
                let since = match (self.since.get(&b.id), &state) {
                    (Some((prev, t)), Some(st)) if prev == st => *t,
                    (_, Some(st)) => {
                        self.since.insert(b.id.clone(), (st.clone(), at));
                        at
                    }
                    _ => now,
                };
                let cwd = b.process.as_ref().and_then(|p| p.cwd.clone());
                let branch = if agent.is_some() && b.local { cwd.as_deref().and_then(|c| self.branch_of(c)) } else { None };
                panes.push(Pane {
                    block: b.id.clone(),
                    session: s.id.clone(),
                    window: b.window.clone(),
                    status: state.clone(),
                    app: agent.as_ref().map(|a| a.app.clone()),
                    msg: agent.as_ref().and_then(|a| a.msg.clone()),
                    name: board::name_of(b, agent.as_ref().map(|a| a.app.as_str())),
                    cwd,
                    branch,
                    since: state.map(|_| since),
                    local: b.local,
                });
            }
            out.push((s.id.clone(), panes));
        }
        out
    }

    fn branch_of(&mut self, cwd: &str) -> Option<String> {
        if let Some((at, b)) = self.branches.get(cwd) {
            if at.elapsed() < Duration::from_secs(10) {
                return b.clone();
            }
        }
        let b = read_branch(Path::new(cwd));
        self.branches.insert(cwd.to_string(), (Instant::now(), b.clone()));
        b
    }

    /// Reads Rex, then each terminal whose status changed, and moves missions along.
    async fn refresh(&mut self) {
        let t_world = if crate::timing::enabled() { Some(Instant::now()) } else { None };
        match self.rex.world().await {
            Ok(w) => {
                if let Some(t) = t_world {
                    crate::timing::mark("world", &format!("dur_us={} sessions={}", t.elapsed().as_micros(), w.sessions.len()));
                }
                self.world = w;
                self.connected = true;
                if self.error.as_deref().is_some_and(|e| e.starts_with("Lost Rex") || e.starts_with("Rex:")) {
                    self.error = None;
                }
            }
            Err(e) => {
                self.connected = false;
                self.error = Some(format!("Rex: {e}"));
                self.publish(None);
                return;
            }
        }
        let by_session = self.panes();
        self.note_work(&by_session);
        // Names, for groups of agents that end.
        for p in by_session.iter().flat_map(|(_, p)| p).filter(|p| p.status.is_some()) {
            let next = (p.name.clone(), p.app.clone());
            if self.saved.names.get(&p.block) != Some(&next) {
                self.saved.names.insert(p.block.clone(), next);
                self.dirty_saved = true;
            }
        }
        // Remotes first: they tell which owner a short "repo#12" belongs to.
        let cwds: HashSet<String> = by_session
            .iter()
            .flat_map(|(_, p)| p)
            .filter(|p| p.status.is_some() && p.local)
            .filter_map(|p| p.cwd.clone())
            .filter(|c| !self.saved.remotes.contains_key(c))
            .collect();
        for cwd in cwds {
            let r = resolve_remote(&cwd).await;
            self.saved.remotes.insert(cwd, r);
            self.dirty_saved = true;
        }
        // Collect every terminal whose program's status changed and isn't working.
        let mut to_capture: Vec<(String, String, usize, Vec<String>)> = Vec::new();
        for (sid, panes) in &by_session {
            let owners: Vec<String> = panes
                .iter()
                .filter_map(|p| p.cwd.as_ref().and_then(|c| self.saved.remotes.get(c)))
                .filter(|r| !r.is_empty())
                .filter_map(|r| r.split('/').next().map(String::from))
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            for p in panes.iter().filter(|p| p.local && p.status.as_deref() != Some("working")) {
                let word = match p.status.as_deref() { Some("done") => "idle", s => s.unwrap_or("") };
                let at = self.world.block(&p.block).map(|(_, b)| b.records.iter().map(|r| r.updated_at.clone()).max().unwrap_or_default()).unwrap_or_default();
                let sig = format!("{READ_VERSION}|{word}|{at}");
                let first = !self.saved.sigs.contains_key(&p.block);
                if self.saved.sigs.get(&p.block) == Some(&sig) {
                    continue;
                }
                self.saved.sigs.insert(p.block.clone(), sig);
                self.dirty_saved = true;
                to_capture.push((sid.clone(), p.block.clone(), if first { FIRST_LINES } else { LATER_LINES }, owners.clone()));
            }
        }
        // On cold start, publish the live world immediately before scanning scrollbacks.
        if !self.initialized && !to_capture.is_empty() {
            self.publish(Some(&by_session));
        }
        self.initialized = true;
        let mut read_any = false;
        if !to_capture.is_empty() {
            let t_cap = if crate::timing::enabled() { Some(Instant::now()) } else { None };
            let req: Vec<(String, String, usize)> = to_capture.iter().map(|(s, b, l, _)| (s.clone(), b.clone(), *l)).collect();
            if let Ok(results) = self.rex.capture_many(&req).await {
                if let Some(t) = t_cap {
                    crate::timing::mark("capture_many", &format!("count={} dur_us={}", req.len(), t.elapsed().as_micros()));
                }
                for ((sid, bid, _, owners), text) in to_capture.into_iter().zip(results) {
                    if let Some(text) = text {
                        read_any = true;
                        self.ingest_capture(&sid, &bid, &text, &owners);
                    }
                }
            }
        }
        if read_any {
            self.next_github = Some(Instant::now());
        }
        self.advance();
        self.publish(Some(&by_session));
    }

    fn note_work_for(&mut self, block: &str, state: Option<&str>) {
        let mut finished = Vec::new();
        for m in self.missions.iter().filter(|m| !m.closed_out) {
            let Some(w) = m.waiting_on else { continue };
            let mblock = match w { Waiting::Implementer => &m.implementer.block, Waiting::Reviewer => &m.reviewer.block };
            if mblock.as_deref() != Some(block) {
                continue;
            }
            let key = (m.id.clone(), w);
            match state {
                Some("working") => {
                    self.worked.insert(key);
                }
                Some("idle" | "done" | "error") if self.worked.contains(&key) => finished.push((m.id.clone(), w)),
                _ => {}
            }
        }
        for (id, w) in finished {
            self.worked.remove(&(id.clone(), w));
            self.fetch_threads(&id, Some(w));
            self.next_github = Some(Instant::now());
        }
    }

    /// Learns which prompted agents have worked and stopped: they're done with what they were told.
    fn note_work(&mut self, by_session: &[(String, Vec<Pane>)]) {
        let state_of = |b: &str| by_session.iter().flat_map(|(_, p)| p).find(|p| p.block == b).and_then(|p| p.status.clone());
        let mut finished = Vec::new();
        for m in self.missions.iter().filter(|m| !m.closed_out) {
            let Some(w) = m.waiting_on else { continue };
            let block = match w { Waiting::Implementer => &m.implementer.block, Waiting::Reviewer => &m.reviewer.block };
            let Some(block) = block else { continue };
            let key = (m.id.clone(), w);
            match state_of(block).as_deref() {
                Some("working") => {
                    self.worked.insert(key);
                }
                Some("idle" | "done" | "error") if self.worked.contains(&key) => finished.push((m.id.clone(), w)),
                _ => {}
            }
        }
        for (id, w) in finished {
            self.worked.remove(&(id.clone(), w));
            // What it did shows on GitHub: read the PR and its threads before moving on.
            self.fetch_threads(&id, Some(w));
            self.next_github = Some(Instant::now());
        }
    }

    fn remember(&mut self, session: &str, url: &str, by: &str, via_branch: bool) {
        if self.saved.rejected.contains_key(url) {
            return;
        }
        let now = now_ms();
        let s = self.saved.found.entry(session.to_string()).or_default();
        match s.get_mut(url) {
            None => {
                let mut e = Entry { at: now, ..Default::default() };
                if via_branch {
                    e.branch = Some(by.into());
                } else {
                    e.seen.insert(by.into(), now);
                }
                s.insert(url.into(), e);
                self.dirty_saved = true;
            }
            Some(e) if !via_branch && !e.seen.contains_key(by) => {
                e.seen.insert(by.into(), now);
                self.dirty_saved = true;
            }
            _ => {}
        }
    }

    fn info_of(&self, url: &str) -> Option<&Pr> {
        self.saved.closed.get(url).or_else(|| self.info.get(url))
    }

    fn branch_asks(&self) -> Vec<(BranchAsk, Option<(String, String)>)> {
        let mut out: Vec<(BranchAsk, Option<(String, String)>)> = Vec::new();
        for s in &self.world.sessions {
            for b in &s.blocks {
                if !b.local || board::agent_of(b).is_none() {
                    continue;
                }
                let Some(cwd) = b.process.as_ref().and_then(|p| p.cwd.clone()) else { continue };
                let Some(repo) = self.saved.remotes.get(&cwd).filter(|r| !r.is_empty()) else { continue };
                let Some(branch) = self.branches.get(&cwd).and_then(|x| x.1.clone()) else { continue };
                if !board::work_branch(Some(&branch)) {
                    continue;
                }
                out.push((BranchAsk { repo: repo.clone(), branch }, Some((s.id.clone(), b.id.clone()))));
            }
        }
        for m in self.missions.iter().filter(|m| !m.closed_out && m.dispatched && m.pr.is_none()) {
            out.push((BranchAsk { repo: m.repo.clone(), branch: m.branch.clone() }, None));
        }
        out
    }

    /// Asks GitHub about every PR and branch followed, in a spawned task.
    fn ask_github(&mut self) {
        let urls: Vec<String> = {
            let mut u: Vec<String> = self
                .saved
                .found
                .values()
                .flat_map(|f| f.keys().cloned())
                .chain(self.missions.iter().filter(|m| !m.closed_out).filter_map(|m| m.pr.clone()))
                .filter(|u| !self.saved.closed.contains_key(u))
                .collect();
            u.sort();
            u.dedup();
            u
        };
        let asks = self.branch_asks();
        let branches: Vec<BranchAsk> = asks.iter().map(|a| a.0.clone()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        let open_missions = self.missions.iter().any(|m| !m.closed_out && m.dispatched);
        if urls.is_empty() && branches.is_empty() {
            self.next_github = if open_missions { Some(Instant::now() + ACTIVE) } else { None };
            return;
        }
        let working = self.world.sessions.iter().flat_map(|s| &s.blocks).any(|b| board::agent_of(b).is_some_and(|a| a.state == "working"));
        let pending = self.info.values().any(|p| p.pending());
        self.next_github = Some(Instant::now() + if pending || working || open_missions { ACTIVE } else { SETTLED });
        self.asking = true;
        let gh = self.gh.clone();
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let mut info = BTreeMap::new();
            let mut by_branch = BTreeMap::new();
            let mut error = None;
            let n = urls.len().max(branches.len());
            let mut set = JoinSet::new();
            let mut i = 0;
            while i < n {
                let u = urls[i.min(urls.len())..(i + BATCH).min(urls.len())].to_vec();
                let b = branches[i.min(branches.len())..(i + BATCH).min(branches.len())].to_vec();
                if let Some(q) = crate::github::build_query(&u, &b) {
                    let gh = gh.clone();
                    set.spawn(async move {
                        gh.graphql(&q).await.map(|d| crate::github::read_result(&d, &u, &b))
                    });
                }
                i += BATCH;
            }
            while let Some(joined) = set.join_next().await {
                match joined {
                    Ok(Ok((a, c))) => {
                        info.extend(a);
                        by_branch.extend(c);
                    }
                    Ok(Err(e)) => {
                        if error.is_none() {
                            error = Some(e.to_string());
                        }
                    }
                    Err(_) => {}
                }
            }
            let _ = tx.send(Internal::Github { info, by_branch, error });
        });
    }

    fn fetch_threads(&mut self, id: &str, clear: Option<Waiting>) {
        let Some(url) = self.missions.iter().find(|m| m.id == id).and_then(|m| m.pr.clone()) else {
            let _ = self.internal_tx.send(Internal::Threads { id: id.into(), threads: Ok(Vec::new()), clear });
            return;
        };
        self.fetching.insert(id.to_string());
        let (gh, tx, id) = (self.gh.clone(), self.internal_tx.clone(), id.to_string());
        tokio::spawn(async move {
            // A PR's threads change while the agents work; the PR itself comes with the next poll.
            let threads = gh.threads(&url).await.map_err(|e| e.to_string());
            let _ = tx.send(Internal::Threads { id, threads, clear });
        });
    }

    fn internal(&mut self, msg: Internal) {
        match msg {
            Internal::Github { info, by_branch, error } => {
                self.asking = false;
                if let Some(e) = error {
                    self.error = Some(e);
                    return;
                }
                if self.error.as_deref().is_some_and(|e| e.starts_with("GitHub") || e.starts_with("gh ")) {
                    self.error = None;
                }
                let now = now_ms();
                for (url, pr) in info {
                    match pr {
                        None => {
                            for f in self.saved.found.values_mut() {
                                f.remove(&url);
                            }
                            self.saved.rejected.insert(url.clone(), now);
                            self.info.remove(&url);
                            self.dirty_saved = true;
                        }
                        Some(p) if !p.open() => {
                            self.info.remove(&url);
                            if self.saved.closed.get(&url) != Some(&p) {
                                self.saved.closed.insert(url, p);
                                self.dirty_saved = true;
                            }
                        }
                        Some(p) => {
                            // A head that moved, or threads that changed, on a mission's PR: read its threads.
                            let before = self.info.get(&url).map(|o| (o.head.clone(), o.open_threads));
                            if before != Some((p.head.clone(), p.open_threads)) {
                                if let Some(id) = self.missions.iter().find(|m| m.pr.as_deref() == Some(&url)).map(|m| m.id.clone()) {
                                    self.fetch_threads(&id, None);
                                }
                            }
                            self.info.insert(url, p);
                        }
                    }
                }
                let asks = self.branch_asks();
                for (ask, pr) in by_branch {
                    for (a, who) in asks.iter().filter(|(a, _)| *a == ask) {
                        match who {
                            Some((sid, block)) => {
                                let cwd = self.world.block(block).and_then(|(_, b)| b.process.as_ref().and_then(|p| p.cwd.clone())).unwrap_or_default();
                                self.branch_pr.insert(board::branch_key(&cwd, &a.branch), pr.clone());
                                if let Some(u) = &pr {
                                    let (sid, block, u) = (sid.clone(), block.clone(), u.clone());
                                    self.remember(&sid, &u, &block, true);
                                }
                            }
                            None => {
                                self.mission_pr.insert(format!("{}\n{}", a.repo, a.branch), pr.clone());
                                if let Some(u) = &pr {
                                    for m in self.missions.iter_mut().filter(|m| m.repo == a.repo && m.branch == a.branch && m.pr.is_none()) {
                                        m.pr = Some(u.clone());
                                        m.log.push(Note { at: now, text: format!("PR opened: {u}") });
                                        self.dirty_missions = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Internal::Threads { id, threads, clear } => {
                self.fetching.remove(&id);
                match threads {
                    Ok(t) => {
                        self.thread_retry_after.remove(&id);
                        self.threads.insert(id.clone(), t);
                    }
                    Err(e) => {
                        self.thread_retry_after.insert(id, Instant::now() + THREAD_RETRY_BACKOFF);
                        self.error = Some(format!("GitHub: review threads: {e}"));
                        return;
                    }
                }
                if let Some(w) = clear {
                    if let Some(m) = self.missions.iter_mut().find(|m| m.id == id) {
                        if m.waiting_on == Some(w) {
                            m.waiting_on = None;
                            m.log.push(Note { at: now_ms(), text: match w { Waiting::Reviewer => "The reviewer finished".into(), Waiting::Implementer => "The builder finished".into() } });
                            self.dirty_missions = true;
                        }
                    }
                }
            }
            Internal::Issues(r) => match r {
                Ok(list) => {
                    self.issues_state = if list.is_empty() { "No matching issues".into() } else { String::new() };
                    self.issues = list;
                }
                Err(e) => self.issues_state = e,
            },
            Internal::Dispatched { id, result } => {
                let Some(m) = self.missions.iter_mut().find(|m| m.id == id) else { return };
                match result {
                    Ok((block, window)) => {
                        m.implementer.block = Some(block);
                        m.window = Some(window);
                        m.dispatched = true;
                        m.waiting_on = Some(Waiting::Implementer);
                        m.log.push(Note { at: now_ms(), text: format!("Started with {}", m.implementer.agent) });
                        let _ = self.ui.send(UiMsg::Info(format!("Started {}", m.title)));
                        self.next_github = Some(Instant::now() + ACTIVE);
                    }
                    Err(e) => {
                        m.log.push(Note { at: now_ms(), text: format!("Could not start: {e}") });
                        let _ = self.ui.send(UiMsg::Error(format!("Could not start: {e}")));
                    }
                }
                self.dirty_missions = true;
            }
            Internal::ReviewStarted { id, result } => {
                let Some(m) = self.missions.iter_mut().find(|m| m.id == id) else { return };
                match result {
                    Ok(block) => {
                        if let Some(b) = block {
                            m.reviewer.block = Some(b);
                        }
                        m.log.push(Note { at: now_ms(), text: format!("Review pass {} started", m.round) });
                    }
                    Err(e) => {
                        // Undo the round, so it can be started again.
                        m.round = m.round.saturating_sub(1);
                        m.reviewed_head = None;
                        m.waiting_on = None;
                        m.log.push(Note { at: now_ms(), text: format!("Review didn't start: {e}") });
                        let _ = self.ui.send(UiMsg::Error(format!("Review didn't start: {e}")));
                    }
                }
                self.dirty_missions = true;
            }
            Internal::RoundSent { id, threads, result } => {
                let Some(m) = self.missions.iter_mut().find(|m| m.id == id) else { return };
                match result {
                    Ok(()) => {
                        for t in &threads {
                            if let Some(j) = m.verdicts.get_mut(t) {
                                j.sent = Some(m.round.max(1));
                            }
                        }
                        m.waiting_on = Some(Waiting::Implementer);
                        m.log.push(Note { at: now_ms(), text: format!("Pass {} sent: {} finding{}", m.round.max(1), threads.len(), if threads.len() == 1 { "" } else { "s" }) });
                        let _ = self.ui.send(UiMsg::Info(format!("Pass {} sent to the builder", m.round.max(1))));
                    }
                    Err(e) => {
                        let _ = self.ui.send(UiMsg::Error(format!("Couldn't send to builder: {e}")));
                    }
                }
                self.dirty_missions = true;
            }
            Internal::ClosedOut { id, notes } => {
                if let Some(m) = self.missions.iter_mut().find(|m| m.id == id) {
                    m.closed_out = true;
                    m.waiting_on = None;
                    m.log.push(Note { at: now_ms(), text: format!("Cleaned up. {}", notes.join(" ")) });
                    let _ = self.ui.send(UiMsg::Info(format!("Cleaned up {}. {}", m.title, notes.join(" "))));
                    self.dirty_missions = true;
                }
            }
        }
    }

    fn facts_of(&self, m: &Mission) -> (Option<Pr>, Vec<Thread>, Option<String>, Option<String>) {
        let state = |b: &Option<String>| {
            b.as_ref().and_then(|b| self.world.block(b)).map(|(_, blk)| board::agent_of(blk).map(|a| a.state).unwrap_or_else(|| "idle".into()))
        };
        let pr = m.pr.as_ref().and_then(|u| self.info_of(u)).cloned();
        (pr, self.threads.get(&m.id).cloned().unwrap_or_default(), state(&m.implementer.block), state(&m.reviewer.block))
    }

    fn status_of(&self, m: &Mission) -> Status {
        let (pr, threads, i, r) = self.facts_of(m);
        mission::status(
            m,
            &mission::Facts {
                pr: pr.as_ref(),
                threads: &threads,
                implementer: i.as_deref(),
                reviewer: r.as_deref(),
                auto_review: self.settings.auto_review,
                max_rounds: self.settings.max_rounds,
            },
        )
    }

    /// Takes the steps missions may take by themselves: starting a review pass.
    fn advance(&mut self) {
        if !self.connected {
            return;
        }
        // A mission with a PR and no threads read yet: read them (backing off after errors).
        let now = Instant::now();
        let unread: Vec<String> = self
            .missions
            .iter()
            .filter(|m| {
                !m.closed_out
                    && m.pr.is_some()
                    && !self.threads.contains_key(&m.id)
                    && !self.fetching.contains(&m.id)
                    && !self.thread_retry_after.get(&m.id).is_some_and(|&at| now < at)
            })
            .map(|m| m.id.clone())
            .collect();
        for id in unread {
            self.fetch_threads(&id, None);
        }
        let ids: Vec<String> = self
            .missions
            .iter()
            .filter(|m| !m.closed_out && m.dispatched && m.waiting_on.is_none())
            .filter(|m| m.pr.as_ref().is_some_and(|u| self.info.contains_key(u)) && self.threads.contains_key(&m.id))
            .map(|m| m.id.clone())
            .collect();
        for id in ids {
            let m = self.missions.iter().find(|m| m.id == id).unwrap();
            if self.status_of(m).next == Next::Review {
                self.start_review(&id);
            }
        }
    }

    fn start_review(&mut self, id: &str) {
        let Some(own) = self.own_session().or_else(|| self.missions.iter().find(|m| m.id == id).map(|m| m.session.clone())) else { return };
        let Some(m) = self.missions.iter_mut().find(|m| m.id == id) else { return };
        let Some(url) = m.pr.clone() else {
            self.err("No PR to review yet");
            return;
        };
        let head = self.info.get(&url).and_then(|p| p.head.clone());
        let since = m.reviewed_head.clone();
        let alive = |b: &Option<String>| b.as_ref().filter(|b| self.world.block(b).is_some()).cloned();
        let reviewer = alive(&m.reviewer.block);
        let anchor = alive(&m.implementer.block);
        let prompt = if reviewer.is_some() && m.round > 0 { mission::rereview_prompt(m, &url, since.as_deref()) } else { String::new() };
        m.round += 1;
        m.reviewed_head = head;
        m.waiting_on = Some(Waiting::Reviewer);
        self.worked.remove(&(m.id.clone(), Waiting::Reviewer));
        self.dirty_missions = true;
        let review_path = m.brief.trim_end_matches(".md").to_string() + "-review.md";
        let text = mission::review_brief(m, &url);
        let (rex, tx, settings) = (self.rex.clone(), self.internal_tx.clone(), self.settings.clone());
        let (session, wt, label, agent, mid) = (m.session.clone(), m.worktree.clone(), format!("{}-review", m.id), m.reviewer.agent.clone(), m.id.clone());
        let session = if self.world.sessions.iter().any(|s| s.id == session) { session } else { own };
        tokio::spawn(async move {
            let result: Result<Option<String>> = async {
                std::fs::write(&review_path, text)?;
                if let Some(b) = reviewer {
                    let p = if prompt.is_empty() { format!("Read and follow {review_path}") } else { prompt };
                    rex.say(&session, &b, &p).await?;
                    return Ok(None);
                }
                let argv = agent_argv(&settings, &agent, &format!("Read and follow {review_path}"))?;
                let block = match anchor {
                    Some(a) => rex.split(&session, &a, "below", &wt, &label, &argv).await?,
                    None => rex.new_window(&session, &wt, &label, &argv).await?.0,
                };
                Ok(Some(block))
            }
            .await;
            let _ = tx.send(Internal::ReviewStarted { id: mid, result: result.map_err(|e| e.to_string()) });
        });
    }

    async fn command(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Refresh => {
                self.thread_retry_after.clear();
                self.next_github = Some(Instant::now());
                self.refresh().await;
            }
            Cmd::Triage => {
                self.issues_state = "Loading…".into();
                let (gh, tx, queries) = (self.gh.clone(), self.internal_tx.clone(), self.settings.triage.clone());
                tokio::spawn(async move {
                    let mut set = JoinSet::new();
                    for (idx, q) in queries.into_iter().enumerate() {
                        let gh = gh.clone();
                        set.spawn(async move { (idx, gh.issues(&q).await) });
                    }
                    let mut parts: Vec<(usize, Vec<Issue>)> = Vec::new();
                    while let Some(joined) = set.join_next().await {
                        match joined {
                            Ok((idx, Ok(list))) => parts.push((idx, list)),
                            Ok((_, Err(e))) => {
                                let _ = tx.send(Internal::Issues(Err(e.to_string())));
                                return;
                            }
                            Err(_) => {}
                        }
                    }
                    parts.sort_by_key(|(idx, _)| *idx);
                    let mut all: Vec<Issue> = Vec::new();
                    for (_, list) in parts {
                        for i in list {
                            if !all.iter().any(|x| x.url == i.url) {
                                all.push(i);
                            }
                        }
                    }
                    let _ = tx.send(Internal::Issues(Ok(all)));
                });
            }
            Cmd::Focus { block } => {
                let Some((s, b)) = self.world.block(&block) else { return self.err("That pane is gone") };
                if let Err(e) = self.rex.focus(&s.id, &b.id, b.window.as_deref()).await {
                    self.err(format!("Couldn't go there: {e}"));
                }
            }
            Cmd::Question { block } => {
                let Some((s, b)) = self.world.block(&block) else { return self.err("That pane is gone") };
                let name = board::name_of(b, board::agent_of(b).as_ref().map(|a| a.app.as_str()));
                match self.rex.capture(&s.id, &b.id, 80).await {
                    Ok(text) => {
                        let options = rounds::parse_options(&rounds::screen_tail(&text, 40));
                        let mut screen = rounds::screen_tail(&text, 28);
                        // The choices are listed below the screen: cut them, and what follows, from it.
                        if let Some(first) = options.first() {
                            let mark = format!("{}. {}", first.n, first.label);
                            if let Some(i) = screen.rfind(&mark) {
                                screen = screen[..screen[..i].rfind('\n').unwrap_or(0)].to_string();
                            }
                        }
                        let _ = self.ui.send(UiMsg::Question { block: b.id.clone(), name, screen, options });
                    }
                    Err(e) => self.err(format!("Couldn't read {name}: {e}")),
                }
            }
            Cmd::Answer { block, n } => {
                let Some((s, b)) = self.world.block(&block) else { return self.err("That pane is gone") };
                let (sid, bid) = (s.id.clone(), b.id.clone());
                let r: Result<String> = async {
                    let text = self.rex.capture(&sid, &bid, 80).await?;
                    let options = rounds::parse_options(&rounds::screen_tail(&text, 40));
                    let keys = rounds::option_keys(&options, n).ok_or_else(|| anyhow!("Its choices changed: there's no {n} now"))?;
                    self.rex.keys(&sid, &bid, &keys).await?;
                    Ok(options.iter().find(|o| o.n == n).map(|o| o.label.clone()).unwrap_or_default())
                }
                .await;
                match r {
                    Ok(label) => self.info_msg(format!("Answered: {n}. {label}")),
                    Err(e) => self.err(e),
                }
            }
            Cmd::Say { block, text } => {
                let Some((s, b)) = self.world.block(&block) else { return self.err("That pane is gone") };
                if Some(&b.id) == self.own_block.as_ref() {
                    return self.err("That's Weft itself");
                }
                match self.rex.say(&s.id.clone(), &b.id.clone(), text.trim_end()).await {
                    Ok(()) => self.info_msg(format!("Sent {} characters", text.trim_end().chars().count())),
                    Err(e) => self.err(format!("Not sent: {e}")),
                }
            }
            Cmd::CiRound { url } | Cmd::ThreadsRound { url } if urls::parse_pr(&url).is_none() => self.err(format!("Not a PR: {url}")),
            Cmd::CiRound { url } => self.preview(url, true),
            Cmd::ThreadsRound { url } => self.preview(url, false),
            Cmd::Open { url } => {
                let _ = Command::new("open").arg(&url).status().await;
            }
            Cmd::NewMission(d) => match self.new_mission(d).await {
                Ok((id, path)) => {
                    // The UI asks about the mission once the brief is edited: it must have it by then.
                    self.publish(None);
                    let _ = self.ui.send(UiMsg::Edit { id, path });
                }
                Err(e) => { let _ = self.ui.send(UiMsg::DraftError(e.to_string())); }
            },
            Cmd::Discard { id } => {
                if let Some(i) = self.missions.iter().position(|m| m.id == id && !m.dispatched) {
                    let m = self.missions.remove(i);
                    let _ = std::fs::remove_file(&m.brief);
                    self.dirty_missions = true;
                    self.info_msg(format!("Discarded {}", m.title));
                }
            }
            Cmd::Dispatch { id } => self.dispatch(&id),
            Cmd::Review { id } => {
                let busy = |m: &Mission| m.waiting_on == Some(Waiting::Reviewer) && m.reviewer.block.as_ref().is_some_and(|b| self.world.block(b).is_some());
                if self.missions.iter().any(|m| m.id == id && busy(m)) {
                    return self.err("The reviewer is on it already");
                }
                self.start_review(&id)
            }
            Cmd::Verdict { id, thread, verdict, note } => {
                if let Some(m) = self.missions.iter_mut().find(|m| m.id == id) {
                    match verdict {
                        Some(v) => {
                            m.verdicts.insert(thread, Judged { verdict: v, note, sent: None });
                        }
                        None => {
                            m.verdicts.remove(&thread);
                        }
                    }
                    self.dirty_missions = true;
                }
            }
            Cmd::SendRound { id } => self.send_round(&id),
            Cmd::CloseOut { id } => self.close_out(&id),
        }
    }

    fn preview(&self, url: String, ci: bool) {
        let (gh, ui) = (self.gh.clone(), self.ui.clone());
        tokio::spawn(async move {
            let r = if ci {
                gh.ci_round(&url).await
            } else {
                gh.threads(&url).await.and_then(|t| {
                    if !t.iter().any(|t| !t.resolved) {
                        bail!("No unresolved review threads");
                    }
                    let (o, n, x) = urls::parse_pr(&url).unwrap();
                    Ok(rounds::threads_message(&url, x, &format!("{o}/{n}"), &t))
                })
            };
            let _ = ui.send(match r {
                Ok(text) => UiMsg::Preview { title: if ci { "CI failure".into() } else { "Review threads".into() }, text, url },
                Err(e) => UiMsg::Error(e.to_string()),
            });
        });
    }

    async fn new_mission(&mut self, d: Draft) -> Result<(String, String)> {
        if d.title.trim().is_empty() {
            bail!("Give the change a title");
        }
        let repo = urls::repo_name(&d.repo).ok_or_else(|| anyhow!("Name the repo as owner/name"))?.to_string();
        let session = self.own_session().or_else(|| self.world.sessions.first().map(|s| s.id.clone())).ok_or_else(|| anyhow!("No Rex session to start agents in"))?;
        let clone = find_clone(&self.settings, &repo).await?;
        let base = git(&clone, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
            .await
            .map(|b| b.trim_start_matches("origin/").to_string())
            .unwrap_or_else(|_| "main".into());
        let branch = if d.branch.trim().is_empty() { mission::branch_for(&d.title, d.source.as_deref()) } else { d.branch.trim().to_string() };
        let name = repo.split('/').nth(1).unwrap();
        let worktree = expand(&self.settings.worktrees).join(name).join(&branch).to_string_lossy().to_string();
        let mut id = mission::slug(&d.title);
        let taken: HashSet<&str> = self.missions.iter().map(|m| m.id.as_str()).collect();
        if taken.contains(id.as_str()) {
            id = (2..).map(|n| format!("{id}-{n}")).find(|c| !taken.contains(c.as_str())).unwrap();
        }
        let briefs = self.dir.join("briefs");
        std::fs::create_dir_all(&briefs)?;
        let rules_path = briefs.join("_rules.md");
        if !rules_path.exists() {
            std::fs::write(&rules_path, mission::DEFAULT_RULES)?;
        }
        let rules = std::fs::read_to_string(&rules_path).unwrap_or_else(|_| mission::DEFAULT_RULES.into());
        let brief = briefs.join(format!("{id}.md")).to_string_lossy().to_string();
        let m = Mission {
            id: id.clone(),
            title: d.title.trim().into(),
            source: d.source.filter(|s| !s.trim().is_empty()),
            repo,
            clone,
            worktree,
            branch,
            base,
            brief: brief.clone(),
            session,
            implementer: Role { agent: d.implementer, block: None },
            reviewer: Role { agent: d.reviewer, block: None },
            created_at: now_ms(),
            ..Default::default()
        };
        std::fs::write(&brief, mission::brief(&m, &d.body, &rules))?;
        self.missions.push(m);
        self.dirty_missions = true;
        Ok((id, brief))
    }

    fn dispatch(&mut self, id: &str) {
        let Some(m) = self.missions.iter().find(|m| m.id == id).cloned() else { return };
        if m.dispatched {
            return self.err("Already started");
        }
        let session = if self.world.sessions.iter().any(|s| s.id == m.session) { m.session.clone() } else { self.own_session().unwrap_or(m.session.clone()) };
        let (rex, tx, settings) = (self.rex.clone(), self.internal_tx.clone(), self.settings.clone());
        self.info_msg(format!("Starting {}…", m.title));
        tokio::spawn(async move {
            let r: Result<(String, String)> = async {
                if Path::new(&m.worktree).exists() {
                    bail!("{} exists already", m.worktree);
                }
                git(&m.clone, &["fetch", "origin", &m.base]).await?;
                if let Some(parent) = Path::new(&m.worktree).parent() {
                    std::fs::create_dir_all(parent)?;
                }
                git(&m.clone, &["worktree", "add", "-b", &m.branch, &m.worktree, &format!("origin/{}", m.base)]).await?;
                let argv = agent_argv(&settings, &m.implementer.agent, &format!("Read and follow {}", m.brief))?;
                rex.new_window(&session, &m.worktree, &m.id, &argv).await
            }
            .await;
            let _ = tx.send(Internal::Dispatched { id: m.id, result: r.map_err(|e| e.to_string()) });
        });
    }

    fn send_round(&mut self, id: &str) {
        let Some(m) = self.missions.iter().find(|m| m.id == id) else { return };
        let Some(url) = m.pr.clone() else { return self.err("No PR yet") };
        let threads = self.threads.get(id).cloned().unwrap_or_default();
        let open: Vec<&Thread> = threads.iter().filter(|t| !t.resolved).collect();
        if open.iter().any(|t| !m.verdicts.contains_key(&t.id)) {
            return self.err("Choose fix or drop for each finding first");
        }
        let items: Vec<(&Thread, Verdict, &str)> = open
            .iter()
            .filter_map(|t| m.verdicts.get(&t.id).filter(|j| j.sent.is_none()).map(|j| (*t, j.verdict, j.note.as_str())))
            .collect();
        if items.is_empty() {
            return self.err("Nothing new to send");
        }
        let Some(block) = m.implementer.block.clone().filter(|b| self.world.block(b).is_some()) else {
            return self.err("The builder's pane is gone");
        };
        if self.world.block(&block).and_then(|(_, b)| board::agent_of(b)).is_some_and(|a| a.state == "blocked") {
            return self.err("Answer the builder's question first");
        }
        let text = match rounds::round_message(&url, m.round.max(1), &items) {
            Ok(text) => text,
            Err(e) => return self.err(e),
        };
        let ids: Vec<String> = items.iter().map(|(t, _, _)| t.id.clone()).collect();
        let (rex, tx, session, mid) = (self.rex.clone(), self.internal_tx.clone(), self.world.block(&block).unwrap().0.id.clone(), m.id.clone());
        self.worked.remove(&(mid.clone(), Waiting::Implementer));
        tokio::spawn(async move {
            let r = rex.say(&session, &block, &text).await;
            let _ = tx.send(Internal::RoundSent { id: mid, threads: ids, result: r.map_err(|e| e.to_string()) });
        });
    }

    fn close_out(&mut self, id: &str) {
        let Some(m) = self.missions.iter().find(|m| m.id == id).cloned() else { return };
        let blocks: Vec<(String, String)> = [&m.implementer.block, &m.reviewer.block]
            .into_iter()
            .flatten()
            .filter_map(|b| self.world.block(b).map(|(s, b)| (s.id.clone(), b.id.clone())))
            .collect();
        let merged = m.pr.as_ref().and_then(|u| self.info_of(u)).is_some_and(|p| p.state == "MERGED");
        let (rex, tx) = (self.rex.clone(), self.internal_tx.clone());
        tokio::spawn(async move {
            let mut notes = Vec::new();
            for (s, b) in blocks {
                let _ = rex.close(&s, &b).await;
            }
            if m.dispatched && Path::new(&m.worktree).exists() {
                match git(&m.clone, &["worktree", "remove", &m.worktree]).await {
                    Ok(_) => notes.push("Worktree removed.".to_string()),
                    Err(e) => notes.push(format!("Worktree kept ({e}).")),
                }
            }
            if m.dispatched {
                // Only a merged branch is deleted; anything else stays for you to look at.
                let flag = if merged { "-D" } else { "-d" };
                match git(&m.clone, &["branch", flag, &m.branch]).await {
                    Ok(_) => notes.push("Branch deleted.".to_string()),
                    Err(_) => notes.push(format!("Branch {} kept.", m.branch)),
                }
            }
            let _ = tx.send(Internal::ClosedOut { id: m.id, notes });
        });
    }

    fn save(&mut self) {
        if self.dirty_saved {
            self.dirty_saved = false;
            let now = now_ms();
            let live: HashSet<&str> = self.world.sessions.iter().flat_map(|s| s.blocks.iter().map(|b| b.id.as_str())).collect();
            let sessions: HashSet<&str> = self.world.sessions.iter().map(|s| s.id.as_str()).collect();
            if !live.is_empty() {
                self.saved.sigs.retain(|b, _| live.contains(b.as_str()));
                let named: HashSet<String> = self.saved.found.values().flat_map(|f| f.values()).flat_map(|e| e.seen.keys().cloned().chain(e.creator.clone())).collect();
                self.saved.names.retain(|b, _| live.contains(b.as_str()) || named.contains(b));
                let gone: Vec<String> = self
                    .saved
                    .found
                    .iter()
                    .filter(|(sid, f)| !sessions.contains(sid.as_str()) && f.values().all(|e| now - e.at > KEEP_MS))
                    .map(|(s, _)| s.clone())
                    .collect();
                for s in gone {
                    if let Some(f) = self.saved.found.remove(&s) {
                        for u in f.keys() {
                            self.saved.closed.remove(u);
                        }
                    }
                }
            }
            self.saved.rejected.retain(|_, at| now - *at < REJECTED_MS);
            if let Err(e) = write_json(&self.dir.join("board.json"), &self.saved) {
                self.error = Some(format!("Can't save: {e}"));
            }
        }
        if self.dirty_missions {
            self.dirty_missions = false;
            if let Err(e) = write_json(&self.dir.join("missions.json"), &self.missions) {
                self.error = Some(format!("Can't save changes: {e}"));
            }
        }
    }

    fn loading_pr(&self, m: &Mission) -> bool {
        !m.closed_out && m.dispatched && m.pr.as_ref().is_some_and(|url| {
            self.info_of(url).is_none_or(|p| p.open() && !self.threads.contains_key(&m.id))
        })
    }

    fn publish(&mut self, precomputed: Option<&[(String, Vec<Pane>)]>) {
        let now = now_ms();
        let own = self.own_session();
        let mut panes = match precomputed {
            Some(p) => p.to_vec(),
            None => self.panes(),
        };
        // Weft's own session first.
        panes.sort_by_key(|(sid, _)| Some(sid) != own.as_ref());
        let mut sessions = Vec::new();
        for (sid, ps) in &panes {
            let Some(s) = self.world.sessions.iter().find(|s| &s.id == sid) else { continue };
            let entries = self.saved.found.get(sid);
            let prs: Vec<(&Pr, &Entry)> = entries.map(|f| f.iter().filter_map(|(u, e)| self.info_of(u).map(|p| (p, e))).collect()).unwrap_or_default();
            let (groups, older) = board::groups_of(board::Input { panes: ps, prs, branch_pr: &self.branch_pr, names: &self.saved.names, now });
            sessions.push(SessionView { id: s.id.clone(), short: short_id(&s.id), label: s.label.clone(), groups, older });
        }
        let missions: Vec<MissionView> = self
            .missions
            .iter()
            .map(|m| {
                let (pr, threads, i, r) = self.facts_of(m);
                let mut status = mission::status(
                    m,
                    &mission::Facts {
                        pr: pr.as_ref(),
                        threads: &threads,
                        implementer: i.as_deref(),
                        reviewer: r.as_deref(),
                        auto_review: self.settings.auto_review,
                        max_rounds: self.settings.max_rounds,
                    },
                );
                // The Rex snapshot often arrives before GitHub. An unread PR isn't a missing
                // builder, and unread findings aren't evidence that a change is ready.
                if self.loading_pr(m) && i.as_deref() != Some("blocked") && r.as_deref() != Some("blocked") {
                    status.needs = None;
                    if status.stage == Stage::Ready {
                        status.stage = Stage::Review;
                    }
                }
                MissionView { status, m: m.clone(), pr, threads, implementer: i, reviewer: r }
            })
            .collect();
        let inbox = inbox::queue(&sessions, &missions, &self.saved.first_seen, now);
        if self.initialized && self.connected {
            let waits = inbox::waits(&inbox, &self.saved.first_seen, |url| {
                (self.info_of(url).is_none() && self.saved.found.values().any(|f| f.contains_key(url)))
                    || self.missions.iter().any(|m| m.pr.as_deref() == Some(url) && self.loading_pr(m))
            });
            if waits != self.saved.first_seen {
                self.saved.first_seen = waits;
                self.dirty_saved = true;
            }
        }
        if self.initialized {
            self.save();
        }
        let next = View {
            own_session: own,
            sessions,
            missions,
            issues: self.issues.clone(),
            issues_state: self.issues_state.clone(),
            error: self.error.clone(),
            inbox,
            connected: self.connected,
            settings: self.settings.clone(),
        };
        let sent = self.view.send_if_modified(|cur| {
            if *cur == next {
                false
            } else {
                *cur = next;
                true
            }
        });
        if sent && crate::timing::enabled() {
            let cur = self.view.borrow();
            let pane_count: usize = cur.sessions.iter().map(|s| s.groups.len()).sum();
            crate::timing::mark(
                "publish",
                &format!("connected={} sessions={} groups={} needs={}", cur.connected, cur.sessions.len(), pane_count, cur.needs_count()),
            );
        }
    }
}

/// The argv that starts "profile:model" with `prompt`.
pub fn agent_argv(settings: &Settings, agent: &str, prompt: &str) -> Result<Vec<String>> {
    let (id, model) = agent.split_once(':').unwrap_or((agent, ""));
    let p = settings.profile(id).ok_or_else(|| anyhow!("No agent \"{id}\" in settings"))?;
    let model = if model.is_empty() { p.models.first().cloned().unwrap_or_default() } else { model.to_string() };
    Ok(p.argv(&model, prompt))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_missing_configured_clone_is_a_draft_error() {
        let mut settings = Settings::default();
        settings.repos.insert("acme/billing-api".into(), "Cargo.toml/billing-api".into());
        let error = find_clone(&settings, "acme/billing-api").await.unwrap_err();
        assert!(error.to_string().contains("No clone of acme/billing-api"));
    }

    #[test]
    fn reads_a_branch_from_a_worktree_head() {
        let d = std::env::temp_dir().join(format!("weft-test-{}", std::process::id()));
        let wt = d.join("wt/sub");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(d.join("gitdir")).unwrap();
        std::fs::write(d.join("wt/.git"), format!("gitdir: {}\n", d.join("gitdir").display())).unwrap();
        std::fs::write(d.join("gitdir/HEAD"), "ref: refs/heads/fix-login\n").unwrap();
        assert_eq!(read_branch(&wt).as_deref(), Some("fix-login"));
        std::fs::write(d.join("gitdir/HEAD"), "abc123\n").unwrap();
        assert_eq!(read_branch(&wt).as_deref(), Some("HEAD"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn reads_origin_remote_from_repo_and_worktree_config() {
        let d = std::env::temp_dir().join(format!("weft-remote-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        // Normal repo
        let repo = d.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(
            repo.join(".git/config"),
            "[core]\n\trepositoryformatversion = 0\n[remote \"origin\"]\n\turl = git@github.com:acme/billing-api.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n",
        )
        .unwrap();
        assert_eq!(read_origin_remote(&repo).as_deref(), Some("acme/billing-api"));

        // Worktree referencing commondir
        let wt_gitdir = repo.join(".git/worktrees/feat");
        let wt = d.join("wt/sub");
        std::fs::create_dir_all(&wt_gitdir).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt_gitdir.join("commondir"), "../..\n").unwrap();
        std::fs::write(d.join("wt/.git"), format!("gitdir: {}\n", wt_gitdir.display())).unwrap();
        assert_eq!(read_origin_remote(&wt).as_deref(), Some("acme/billing-api"));

        // Include or url.insteadOf falls back to None (consult git)
        assert_eq!(parse_git_config_origin("[include]\n\tpath = extra\n[remote \"origin\"]\n\turl = https://github.com/acme/web\n"), None);
        assert_eq!(parse_git_config_origin("[url \"ssh://git@github.com/\"]\n\tinsteadOf = https://github.com/\n"), None);

        // Non-repo returns Some("") without needing git
        let plain = d.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(read_origin_remote(&plain).as_deref(), Some(""));

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn agent_argv_uses_the_profile() {
        let s = Settings::default();
        assert_eq!(agent_argv(&s, "claude:sonnet", "Read b.md").unwrap(), vec!["claude", "--model", "sonnet", "Read b.md"]);
        assert!(agent_argv(&s, "nobody:x", "p").is_err());
    }
}
