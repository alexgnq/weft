//! A mission: one change carried from a ticket to a merged PR. An implementer agent builds it in its
//! own worktree; a reviewer from another model family reviews the PR; you give each finding a
//! verdict; rounds repeat until the ready gate holds. Pure, so it is tested without Rex or GitHub.

use crate::github::Pr;
use crate::rounds::{Thread, Verdict};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// An agent a mission started: which one, and where it runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Role {
    /// "profile:model", e.g. "claude:opus".
    pub agent: String,
    pub block: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Judged {
    pub verdict: Verdict,
    #[serde(default)]
    pub note: String,
    /// The round it was sent in, once sent.
    #[serde(default)]
    pub sent: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub at: i64,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Mission {
    pub id: String,
    pub title: String,
    /// An issue link or a ticket key.
    #[serde(default)]
    pub source: Option<String>,
    pub repo: String,
    pub clone: String,
    pub worktree: String,
    pub branch: String,
    pub base: String,
    pub brief: String,
    pub session: String,
    #[serde(default)]
    pub window: Option<String>,
    pub implementer: Role,
    pub reviewer: Role,
    #[serde(default)]
    pub pr: Option<String>,
    /// Review rounds started.
    #[serde(default)]
    pub round: u32,
    /// The PR head the reviewer last reviewed.
    #[serde(default)]
    pub reviewed_head: Option<String>,
    /// Verdicts by review thread id.
    #[serde(default)]
    pub verdicts: BTreeMap<String, Judged>,
    /// Who mission control prompted last and hasn't heard back from: set when a prompt goes out,
    /// cleared once that agent has worked and stopped (agents can sit idle a while before starting).
    #[serde(default)]
    pub waiting_on: Option<Waiting>,
    #[serde(default)]
    pub dispatched: bool,
    #[serde(default)]
    pub closed_out: bool,
    pub created_at: i64,
    #[serde(default)]
    pub log: Vec<Note>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Waiting {
    Implementer,
    Reviewer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Draft,
    Building,
    Review,
    Verdicts,
    Fixing,
    Ready,
    Merged,
    Closed,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Draft => "Draft",
            Stage::Building => "Building",
            Stage::Review => "Review",
            Stage::Verdicts => "Verdicts",
            Stage::Fixing => "Fixing",
            Stage::Ready => "Ready",
            Stage::Merged => "Merged",
            Stage::Closed => "Closed",
        }
    }
}

/// Where a mission stands, what it waits for, and what mission control may do next by itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub stage: Stage,
    /// Why it needs you, when it does.
    pub needs: Option<String>,
    pub next: Next,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Nothing,
    /// Start the reviewer, or prompt it for the next round.
    Review,
}

/// The facts a mission's status comes from.
pub struct Facts<'a> {
    pub pr: Option<&'a Pr>,
    /// The PR's review threads (resolved ones too).
    pub threads: &'a [Thread],
    /// The agents' states: working, blocked, done, idle, error; None when its block is gone.
    pub implementer: Option<&'a str>,
    pub reviewer: Option<&'a str>,
    pub auto_review: bool,
    pub max_rounds: u32,
}

