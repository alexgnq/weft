//! The Agents view's groups and columns, worked out from Rex's blocks and GitHub's PRs. Pure, so it
//! is tested without Rex.
//!
//! In a session, every agent is a group, and each PR goes under the agent that created it: the
//! terminal that ran `gh pr create` for it, else the agent alone in its own worktree on the PR's
//! branch, else the agent that first printed or named it.

use crate::github::Pr;
use crate::rex::{Block, Record};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

pub mod inbox;

pub const BASE: &[&str] = &["main", "master", "trunk", "develop"];
pub const DAY_MS: i64 = 86_400_000;
/// The app name Weft reports its own status under: never an agent.
pub const SELF_APP: &str = "rex-orchestrator";
const AGENTS: &[&str] = &["claude", "codex", "copilot", "opencode", "pi", "gemini", "aider"];
const SHELLS: &[&str] = &["zsh", "bash", "fish", "sh", "dash", "ksh", "tcsh", "nu", "pwsh", "xonsh", "elvish", "login"];

pub fn work_branch(b: Option<&str>) -> bool {
    b.is_some_and(|b| !b.is_empty() && !BASE.contains(&b))
}

fn rank(state: &str) -> u8 {
    match state {
        "blocked" => 4,
        "error" => 3,
        "working" => 2,
        "done" => 1,
        _ => 0,
    }
}

fn prog(s: &str) -> String {
    let base = s.rsplit('/').next().unwrap_or(s).trim_start_matches('-').to_lowercase();
    for ext in [".mjs", ".js", ".cjs", ".py"] {
        if let Some(b) = base.strip_suffix(ext) {
            return b.to_string();
        }
    }
    base
}

/// What the program in a block reports: (app, state, msg, updated_at), or None when it's no agent.
/// An agent is a block with a status record that names an app, or a known agent in the foreground.
/// Records left behind by a program that exited (a shell is in the foreground again) don't count.
pub fn agent_of(b: &Block) -> Option<Record> {
    let p = b.process.as_ref();
    let names = p.map(|p| [prog(&p.script), prog(&p.argv0), prog(&p.name)]).unwrap_or_default();
    let known = names.iter().find(|n| AGENTS.contains(&n.as_str())).cloned();
    let shell = known.is_none() && p.is_some_and(|p| SHELLS.contains(&prog(&p.name).as_str()));
    let mut records: Vec<&Record> =
        if shell { vec![] } else { b.records.iter().filter(|r| !r.app.is_empty() && r.app != SELF_APP).collect() };
    if records.is_empty() {
        return known.map(|app| Record { id: String::new(), app, state: "idle".into(), msg: None, updated_at: String::new() });
    }
    // The record that matters most: one that asks, then one that failed, then one that works.
    records.sort_by(|a, b| rank(&b.state).cmp(&rank(&a.state)).then(b.updated_at.cmp(&a.updated_at)));
    let r = records[0].clone();
    let state = if rank(&r.state) > 0 || r.state == "idle" { r.state.clone() } else { "idle".into() };
    Some(Record { state, ..r })
}

/// Drops an agent's status glyph or spinner before its title ("⠋ Fixing", "[ ! ] Codex").
pub fn clean(s: &str) -> String {
    let mut t = s.trim();
    loop {
        if let Some(r) = t.strip_prefix("[ ! ] ").or_else(|| t.strip_prefix("[ . ] ")) {
            t = r;
            continue;
        }
        match t.chars().next() {
            Some(c) if !(c.is_alphanumeric() || "([{<\"'«‘“~/".contains(c)) => t = &t[c.len_utf8()..],
            _ => break,
        }
    }
    t.trim().to_string()
}

/// An agent's name: its cleaned title, else its block's label (not Rex's default "shell"), else its
/// app, else its folder.
pub fn name_of(b: &Block, app: Option<&str>) -> String {
    let title = clean(&b.title);
    if !title.is_empty() {
        return title;
    }
    if !b.label.is_empty() && b.label != "shell" {
        return b.label.clone();
    }
    if let Some(a) = app {
        return a.to_string();
    }
    b.process
        .as_ref()
        .and_then(|p| p.cwd.as_deref())
        .and_then(|c| c.rsplit('/').find(|x| !x.is_empty()))
        .map(String::from)
        .unwrap_or_else(|| b.id.clone())
}

