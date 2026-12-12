//! The UI's state and keys. Drawing is in ui.rs; everything that changes the world goes to the core
//! as a `Cmd`.

use crate::board::{Column, Group};
use crate::board::inbox;
use crate::engine::{Cmd, Draft, MissionView, UiMsg, View};
use crate::mission::Stage;
use crate::rounds::{Choice, Verdict};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::time::Instant;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Missions,
    Agents,
    Triage,
}

pub const TABS: [Tab; 3] = [Tab::Missions, Tab::Agents, Tab::Triage];

/// One row of a list: a heading, or something to select.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Heading(String),
    Mission(usize),
    /// (session, group)
    Agent(usize, usize),
    /// (session, group, card)
    Card(usize, usize, usize),
    Issue(usize),
    Note(String),
}

impl Row {
    pub fn selectable(&self) -> bool {
        !matches!(self, Row::Heading(_) | Row::Note(_))
    }

    fn identity<'a>(&self, view: &'a View) -> Option<(&'a str, &'a str)> {
        match *self {
            Row::Mission(i) => Some(("", &view.missions[i].m.id)),
            Row::Agent(s, g) => Some((&view.sessions[s].id, &view.sessions[s].groups[g].id)),
            Row::Card(s, g, c) => Some((&view.sessions[s].id, &view.sessions[s].groups[g].cards[c].pr.url)),
            Row::Issue(i) => Some(("", &view.issues[i].url)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Field {
    pub label: &'static str,
    pub text: String,
    /// For a choice: what there is to choose from.
    pub choices: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Form {
    pub fields: Vec<Field>,
    pub at: usize,
    pub issue: Option<crate::github::Issue>,
    pub reviewer_touched: bool,
    pub error: Option<(usize, String)>,
    pub saving: bool,
}

pub const F_TITLE: usize = 0;
pub const F_REPO: usize = 1;
pub const F_BRANCH: usize = 2;
pub const F_SOURCE: usize = 3;
pub const F_IMPL: usize = 4;
pub const F_REVIEW: usize = 5;

#[derive(Debug, Clone)]
pub enum After {
    Say(String),
    Drop { id: String, thread: String },
}

#[derive(Debug, Clone)]
pub enum Confirm {
    Dispatch(String),
    CloseOut(String),
    Discard(String),
}

/// Who a message can go to: (block, name, note).
pub type Target = (String, String, String);

#[derive(Debug, Clone)]
pub struct Preview {
    pub title: String,
    pub text: String,
    pub targets: Vec<Target>,
    pub sel: usize,
    pub scroll: u16,
    pub edited: bool,
}

#[derive(Debug, Clone)]
pub enum Modal {
    Form(Form),
    Question { block: String, name: String, screen: String, options: Vec<Choice>, sel: usize },
    Input { title: String, text: String, then: After },
    Preview(Preview),
    Confirm { text: String, then: Confirm },
    Help { scroll: u16 },
}

/// What the main loop does outside the TUI: open an editor.
#[derive(Debug, Clone)]
pub enum Outside {
    /// Edit a mission's brief, then ask whether to dispatch it.
    Brief { id: String, path: String },
    /// Return the edited text to the same preview for confirmation.
    Message(Preview),
}

pub struct App {
    pub tab: Tab,
    pub view: View,
    pub sel: [usize; 3],
    pub badge: Option<std::ops::Range<u16>>,
    /// Expand the selected item to fill the screen.
    pub detail: bool,
    /// Giving verdicts: the selected finding.
    pub verdicts: Option<usize>,
    pub modal: Option<Modal>,
    pub toast: Option<(String, bool, Instant)>,
    pub outside: Option<Outside>,
    pub started: Instant,
    pub motion: Option<Instant>,
    pub quit: bool,
    pub wide: bool,
    pub graphics: Option<crate::graphics::Graphics>,
    tx: mpsc::UnboundedSender<Cmd>,
    triage_loaded: bool,
}

impl App {
    pub fn new(tx: mpsc::UnboundedSender<Cmd>) -> Self {
        App {
            tab: Tab::Missions,
            view: View::default(),
            sel: [0; 3],
            badge: None,
            detail: false,
            verdicts: None,
            modal: None,
            toast: None,
            outside: None,
            started: Instant::now(),
            motion: None,
            quit: false,
            wide: true,
            graphics: None,
            tx,
            triage_loaded: false,
        }
    }

    fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }

    pub fn toast(&mut self, s: impl Into<String>, error: bool) {
        self.toast = Some((s.into(), error, Instant::now()));
    }

    // ---- rows ----

    pub fn update(&mut self, view: View) {
        if self.view.missions.iter().zip(&view.missions).any(|(old, new)| old.status != new.status)
            || self.view.inbox != view.inbox
        {
            self.motion = Some(Instant::now());
        }
        let deciding = self.verdicts.and_then(|i| {
            let m = self.mission()?;
            let thread = m.threads.iter().filter(|t| !t.resolved).nth(i)?;
            Some((m.m.id.clone(), thread.id.clone()))
        });
        let previous = TABS.map(|tab| self.selected_on(tab));
        let old = std::mem::replace(&mut self.view, view);
        for (i, row) in previous.into_iter().enumerate() {
            let Some(id) = row.and_then(|r| r.identity(&old)) else { continue };
            let rows = self.selectable_rows(TABS[i]);
            let request = (TABS[i] == Tab::Missions).then(|| old.inbox.get(self.sel[i])).flatten();
            self.sel[i] = request.and_then(|item| self.view.inbox.iter().position(|r| r.key == item.key))
                .or_else(|| rows.iter().position(|r| r.identity(&self.view) == Some(id)))
                .unwrap_or_else(|| self.sel[i].min(rows.len().saturating_sub(1)));
        }
        if let Some((id, thread)) = deciding {
            let Some(m) = self.mission().filter(|m| m.m.id == id) else {
                return self.leave_decisions("Change no longer available. Stopped deciding.");
            };
            self.verdicts = m.threads.iter().filter(|t| !t.resolved).position(|t| t.id == thread);
            if self.verdicts.is_none() {
                self.leave_decisions("Finding no longer open. Stopped deciding.");
            }
        }
    }

    fn leave_decisions(&mut self, message: &str) {
        self.verdicts = None;
        if matches!(self.modal, Some(Modal::Input { then: After::Drop { .. }, .. })) {
            self.modal = None;
        }
        self.detail = false;
        self.toast(message, true);
    }

    pub fn mission_rows(&self) -> Vec<Row> {
        let ms = &self.view.missions;
        let done = |m: &MissionView| m.m.closed_out;
        let draft = |m: &MissionView| !done(m) && m.status.stage == Stage::Draft;
        let mut rows = Vec::new();
        let section = |title: &str, f: &dyn Fn(&MissionView) -> bool, rows: &mut Vec<Row>| {
            let idx: Vec<usize> = (0..ms.len()).filter(|&i| f(&ms[i])).collect();
            if !idx.is_empty() {
                rows.push(Row::Heading(format!("{title} · {}", idx.len())));
                rows.extend(idx.into_iter().rev().map(Row::Mission));
            }
        };
        if !self.view.inbox.is_empty() {
            rows.push(Row::Heading(format!("Needs you · {}", self.view.needs_count())));
            rows.extend(self.view.inbox.iter().map(|item| match item.target {
                inbox::Target::Change(m) => Row::Mission(m),
                inbox::Target::Agent(s, g) => Row::Agent(s, g),
                inbox::Target::Pr(s, g, c) => Row::Card(s, g, c),
            }));
        }
        section("In progress", &|m| !done(m) && !draft(m) && !m.needs_you(), &mut rows);
        section("Drafts", &|m| draft(m), &mut rows);
        section("Finished", &|m| done(m), &mut rows);
        if rows.is_empty() {
            rows.push(Row::Note("No changes yet. Press n to write a brief or 3 to pick an issue.".into()));
        }
        rows
    }

    pub fn agent_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (si, s) in self.view.sessions.iter().enumerate() {
            if s.groups.is_empty() {
                continue;
            }
            let own = self.view.own_session.as_deref() == Some(&s.id);
            rows.push(Row::Heading(format!("{}{}", if s.label.is_empty() { &s.short } else { &s.label }, if own { " · this session" } else { "" })));
            for (gi, g) in s.groups.iter().enumerate() {
                rows.push(Row::Agent(si, gi));
                rows.extend((0..g.cards.len()).map(|ci| Row::Card(si, gi, ci)));
            }
            if s.older > 0 {
                rows.push(Row::Note(format!("{} merged or closed earlier", s.older)));
            }
        }
        if rows.is_empty() {
            rows.push(Row::Note("No agents running in Rex.".into()));
        }
        rows
    }

    pub fn triage_rows(&self) -> Vec<Row> {
        if self.view.issues.is_empty() {
            let s = if self.view.issues_state.is_empty() { "No matching issues".into() } else { self.view.issues_state.clone() };
            return vec![Row::Note(s)];
        }
        (0..self.view.issues.len()).map(Row::Issue).collect()
    }

    pub fn rows(&self) -> Vec<Row> {
        self.rows_for(self.tab)
    }

    fn rows_for(&self, tab: Tab) -> Vec<Row> {
        match tab {
            Tab::Missions => self.mission_rows(),
            Tab::Agents => self.agent_rows(),
            Tab::Triage => self.triage_rows(),
        }
    }

    fn tab_i(&self) -> usize {
        self.tab as usize
    }

    fn selectable_rows(&self, tab: Tab) -> Vec<Row> {
        let mut rows = self.rows_for(tab);
        rows.retain(Row::selectable);
        rows
    }

    fn selected_on(&self, tab: Tab) -> Option<Row> {
        let rows = self.selectable_rows(tab);
        rows.get(self.sel[tab as usize]).or_else(|| rows.last()).cloned()
    }

    pub fn context(&self) -> Tab {
        match self.selected() {
            Some(Row::Agent(..) | Row::Card(..)) => Tab::Agents,
            _ => self.tab,
        }
    }

    /// The selected row, kept on something selectable.
    pub fn selected(&self) -> Option<Row> {
        self.selected_on(self.tab)
    }

    pub fn selected_index(&self) -> usize {
        let n = self.rows().iter().filter(|r| r.selectable()).count();
        self.sel[self.tab_i()].min(n.saturating_sub(1))
    }

    fn move_sel(&mut self, d: i64) {
        let n = self.rows().iter().filter(|r| r.selectable()).count();
        let i = self.tab_i();
        let sel = &mut self.sel[i];
        if n == 0 {
            return;
        }
        let next = ((*sel).min(n - 1) as i64 + d).clamp(0, n as i64 - 1) as usize;
        if *sel != next {
            *sel = next;
            self.motion = Some(Instant::now());
        }
    }

    pub fn mission(&self) -> Option<&MissionView> {
        match self.selected()? {
            Row::Mission(i) => self.view.missions.get(i),
            _ => None,
        }
    }

    pub fn group(&self) -> Option<&Group> {
        match self.selected()? {
            Row::Agent(s, g) | Row::Card(s, g, _) => self.view.sessions.get(s)?.groups.get(g),
            _ => None,
        }
    }

    /// The PR in focus on the Agents tab: the selected card, or the agent's first that needs it.
    fn agent_pr(&self, want: impl Fn(&crate::board::Card) -> bool) -> Option<String> {
        match self.selected()? {
            Row::Card(s, g, c) => Some(self.view.sessions[s].groups[g].cards[c].pr.url.clone()),
            Row::Agent(..) => {
                let g = self.group()?;
                g.cards.iter().find(|c| want(c)).or(g.cards.first()).map(|c| c.pr.url.clone())
            }
            _ => None,
        }
    }

    /// The open findings of the selected mission.
    pub fn findings(&self) -> Vec<&crate::rounds::Thread> {
        self.mission().map(|m| m.threads.iter().filter(|t| !t.resolved).collect()).unwrap_or_default()
    }

    // ---- messages from the core ----

    pub fn on_msg(&mut self, msg: UiMsg) {
        match msg {
            UiMsg::Info(s) => self.toast(s, false),
            UiMsg::Error(s) => self.toast(s, true),
            UiMsg::Question { block, name, screen, options } => {
                let sel = options.iter().position(|o| o.selected).unwrap_or(0);
                self.modal = Some(Modal::Question { block, name, screen, options, sel });
            }
            UiMsg::Preview { title, text, url } => {
                let targets = self.targets_for(&url);
                self.modal = Some(Modal::Preview(Preview { title, text, targets, sel: 0, scroll: 0, edited: false }));
            }
            UiMsg::DraftError(error) => {
                if let Some(Modal::Form(f)) = &mut self.modal {
                    f.saving = false;
                    f.at = F_REPO;
                    f.error = Some((F_REPO, error));
                } else {
                    self.toast(error, true);
                }
            }
            UiMsg::Edit { id, path } => {
                self.modal = None;
                self.switch(Tab::Missions);
                self.outside = Some(Outside::Brief { id, path });
            }
        }
    }

    /// Who a message about `url` can go to: the PR's own agent first, while it runs; then the other
    /// agents of its session, after a "nobody yet" that keeps anyone from being picked by mistake.
    fn targets_for(&self, url: &str) -> Vec<Target> {
        let live = |g: &Group| g.agent.is_some() && !g.ended;
        let to = |g: &Group, note: &str| (g.id.clone(), g.name.clone(), note.to_string());
        let mission = self.view.missions.iter().find(|m| m.m.pr.as_deref() == Some(url));
        let home = self.view.sessions.iter().find(|s| s.groups.iter().any(|g| g.cards.iter().any(|c| c.pr.url == url)));
        let owner = home.and_then(|s| s.groups.iter().find(|g| g.cards.iter().any(|c| c.pr.url == url))).filter(|g| live(g));
        let mut out: Vec<Target> = Vec::new();
        if let Some(builder) = mission.and_then(|m| m.m.implementer.block.as_deref()).and_then(|b| self.view.pane(b)) {
            out.push((builder.block.clone(), builder.name.clone(), "builder".into()));
        } else if let Some(g) = owner {
            out.push(to(g, "the PR's agent"));
        } else {
            out.push((String::new(), "Nobody yet".into(), "The PR's agent isn't running: pick one below".into()));
        }
        let pool: Vec<&Group> = match home {
            Some(s) => s.groups.iter().collect(),
            None => self.view.sessions.iter().flat_map(|s| &s.groups).collect(),
        };
        for g in pool.into_iter().filter(|g| live(g)) {
            if !out.iter().any(|t| t.0 == g.id) {
                out.push(to(g, g.app.as_deref().unwrap_or("")));
            }
        }
        out
    }

    // ---- keys ----

    pub fn on_mouse(&mut self, event: MouseEvent) -> bool {
        if event.kind == MouseEventKind::Down(MouseButton::Left) && event.row == 0
            && self.badge.as_ref().is_some_and(|r| r.contains(&event.column))
            && self.modal.is_none() && self.verdicts.is_none()
        {
            self.jump_to_needs();
            return true;
        }
        false
    }

    pub fn on_key(&mut self, k: KeyEvent) {
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        if let Some(m) = self.modal.take() {
            self.modal_key(m, k);
            return;
        }
        if let Some(i) = self.verdicts {
            self.verdict_key(i, k);
            return;
        }
        match k.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.modal = Some(Modal::Help { scroll: 0 }),
            KeyCode::Char('i') => self.jump_to_needs(),
            KeyCode::Char('1') => self.switch(Tab::Missions),
            KeyCode::Char('2') => self.switch(Tab::Agents),
            KeyCode::Char('3') => self.switch(Tab::Triage),
            KeyCode::Tab => self.switch(TABS[(self.tab_i() + 1) % 3]),
            KeyCode::BackTab => self.switch(TABS[(self.tab_i() + 2) % 3]),
            KeyCode::Down | KeyCode::Char('j') => self.move_sel(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_sel(-1),
            KeyCode::PageDown => self.move_sel(10),
            KeyCode::PageUp => self.move_sel(-10),
            KeyCode::Home => self.move_sel(-10_000),
            KeyCode::End => self.move_sel(10_000),
            KeyCode::Char('R') => {
                self.send(Cmd::Refresh);
                if self.tab == Tab::Triage {
                    self.send(Cmd::Triage);
                }
                self.toast("Refreshing", false);
            }
            KeyCode::Char('n') => self.new_form(None),
            KeyCode::Char(' ') if self.selected().is_some() => self.detail = !self.detail,
            KeyCode::Esc if self.detail => self.detail = false,
            _ => match self.context() {
                Tab::Missions => self.mission_key(k),
                Tab::Agents => self.agent_key(k),
                Tab::Triage => self.triage_key(k),
            },
        }
    }

    fn jump_to_needs(&mut self) {
        self.switch(Tab::Missions);
        self.sel[Tab::Missions as usize] = 0;
        if self.view.inbox.is_empty() {
            self.toast("Nothing needs you", false);
        }
    }

    fn switch(&mut self, t: Tab) {
        self.tab = t;
        self.detail = false;
        if t == Tab::Triage && !self.triage_loaded {
            self.triage_loaded = true;
            self.send(Cmd::Triage);
        }
    }

    fn mission_key(&mut self, k: KeyEvent) {
        let Some(m) = self.mission().cloned() else { return };
        let id = m.m.id.clone();
        let alive = |b: &Option<String>| b.clone().filter(|b| self.view.pane(b).is_some());
        match k.code {
            KeyCode::Enter if !self.wide => self.detail = true,
            KeyCode::Enter | KeyCode::Char('f') | KeyCode::Char('v') => {
                if self.findings().is_empty() {
                    if k.code != KeyCode::Enter {
                        self.toast("No open findings", false);
                    }
                } else {
                    self.detail = true;
                    self.verdicts = Some(self.findings().iter().position(|t| !m.m.verdicts.contains_key(&t.id)).unwrap_or(0));
                }
            }
            KeyCode::Char('d') if m.status.stage == Stage::Draft => {
                self.modal = Some(Modal::Confirm { text: dispatch_text(&m, &self.view.settings), then: Confirm::Dispatch(id) })
            }
            KeyCode::Char('e') if m.status.stage == Stage::Draft => self.outside = Some(Outside::Brief { id, path: m.m.brief.clone() }),
            KeyCode::Char('X') if m.status.stage == Stage::Draft => {
                self.modal = Some(Modal::Confirm { text: format!("Discard the draft \"{}\" and its brief?", m.m.title), then: Confirm::Discard(id) })
            }
            KeyCode::Char('r') => self.send(Cmd::Review { id }),
            KeyCode::Char('s') => self.send(Cmd::SendRound { id }),
            KeyCode::Char('g') => match m.asking().map(String::from).or_else(|| alive(&m.m.implementer.block)) {
                Some(b) => self.send(Cmd::Focus { block: b }),
                None => self.toast("The builder's pane is gone", true),
            },
            KeyCode::Char('G') => match alive(&m.m.reviewer.block) {
                Some(b) => self.send(Cmd::Focus { block: b }),
                None => self.toast("No reviewer pane", true),
            },
            KeyCode::Char('a') => {
                let asking = m.asking().map(String::from);
                match asking.or(alive(&m.m.implementer.block)) {
                    Some(b) => self.send(Cmd::Question { block: b }),
                    None => self.toast("Nobody to answer", true),
                }
            }
            KeyCode::Char('c') => match &m.m.pr {
                Some(u) => self.send(Cmd::CiRound { url: u.clone() }),
                None => self.toast("No PR yet", true),
            },
            KeyCode::Char('o') => match m.m.pr.clone().or(m.m.source.clone().filter(|s| s.starts_with("https://"))) {
                Some(u) => self.send(Cmd::Open { url: u }),
                None => self.toast("No PR yet", true),
            },
            KeyCode::Char('x') if m.m.dispatched && !m.m.closed_out => self.modal = Some(Modal::Confirm {
                text: format!(
                    "Clean up \"{}\"?{}\n\nClose both panes and remove the worktree if clean:\n{}\nDelete the branch if merged.",
                    m.m.title, if m.pr.as_ref().is_some_and(|p| p.open()) { " The PR stays open." } else { "" }, m.m.worktree
                ),
                then: Confirm::CloseOut(id),
            }),
            _ => {}
        }
    }

    fn decide(&mut self, id: String, thread: String, verdict: Verdict, note: String) {
        self.send(Cmd::Verdict { id, thread, verdict: Some(verdict), note });
        let (Some(i), Some(m)) = (self.verdicts, self.mission()) else { return };
        let open = self.findings();
        if let Some(next) = (i + 1..open.len()).chain(0..i).find(|&j| !m.m.verdicts.contains_key(&open[j].id)) {
            self.verdicts = Some(next);
        }
    }

    fn verdict_key(&mut self, i: usize, k: KeyEvent) {
        let Some(m) = self.mission().cloned() else {
            self.verdicts = None;
            return;
        };
        let f = self.findings();
        if f.is_empty() {
            self.verdicts = None;
            return;
        }
        let i = i.min(f.len() - 1);
        let t = f[i].clone();
        let id = m.m.id.clone();
        match k.code {
            KeyCode::Char('?') => self.modal = Some(Modal::Help { scroll: 0 }),
            KeyCode::Esc | KeyCode::Char('q') => {
                self.verdicts = None;
                if self.wide {
                    self.detail = false;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => self.verdicts = Some((i + 1).min(f.len() - 1)),
            KeyCode::Up | KeyCode::Char('k') => self.verdicts = Some(i.saturating_sub(1)),
            KeyCode::Char('y') | KeyCode::Char('+') => {
                self.decide(id, t.id, Verdict::Keep, String::new());
            }
            KeyCode::Char('n') | KeyCode::Char('-') => {
                let note = m.m.verdicts.get(&t.id).map(|j| j.note.clone()).unwrap_or_default();
                self.modal = Some(Modal::Input { title: format!("Why drop {}?", t.place()), text: note, then: After::Drop { id, thread: t.id } });
            }
            KeyCode::Char('u') => self.send(Cmd::Verdict { id, thread: t.id, verdict: None, note: String::new() }),
            KeyCode::Char('o') => {
                if let Some(l) = t.link() {
                    self.send(Cmd::Open { url: l.to_string() });
                }
            }
            KeyCode::Char('s') => {
                self.send(Cmd::SendRound { id });
                self.verdicts = None;
            }
            _ => {}
        }
    }

    fn agent_key(&mut self, k: KeyEvent) {
        let Some(g) = self.group().cloned() else { return };
        let block = g.agent.as_ref().map(|a| a.block.clone());
        match k.code {
            KeyCode::Enter | KeyCode::Char('g') => match block {
                Some(b) => self.send(Cmd::Focus { block: b }),
                None => self.toast("That agent has ended", true),
            },
            KeyCode::Char('a') => match block {
                Some(b) => self.send(Cmd::Question { block: b }),
                None => self.toast("That agent has ended", true),
            },
            KeyCode::Char('m') => match block {
                Some(b) => self.modal = Some(Modal::Input { title: format!("Message {}", g.name), text: String::new(), then: After::Say(b) }),
                None => self.toast("That agent has ended", true),
            },
            KeyCode::Char('c') => match self.agent_pr(|c| c.pr.failing()) {
                Some(u) => {
                    self.toast("Reading the failed checks…", false);
                    self.send(Cmd::CiRound { url: u })
                }
                None => self.toast("No PR here", true),
            },
            KeyCode::Char('t') => match self.agent_pr(|c| c.pr.open_threads > 0) {
                Some(u) => {
                    self.toast("Reading the review threads…", false);
                    self.send(Cmd::ThreadsRound { url: u })
                }
                None => self.toast("No PR here", true),
            },
            KeyCode::Char('o') => match self.agent_pr(|c| c.column == Column::Needs) {
                Some(u) => self.send(Cmd::Open { url: u }),
                None => self.toast("No PR here", true),
            },
            _ => {}
        }
    }

    fn triage_key(&mut self, k: KeyEvent) {
        let Some(Row::Issue(i)) = self.selected() else { return };
        let issue = self.view.issues[i].clone();
        match k.code {
            KeyCode::Enter => self.new_form(Some(issue)),
            KeyCode::Char('o') => self.send(Cmd::Open { url: issue.url }),
            _ => {}
        }
    }

    fn new_form(&mut self, issue: Option<crate::github::Issue>) {
        let s = &self.view.settings;
        let choices = s.choices();
        let implementer = s.implementer.clone();
        let reviewer = s.reviewer_for(&implementer);
        let text = |t: &str| t.to_string();
        let (title, repo, source) = match &issue {
            Some(i) => (i.title.clone(), i.repo.clone(), i.url.clone()),
            None => (String::new(), self.default_repo(), String::new()),
        };
        let field = |label, t: String, c: &[String]| Field { label, text: t, choices: c.to_vec() };
        self.modal = Some(Modal::Form(Form {
            fields: vec![
                field("Title", title, &[]),
                field("Repo", repo, &[]),
                field("Branch", text(""), &[]),
                field("Source", source, &[]),
                field("Builder", implementer, &choices),
                field("Reviewer", reviewer, &choices),
            ],
            at: if issue.is_some() { F_IMPL } else { F_TITLE },
            issue,
            reviewer_touched: false,
            error: None,
            saving: false,
        }));
    }

    /// The repo of the last mission, as a starting point.
    fn default_repo(&self) -> String {
        self.view.missions.iter().max_by_key(|m| m.m.created_at).map(|m| m.m.repo.clone()).unwrap_or_default()
    }

    fn modal_key(&mut self, m: Modal, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match m {
            Modal::Help { mut scroll } => {
                match k.code {
                    KeyCode::Esc | KeyCode::Char('?') => return,
                    KeyCode::Down | KeyCode::Char('j') => scroll = scroll.saturating_add(1),
                    KeyCode::Up | KeyCode::Char('k') => scroll = scroll.saturating_sub(1),
                    KeyCode::PageDown | KeyCode::Char(' ') => scroll = scroll.saturating_add(10),
                    KeyCode::PageUp => scroll = scroll.saturating_sub(10),
                    KeyCode::Home => scroll = 0,
                    KeyCode::End => scroll = u16::MAX,
                    _ => {}
                }
                self.modal = Some(Modal::Help { scroll });
            }
            Modal::Confirm { text, then } => match k.code {
                KeyCode::Char('y') | KeyCode::Enter => match then {
                    Confirm::Dispatch(id) => self.send(Cmd::Dispatch { id }),
                    Confirm::CloseOut(id) => self.send(Cmd::CloseOut { id }),
                    Confirm::Discard(id) => self.send(Cmd::Discard { id }),
                },
                KeyCode::Char('n') | KeyCode::Esc => {
                    if let Confirm::Dispatch(_) = then {
                        self.toast("Draft saved. Press d to start or e to edit the brief.", false);
                    }
                }
                _ => self.modal = Some(Modal::Confirm { text, then }),
            },
            Modal::Question { block, name, screen, options, mut sel } => match k.code {
                KeyCode::Esc => {}
                KeyCode::Down | KeyCode::Char('j') if !options.is_empty() => {
                    sel = (sel + 1).min(options.len() - 1);
                    self.modal = Some(Modal::Question { block, name, screen, options, sel });
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    sel = sel.saturating_sub(1);
                    self.modal = Some(Modal::Question { block, name, screen, options, sel });
                }
                KeyCode::Enter if !options.is_empty() => self.send(Cmd::Answer { block, n: options[sel].n }),
                KeyCode::Char(c) if c.is_ascii_digit() && options.iter().any(|o| o.n == c.to_digit(10).unwrap()) => {
                    self.send(Cmd::Answer { block, n: c.to_digit(10).unwrap() })
                }
                KeyCode::Char('m') => self.modal = Some(Modal::Input { title: format!("Message {name}"), text: String::new(), then: After::Say(block) }),
                KeyCode::Char('g') => self.send(Cmd::Focus { block }),
                _ => self.modal = Some(Modal::Question { block, name, screen, options, sel }),
            },
            Modal::Input { title, mut text, then } => match k.code {
                KeyCode::Esc => {}
                KeyCode::Enter if !k.modifiers.contains(KeyModifiers::ALT) => match then {
                    After::Say(block) if !text.trim().is_empty() => self.send(Cmd::Say { block, text }),
                    After::Say(_) => {}
                    After::Drop { .. } if text.trim().is_empty() => self.modal = Some(Modal::Input { title, text, then }),
                    After::Drop { id, thread } => self.decide(id, thread, Verdict::Drop, text),
                },
                KeyCode::Enter => {
                    text.push('\n');
                    self.modal = Some(Modal::Input { title, text, then });
                }
                KeyCode::Backspace => {
                    text.pop();
                    self.modal = Some(Modal::Input { title, text, then });
                }
                KeyCode::Char('u') if ctrl => self.modal = Some(Modal::Input { title, text: String::new(), then }),
                KeyCode::Char(c) if !ctrl => {
                    text.push(c);
                    self.modal = Some(Modal::Input { title, text, then });
                }
                _ => self.modal = Some(Modal::Input { title, text, then }),
            },
            Modal::Preview(mut p) => {
                match k.code {
                    KeyCode::Esc => return,
                    KeyCode::Down | KeyCode::Char('j') => p.sel = (p.sel + 1).min(p.targets.len().saturating_sub(1)),
                    KeyCode::Up | KeyCode::Char('k') => p.sel = p.sel.saturating_sub(1),
                    KeyCode::PageDown | KeyCode::Char(' ') => p.scroll = p.scroll.saturating_add(10),
                    KeyCode::PageUp => p.scroll = p.scroll.saturating_sub(10),
                    KeyCode::Enter | KeyCode::Char('e') => {
                        let block = &p.targets[p.sel].0;
                        if block.is_empty() {
                            self.toast("Pick who gets it", true);
                        } else if k.code == KeyCode::Char('e') {
                            self.outside = Some(Outside::Message(p));
                            return;
                        } else if p.text.trim().is_empty() {
                            self.toast("Nothing to send", true);
                        } else {
                            self.send(Cmd::Say { block: block.clone(), text: p.text });
                            return;
                        }
                    }
                    _ => {}
                }
                self.modal = Some(Modal::Preview(p));
            }
            Modal::Form(mut f) => {
                if f.saving {
                    self.modal = Some(Modal::Form(f));
                    return;
                }
                let choice = !f.fields[f.at].choices.is_empty();
                if matches!(k.code, KeyCode::Backspace | KeyCode::Char(_)) && f.error.as_ref().is_some_and(|(i, _)| *i == f.at) {
                    f.error = None;
                }
                match k.code {
                    KeyCode::Esc => return,
                    KeyCode::Char('s') if ctrl => return self.submit(f),
                    KeyCode::Enter if f.at == f.fields.len() - 1 => return self.submit(f),
                    KeyCode::Enter | KeyCode::Tab | KeyCode::Down => f.at = (f.at + 1) % f.fields.len(),
                    KeyCode::BackTab | KeyCode::Up => f.at = (f.at + f.fields.len() - 1) % f.fields.len(),
                    KeyCode::Left | KeyCode::Right if choice => {
                        let field = &mut f.fields[f.at];
                        let n = field.choices.len();
                        let i = field.choices.iter().position(|c| *c == field.text).unwrap_or(0);
                        let j = if k.code == KeyCode::Right { (i + 1) % n } else { (i + n - 1) % n };
                        field.text = field.choices[j].clone();
                        if f.at == F_REVIEW {
                            f.reviewer_touched = true;
                        }
                        if f.at == F_IMPL && !f.reviewer_touched {
                            f.fields[F_REVIEW].text = self.view.settings.reviewer_for(&f.fields[F_IMPL].text);
                        }
                    }
                    KeyCode::Backspace if !choice => {
                        f.fields[f.at].text.pop();
                    }
                    KeyCode::Char('u') if ctrl && !choice => f.fields[f.at].text.clear(),
                    KeyCode::Char(c) if !ctrl && !choice => f.fields[f.at].text.push(c),
                    _ => {}
                }
                self.modal = Some(Modal::Form(f));
            }
        }
    }

    fn submit(&mut self, mut f: Form) {
        let v = |i: usize| f.fields[i].text.trim().to_string();
        if v(F_TITLE).is_empty() {
            f.at = F_TITLE;
            f.error = Some((F_TITLE, "Enter a title".into()));
            self.modal = Some(Modal::Form(f));
            return;
        }
        let Some(repo) = crate::urls::repo_name(&f.fields[F_REPO].text) else {
            f.at = F_REPO;
            f.error = Some((F_REPO, "Name the repo as owner/name".into()));
            self.modal = Some(Modal::Form(f));
            return;
        };
        f.error = None;
        self.send(Cmd::NewMission(Draft {
            title: v(F_TITLE),
            repo: repo.to_string(),
            branch: v(F_BRANCH),
            source: Some(v(F_SOURCE)).filter(|s| !s.is_empty()),
            body: f.issue.as_ref().map(|i| i.body.clone()).unwrap_or_default(),
            implementer: v(F_IMPL),
            reviewer: v(F_REVIEW),
        }));
        f.saving = true;
        self.modal = Some(Modal::Form(f));
    }

    pub fn edited_message(&mut self, mut preview: Preview, text: String) {
        preview.text = text;
        preview.scroll = 0;
        preview.edited = true;
        self.modal = Some(Modal::Preview(preview));
    }

    /// After the brief was edited: ask whether to dispatch it.
    pub fn edited_brief(&mut self, id: &str) {
        if let Some(i) = self.selectable_rows(Tab::Missions).iter().position(|r| r.identity(&self.view) == Some(("", id))) {
            self.sel[Tab::Missions as usize] = i;
        }
        let Some(m) = self.view.missions.iter().find(|m| m.m.id == id) else { return };
        self.modal = Some(Modal::Confirm { text: dispatch_text(m, &self.view.settings), then: Confirm::Dispatch(id.into()) });
    }
}

fn dispatch_text(m: &MissionView, settings: &crate::settings::Settings) -> String {
    let review = if settings.auto_review && settings.max_rounds > 0 {
        format!("automatic for up to {} passes", settings.max_rounds)
    } else { "on request".into() };
    format!(
        "Start \"{}\"?\n\nBranch    {} from origin/{}\nWorktree  {}\nBuilder   {} in a new window\nReviewer  {} ({review})",
        m.m.title, m.m.branch, m.m.base, m.m.worktree, m.m.implementer.agent, m.m.reviewer.agent
    )
}