pub fn status(m: &Mission, f: &Facts) -> Status {
    let st = |stage, needs: Option<&str>| Status { stage, needs: needs.map(String::from), next: Next::Nothing };
    if m.closed_out {
        return st(Stage::Closed, None);
    }
    if !m.dispatched {
        return st(Stage::Draft, Some("Dispatch it"));
    }
    let asks = |who: Option<&str>| who == Some("blocked");
    let busy = |who: Option<&str>| matches!(who, Some("working" | "blocked"));
    let Some(pr) = f.pr else {
        if asks(f.implementer) {
            return st(Stage::Building, Some("The implementer asks something"));
        }
        if f.implementer.is_none() {
            return st(Stage::Building, Some("The implementer's pane is gone, and there's no PR"));
        }
        return st(Stage::Building, None);
    };
    match pr.state.as_str() {
        "MERGED" => return st(Stage::Merged, Some("Close it out")),
        "CLOSED" => return st(Stage::Closed, Some("The PR was closed: close it out")),
        _ => {}
    }
    if asks(f.implementer) {
        return st(Stage::Fixing, Some("The implementer asks something"));
    }
    if asks(f.reviewer) {
        return st(Stage::Review, Some("The reviewer asks something"));
    }
    if busy(f.reviewer) || (m.waiting_on == Some(Waiting::Reviewer) && f.reviewer.is_some()) {
        return st(Stage::Review, None);
    }
    let open: Vec<&Thread> = f.threads.iter().filter(|t| !t.resolved).collect();
    let unjudged = open.iter().filter(|t| !m.verdicts.contains_key(&t.id)).count();
    let unsent = open.iter().filter(|t| m.verdicts.get(&t.id).is_some_and(|j| j.sent.is_none())).count();
    if busy(f.implementer) || (m.waiting_on == Some(Waiting::Implementer) && f.implementer.is_some()) {
        return st(if m.round == 0 { Stage::Building } else { Stage::Fixing }, None);
    }
    if unjudged > 0 {
        return st(Stage::Verdicts, Some(&format!("{} need{} a verdict", plural(unjudged, "finding"), if unjudged == 1 { "s" } else { "" })));
    }
    if unsent > 0 {
        return st(Stage::Verdicts, Some("Send the round"));
    }
    if !open.is_empty() {
        // Verdicts sent, threads still open: the implementer has more to do, or forgot to resolve.
        return st(Stage::Fixing, Some(&format!("{} still open after the round", plural(open.len(), "thread"))));
    }
    if pr.failing() {
        return st(Stage::Fixing, Some("CI failed"));
    }
    let reviewed = m.reviewed_head.is_some() && m.reviewed_head == pr.head;
    if !reviewed {
        if m.round >= f.max_rounds {
            return st(Stage::Review, Some(&format!("{} rounds done: review again?", m.round)));
        }
        if f.auto_review {
            return Status { stage: Stage::Review, needs: None, next: Next::Review };
        }
        return st(Stage::Review, Some("Start the review"));
    }
    if pr.pending() {
        return st(Stage::Review, None);
    }
    st(Stage::Ready, Some("Ready to merge"))
}

fn plural(n: usize, w: &str) -> String {
    format!("{n} {w}{}", if n == 1 { "" } else { "s" })
}

/// "Fix the login timeout!" -> "fix-the-login-timeout", at most 40 characters.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let mut out: String = out.trim_end_matches('-').chars().take(40).collect();
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { "mission".into() } else { out }
}

/// A branch name for a mission: "<issue number>-<slug>" when it comes from an issue.
pub fn branch_for(title: &str, source: Option<&str>) -> String {
    let n = source.and_then(|s| s.rsplit_once('/')).and_then(|(_, n)| n.parse::<u64>().ok());
    let key = source.filter(|s| !s.contains('/') && s.contains('-')).map(|k| k.to_lowercase());
    match (n, key) {
        (Some(n), _) => format!("{n}-{}", slug(title)),
        (_, Some(k)) => format!("{k}-{}", slug(title)),
        _ => slug(title),
    }
}

pub const DEFAULT_RULES: &str = "## Rules

- Work only in this worktree, on this branch. Don't touch other checkouts.
- Follow the repo's AGENTS.md and CONTRIBUTING.md when it has them.
- Test first where you can; run the repo's own checks before you push, and report only checks you actually ran.
- Commits and the PR carry no AI or tool attribution: no co-author trailers, no \"generated with\" lines.
- Never print credentials or tokens, in output, arguments, logs or errors.
- Tests never touch the real home folder.
- Production, live clusters and other repos are read-only unless the brief says otherwise.
- Open a draft PR that says what changed and which checks ran.
- End with `READY <pr url>` as your last line, and again after every round.
";