/// One terminal, as the board sees it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub block: String,
    pub session: String,
    pub window: Option<String>,
    /// The agent's state (working, blocked, done, idle, error); None for a plain shell.
    pub status: Option<String>,
    pub app: Option<String>,
    pub msg: Option<String>,
    pub name: String,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    /// When the agent's state last changed (epoch ms).
    pub since: Option<i64>,
    pub local: bool,
}

/// What the engine remembers of a PR a session's terminals produced.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub at: i64,
    /// The terminals that named it, and when.
    #[serde(default)]
    pub seen: BTreeMap<String, i64>,
    /// The terminal that ran `gh pr create` for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<String>,
    /// The terminal on whose branch it was found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Column {
    Needs,
    Review,
    Ready,
    Done,
}

/// Where a PR stands. `fixer_working`: an agent works on its branch.
///   needs:  CI failed on a PR that isn't a draft, and no agent is working on it
///   review: a draft, CI running, open threads, changes requested, an approval the repo requires,
///           or an agent working on its branch
///   ready:  CI green (or none), nothing unresolved, approved or no approval required
///   done:   merged or closed
pub fn column_of(pr: &Pr, fixer_working: bool) -> (Column, Option<&'static str>) {
    if !pr.open() {
        return (Column::Done, None);
    }
    if fixer_working || pr.draft {
        return (Column::Review, None);
    }
    if pr.failing() {
        return (Column::Needs, Some("CI failed"));
    }
    if pr.pending() || pr.open_threads > 0 || matches!(pr.review.as_deref(), Some("CHANGES_REQUESTED" | "REVIEW_REQUIRED")) {
        return (Column::Review, None);
    }
    (Column::Ready, None)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub pr: Pr,
    pub column: Column,
    pub reason: Option<&'static str>,
    pub fixer: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// The agent's block, or "other".
    pub id: String,
    pub agent: Option<Pane>,
    pub name: String,
    pub app: Option<String>,
    pub ended: bool,
    pub cards: Vec<Card>,
}

pub struct Input<'a> {
    pub panes: &'a [Pane],
    /// (pr, entry) for each visible PR.
    pub prs: Vec<(&'a Pr, &'a Entry)>,
    /// "cwd\nbranch" -> the PR on that branch.
    pub branch_pr: &'a HashMap<String, Option<String>>,
    /// Ended agents' last names: block -> (name, app).
    pub names: &'a BTreeMap<String, (String, Option<String>)>,
    pub now: i64,
}

pub fn branch_key(cwd: &str, branch: &str) -> String {
    format!("{cwd}\n{branch}")
}

/// One session's groups, and how many merged or closed PRs are older than a day.
pub fn groups_of(i: Input) -> (Vec<Group>, usize) {
    let live: HashMap<&str, &Pane> = i.panes.iter().map(|p| (p.block.as_str(), p)).collect();
    // A checkout several agents share says nothing about who made a PR on its branch.
    let mut in_folder: HashMap<&str, usize> = HashMap::new();
    for p in i.panes.iter().filter(|p| p.status.is_some()) {
        if let Some(c) = &p.cwd {
            *in_folder.entry(c).or_default() += 1;
        }
    }
    let mut owned: Vec<(String, Vec<Card>)> = Vec::new();
    let mut older = 0;
    for (pr, entry) in i.prs {
        let on_branch: Vec<&Pane> = i
            .panes
            .iter()
            .filter(|p| {
                p.status.is_some()
                    && work_branch(p.branch.as_deref())
                    && i.branch_pr.get(&branch_key(p.cwd.as_deref().unwrap_or(""), p.branch.as_deref().unwrap_or("")))
                        == Some(&Some(pr.url.clone()))
            })
            .collect();
        let fixer = on_branch.iter().find(|p| p.status.as_deref() == Some("working"));
        let (column, reason) = column_of(pr, fixer.is_some());
        if column == Column::Done {
            let at = pr.merged_at.as_deref().or(pr.closed_at.as_deref()).and_then(parse_ms).unwrap_or(0);
            if i.now - at > DAY_MS {
                older += 1;
                continue;
            }
        }
        let builders: Vec<&&Pane> =
            on_branch.iter().filter(|p| p.cwd.as_deref().and_then(|c| in_folder.get(c)) == Some(&1)).collect();
        let first = entry.seen.iter().min_by_key(|(_, at)| **at).map(|(t, _)| t.clone());
        let owner = entry
            .creator
            .clone()
            .or_else(|| (builders.len() == 1).then(|| builders[0].block.clone()))
            .or(first)
            .unwrap_or_else(|| "other".into());
        let card = Card { pr: pr.clone(), column, reason, fixer: fixer.map(|f| f.block.clone()) };
        match owned.iter_mut().find(|(o, _)| *o == owner) {
            Some((_, list)) => list.push(card),
            None => owned.push((owner, vec![card])),
        }
    }
    fn take(owned: &mut [(String, Vec<Card>)], id: &str) -> Vec<Card> {
        let mut list = owned.iter_mut().find(|(o, _)| o == id).map(|(_, l)| std::mem::take(l)).unwrap_or_default();
        list.sort_by(|a, b| b.pr.created_at.cmp(&a.pr.created_at));
        list
    }
    let mut groups = Vec::new();
    for p in i.panes {
        let cards = take(&mut owned, &p.block);
        // A plain shell is a group only if it owns a PR.
        if p.status.is_none() && cards.is_empty() {
            continue;
        }
        groups.push(Group { id: p.block.clone(), agent: Some(p.clone()), name: p.name.clone(), app: p.app.clone(), ended: false, cards });
    }
    let rest: Vec<String> = owned.iter().filter(|(o, l)| o != "other" && !l.is_empty() && !live.contains_key(o.as_str())).map(|(o, _)| o.clone()).collect();
    for t in rest {
        let (name, app) = i.names.get(&t).cloned().unwrap_or_else(|| (t.clone(), None));
        groups.push(Group { id: t.clone(), agent: None, name, app, ended: true, cards: take(&mut owned, &t) });
    }
    let other = take(&mut owned, "other");
    if !other.is_empty() {
        groups.push(Group { id: "other".into(), agent: None, name: "Other PRs".into(), app: None, ended: false, cards: other });
    }
    (by_waiting(groups), older)
}

/// Agents that ask you something first, the one that has waited longest first; the rest keep their order.
pub fn by_waiting(groups: Vec<Group>) -> Vec<Group> {
    let asks = |g: &Group| g.agent.as_ref().and_then(|a| a.status.as_deref()) == Some("blocked");
    let (mut a, b): (Vec<Group>, Vec<Group>) = groups.into_iter().partition(asks);
    a.sort_by_key(|g| g.agent.as_ref().and_then(|p| p.since).unwrap_or(i64::MAX));
    a.extend(b);
    a
}

pub fn parse_ms(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp_millis())
}