/// The implementer's brief, for you to edit before it is sent.
pub fn brief(m: &Mission, body: &str, rules: &str) -> String {
    let source = m.source.as_deref().map(|s| format!("Source: {s}\n")).unwrap_or_default();
    let why = if body.trim().is_empty() { "<Two or three sentences: what's wrong or missing, and the facts you already know.>".to_string() } else { body.trim().to_string() };
    format!(
        "# {title}

Repo {repo} · branch `{branch}` from `{base}` · worktree `{wt}`
{source}
## Why

{why}

## Work

1. <What to change, item by item.>

## Done when

- The repo's own checks pass locally.
- A draft PR is open, titled `<type>: <summary>`.

{rules}",
        title = m.title,
        repo = m.repo,
        branch = m.branch,
        base = m.base,
        wt = m.worktree,
        rules = rules.trim_end(),
    )
}

/// The reviewer's standing instructions for a mission.
pub fn review_brief(m: &Mission, url: &str) -> String {
    format!(
        "# Review: {title}

Review {url} (repo {repo}, branch `{branch}`, checked out in `{wt}`). The brief it was built from is `{brief}`.

- Leave the code untouched: you only review.
- Report only concrete, verified problems: bugs, security flaws, broken invariants, missing tests for changed behaviour, and anything that breaks the brief.
- Post exactly one review with `gh pr review {url} --comment`, plus one inline comment per actionable finding (`gh api` on the PR's review comments). Start each finding with its severity: blocker, major or minor.
- No signature, no summary of what's fine.
- When the review is posted, end with `REVIEWED {url}` as your last line.
",
        title = m.title,
        repo = m.repo,
        branch = m.branch,
        wt = m.worktree,
        brief = m.brief,
    )
}

/// What the reviewer is told for a round after the first.
pub fn rereview_prompt(m: &Mission, url: &str, since: Option<&str>) -> String {
    let since = since.map(|s| format!(" since commit {}", &s[..s.len().min(12)])).unwrap_or_default();
    format!(
        "Review round {}: review only the changes on {url}{since}, with the same rules as before ({}-review.md). End with REVIEWED {url}.",
        m.round + 1,
        m.brief.trim_end_matches(".md")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rounds::Comment;

    fn m() -> Mission {
        Mission { id: "fix-login".into(), title: "Fix login".into(), repo: "acme/web".into(), branch: "fix-login".into(), base: "main".into(), dispatched: true, ..Default::default() }
    }
    fn pr(state: &str, checks: Option<&str>, head: &str) -> Pr {
        Pr { url: "https://github.com/acme/web/pull/7".into(), number: 7, state: state.into(), checks: checks.map(String::from), head: Some(head.into()), ..Default::default() }
    }
    fn t(id: &str, resolved: bool) -> Thread {
        Thread { id: id.into(), resolved, comments: vec![Comment { author: "octo".into(), body: "x".into(), url: None }], ..Default::default() }
    }
    fn facts<'a>(pr: Option<&'a Pr>, threads: &'a [Thread], i: Option<&'a str>, r: Option<&'a str>) -> Facts<'a> {
        Facts { pr, threads, implementer: i, reviewer: r, auto_review: true, max_rounds: 4 }
    }

    #[test]
    fn walks_the_stages() {
        let mut mission = m();
        mission.dispatched = false;
        assert_eq!(status(&mission, &facts(None, &[], None, None)).stage, Stage::Draft);
        let mut mission = m();
        assert_eq!(status(&mission, &facts(None, &[], Some("working"), None)).stage, Stage::Building);
        assert_eq!(status(&mission, &facts(None, &[], Some("blocked"), None)).needs.as_deref(), Some("The implementer asks something"));

        // A PR, the implementer done, nothing reviewed: the reviewer starts.
        let p = pr("OPEN", Some("SUCCESS"), "abc");
        let s = status(&mission, &facts(Some(&p), &[], Some("idle"), None));
        assert_eq!((s.stage, s.next), (Stage::Review, Next::Review));
        assert_eq!(status(&mission, &facts(Some(&p), &[], Some("idle"), Some("working"))).stage, Stage::Review);
        // Prompted, still idle while it loads: not ready yet.
        mission.waiting_on = Some(Waiting::Reviewer);
        mission.reviewed_head = Some("abc".into());
        assert_eq!(status(&mission, &facts(Some(&p), &[], Some("idle"), Some("idle"))).stage, Stage::Review);
        mission.waiting_on = None;

        // The reviewer posted two findings.
        mission.round = 1;
        mission.reviewed_head = Some("abc".into());
        let threads = [t("a", false), t("b", false)];
        let s = status(&mission, &facts(Some(&p), &threads, Some("idle"), Some("idle")));
        assert_eq!((s.stage, s.needs.as_deref()), (Stage::Verdicts, Some("2 findings need a verdict")));
        mission.verdicts.insert("a".into(), Judged { verdict: Verdict::Keep, note: String::new(), sent: None });
        mission.verdicts.insert("b".into(), Judged { verdict: Verdict::Drop, note: "fine".into(), sent: None });
        assert_eq!(status(&mission, &facts(Some(&p), &threads, Some("idle"), Some("idle"))).needs.as_deref(), Some("Send the round"));

        // Sent: the implementer fixes, resolves, pushes a new head; the reviewer goes again.
        for j in mission.verdicts.values_mut() {
            j.sent = Some(1);
        }
        assert_eq!(status(&mission, &facts(Some(&p), &threads, Some("working"), Some("idle"))).stage, Stage::Fixing);
        let p2 = pr("OPEN", Some("SUCCESS"), "def");
        let resolved = [t("a", true), t("b", true)];
        assert_eq!(status(&mission, &facts(Some(&p2), &resolved, Some("idle"), Some("idle"))).next, Next::Review);

        // Reviewed at the new head with nothing new: ready.
        mission.round = 2;
        mission.reviewed_head = Some("def".into());
        assert_eq!(status(&mission, &facts(Some(&p2), &resolved, Some("idle"), Some("idle"))).stage, Stage::Ready);
        let red = pr("OPEN", Some("FAILURE"), "def");
        assert_eq!(status(&mission, &facts(Some(&red), &resolved, Some("idle"), Some("idle"))).needs.as_deref(), Some("CI failed"));
        let merged = pr("MERGED", Some("SUCCESS"), "def");
        assert_eq!(status(&mission, &facts(Some(&merged), &resolved, None, None)).stage, Stage::Merged);
    }

    #[test]
    fn asks_before_a_round_past_the_limit() {
        let mut mission = m();
        mission.round = 4;
        mission.reviewed_head = Some("old".into());
        let p = pr("OPEN", Some("SUCCESS"), "new");
        let s = status(&mission, &facts(Some(&p), &[], Some("idle"), Some("idle")));
        assert_eq!((s.next, s.needs.as_deref()), (Next::Nothing, Some("4 rounds done: review again?")));
    }

    #[test]
    fn slugs_and_branches() {
        assert_eq!(slug("Fix the login timeout!"), "fix-the-login-timeout");
        assert_eq!(slug("  ##  "), "mission");
        assert_eq!(branch_for("Fix login", Some("https://github.com/acme/web/issues/12")), "12-fix-login");
        assert_eq!(branch_for("Fix login", Some("OCTO-7")), "octo-7-fix-login");
        assert_eq!(branch_for("Fix login", None), "fix-login");
    }

    #[test]
    fn the_brief_has_every_section() {
        let b = brief(&m(), "", DEFAULT_RULES);
        for part in ["# Fix login", "## Why", "## Work", "## Done when", "## Rules", "READY <pr url>"] {
            assert!(b.contains(part), "{part}");
        }
    }
}