/// "4m", "2h", "3d": how long ago `since` (epoch ms) was, short.
pub fn waited(since: Option<i64>, now: i64) -> String {
    let Some(since) = since else { return String::new() };
    let m = ((now - since).max(0)) / 60_000;
    match m {
        0 => "now".into(),
        1..=59 => format!("{m}m"),
        60..=1439 => format!("{}h", m / 60),
        _ => format!("{}d", m / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rex::Process;

    fn pr(n: u64) -> Pr {
        Pr { url: format!("https://github.com/o/r/pull/{n}"), number: n, repo: "o/r".into(), state: "OPEN".into(), ..Default::default() }
    }
    fn pane(t: &str, branch: &str, cwd: &str) -> Pane {
        Pane { block: t.into(), status: Some("idle".into()), branch: Some(branch.into()), cwd: Some(cwd.into()), name: t.into(), ..Default::default() }
    }
    fn seen(list: &[(&str, i64)]) -> Entry {
        Entry { seen: list.iter().map(|(t, a)| (t.to_string(), *a)).collect(), ..Default::default() }
    }
    fn ids(g: &Group) -> Vec<u64> {
        g.cards.iter().map(|c| c.pr.number).collect()
    }
    fn none() -> BTreeMap<String, (String, Option<String>)> {
        BTreeMap::new()
    }

    #[test]
    fn columns_follow_the_flow() {
        let with = |f: &dyn Fn(&mut Pr)| {
            let mut p = pr(1);
            f(&mut p);
            p
        };
        assert_eq!(column_of(&with(&|p| p.checks = Some("FAILURE".into())), false), (Column::Needs, Some("CI failed")));
        assert_eq!(column_of(&with(&|p| p.checks = Some("FAILURE".into())), true).0, Column::Review);
        assert_eq!(column_of(&with(&|p| { p.draft = true; p.checks = Some("FAILURE".into()) }), false).0, Column::Review);
        assert_eq!(column_of(&with(&|p| p.checks = Some("PENDING".into())), false).0, Column::Review);
        assert_eq!(column_of(&with(&|p| p.open_threads = 1), false).0, Column::Review);
        assert_eq!(column_of(&with(&|p| p.review = Some("REVIEW_REQUIRED".into())), false).0, Column::Review);
        assert_eq!(column_of(&with(&|p| p.review = Some("APPROVED".into())), false).0, Column::Ready);
        assert_eq!(column_of(&pr(1), false).0, Column::Ready);
        assert_eq!(column_of(&with(&|p| p.state = "MERGED".into()), true).0, Column::Done);
    }

    #[test]
    fn a_pr_goes_under_the_implementer_not_the_relaying_orchestrator() {
        let (p1, mut p2) = (pr(1), pr(2));
        p2.created_at = Some("2026-12-01T11:00:00Z".into());
        let panes = vec![pane("t1", "main", "/repo"), pane("t2", "feat/a", "/wt/a")];
        let (e1, e2) = (seen(&[("t2", 100), ("t1", 200)]), seen(&[("t1", 300)]));
        let bp = HashMap::from([(branch_key("/wt/a", "feat/a"), Some(p1.url.clone()))]);
        let names = none();
        let (g, _) = groups_of(Input { panes: &panes, prs: vec![(&p1, &e1), (&p2, &e2)], branch_pr: &bp, names: &names, now: 0 });
        assert_eq!(g.iter().map(|g| (g.id.as_str(), ids(g))).collect::<Vec<_>>(), vec![("t1", vec![2]), ("t2", vec![1])]);
    }

    #[test]
    fn in_a_shared_checkout_the_first_to_print_made_it() {
        let (a, b) = (pr(466), pr(467));
        let panes = vec![pane("t1", "perf/x", "/repo"), pane("t2", "perf/x", "/repo"), pane("t19", "perf/x", "/repo")];
        let (ea, eb) = (seen(&[("t19", 10), ("t1", 50)]), seen(&[("t1", 60)]));
        let bp = HashMap::from([(branch_key("/repo", "perf/x"), Some(a.url.clone()))]);
        let names = none();
        let (g, _) = groups_of(Input { panes: &panes, prs: vec![(&a, &ea), (&b, &eb)], branch_pr: &bp, names: &names, now: 0 });
        assert_eq!(g.iter().map(|g| (g.id.as_str(), g.cards.len())).collect::<Vec<_>>(), vec![("t1", 1), ("t2", 0), ("t19", 1)]);
    }

    #[test]
    fn a_pr_found_only_by_branch_goes_to_its_worktree_agent_else_other() {
        let a = pr(5);
        let e = Entry { branch: Some("t2".into()), ..Default::default() };
        let names = none();
        let panes = vec![pane("t1", "main", "/repo"), pane("t2", "feat/a", "/wt/a")];
        let bp = HashMap::from([(branch_key("/wt/a", "feat/a"), Some(a.url.clone()))]);
        let (g, _) = groups_of(Input { panes: &panes, prs: vec![(&a, &e)], branch_pr: &bp, names: &names, now: 0 });
        assert_eq!(ids(g.iter().find(|g| g.id == "t2").unwrap()), vec![5]);
        let panes = vec![pane("t1", "feat/a", "/repo"), pane("t2", "feat/a", "/repo")];
        let bp = HashMap::from([(branch_key("/repo", "feat/a"), Some(a.url.clone()))]);
        let (g, _) = groups_of(Input { panes: &panes, prs: vec![(&a, &e)], branch_pr: &bp, names: &names, now: 0 });
        assert_eq!(g.last().unwrap().id, "other");
    }

    #[test]
    fn an_ended_agent_keeps_its_prs_and_old_merged_ones_fold_away() {
        let now = parse_ms("2026-12-01T12:00:00Z").unwrap();
        let a = pr(8);
        let mut old = pr(2);
        old.state = "MERGED".into();
        old.merged_at = Some("2026-11-20T00:00:00Z".into());
        let (ea, eo) = (seen(&[("t5", 1)]), seen(&[("t1", 1)]));
        let names = BTreeMap::from([("t5".to_string(), ("fix login".to_string(), Some("copilot".to_string())))]);
        let panes = vec![pane("t1", "main", "/repo")];
        let bp = HashMap::new();
        let (g, older) = groups_of(Input { panes: &panes, prs: vec![(&a, &ea), (&old, &eo)], branch_pr: &bp, names: &names, now });
        assert_eq!(older, 1);
        assert_eq!(g.iter().map(|g| (g.id.as_str(), g.ended, g.name.as_str())).collect::<Vec<_>>(), vec![("t1", false, "t1"), ("t5", true, "fix login")]);
    }

    #[test]
    fn the_creator_wins_and_shells_only_show_with_prs() {
        let a = pr(466);
        let mut e = seen(&[("t1", 10), ("t19", 50)]);
        e.creator = Some("t19".into());
        let panes = vec![pane("t1", "perf/x", "/repo"), pane("t19", "perf/x", "/repo")];
        let (bp, names) = (HashMap::new(), none());
        let (g, _) = groups_of(Input { panes: &panes, prs: vec![(&a, &e)], branch_pr: &bp, names: &names, now: 0 });
        assert_eq!(g.iter().map(|g| (g.id.as_str(), g.cards.len())).collect::<Vec<_>>(), vec![("t1", 0), ("t19", 1)]);
        let mut shell = pane("t3", "main", "/repo");
        shell.status = None;
        let panes = vec![shell];
        assert!(groups_of(Input { panes: &panes, prs: vec![], branch_pr: &bp, names: &names, now: 0 }).0.is_empty());
    }

    #[test]
    fn askers_first_and_short_waits() {
        let mut panes = vec![pane("t1", "main", "/r"), pane("t2", "main", "/r"), pane("t3", "main", "/r")];
        panes[1].status = Some("blocked".into());
        panes[1].since = Some(2000);
        panes[2].status = Some("blocked".into());
        panes[2].since = Some(1000);
        let (bp, names) = (HashMap::new(), none());
        let (g, _) = groups_of(Input { panes: &panes, prs: vec![], branch_pr: &bp, names: &names, now: 0 });
        assert_eq!(g.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(), vec!["t3", "t2", "t1"]);
        let now = 10 * DAY_MS;
        assert_eq!(waited(Some(now - 30_000), now), "now");
        assert_eq!(waited(Some(now - 6 * 60_000), now), "6m");
        assert_eq!(waited(Some(now - 3 * 3_600_000), now), "3h");
        assert_eq!(waited(Some(now - 2 * DAY_MS), now), "2d");
        assert_eq!(waited(None, now), "");
    }

    #[test]
    fn agents_and_names() {
        let mut b = Block { id: "block:1".into(), title: "⠋ Fixing login".into(), ..Default::default() };
        b.process = Some(Process { name: "node".into(), script: "/x/codex.js".into(), ..Default::default() });
        assert_eq!(agent_of(&b).unwrap().app, "codex");
        assert_eq!(name_of(&b, Some("codex")), "Fixing login");
        b.process = Some(Process { name: "zsh".into(), ..Default::default() });
        b.records = vec![Record { id: String::new(), app: "claude-code".into(), state: "done".into(), msg: None, updated_at: "t".into() }];
        assert_eq!(agent_of(&b), None);
        b.process = Some(Process { name: "2.1.346".into(), ..Default::default() });
        b.records.push(Record { id: "a".into(), app: "claude-code".into(), state: "blocked".into(), msg: Some("Allow?".into()), updated_at: "s".into() });
        b.records.push(Record { id: "b".into(), app: SELF_APP.into(), state: "blocked".into(), msg: None, updated_at: "z".into() });
        let a = agent_of(&b).unwrap();
        assert_eq!((a.app.as_str(), a.state.as_str()), ("claude-code", "blocked"));
        assert_eq!(clean("[ ! ] Codex"), "Codex");
    }
}
