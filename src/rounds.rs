//! What Weft sends an agent: a CI failure, a PR's unresolved review threads, a review
//! round with verdicts, or an answer to a question on its screen. Pure, so it is tested without Rex.

use regex::Regex;
use std::sync::LazyLock;

const MAX_LOG_LINES: usize = 120;
const MAX_JOB_CHARS: usize = 8000;
const MAX_BODY: usize = 700;
pub const MAX_MESSAGE: usize = 16000;

static STAMP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-\d\d-\d\dT[\d:.]+Z ?").unwrap());
/// Terminal escape sequences (colours, cursor moves, titles): none of them may reach an agent.
static COLOUR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)?|\x1b.?").unwrap());
static FAILURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(FAIL|FAILED|ERROR|Error|error|panic|Traceback|AssertionError|failed)\b|✗|^##\[error\]").unwrap()
});
static OPTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*([❯›>▶→])?\s*(\d{1,2})\.\s+(\S.*?)\s*$").unwrap());
/// The selected line of a picker without numbers ("❯ Yes, I trust this folder").
static MARKED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\s*[❯›▶→]\s+)(\S.*?)\s*$").unwrap());

/// Cuts `s` to `n` characters, ending in an ellipsis when it was longer.
pub fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let head: String = s.chars().take(n.saturating_sub(1)).collect();
    format!("{}…", head.trim_end())
}

/// The part of a GitHub Actions job log that explains the failure: the step that ended in the last
/// ##[error], without timestamps or colour codes, cut to its last lines (keeping earlier failure
/// lines too).
pub fn failure_excerpt(log: &str) -> String {
    let lines: Vec<String> = log
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .map(|l| COLOUR.replace_all(&STAMP.replace(l, ""), "").to_string())
        .collect();
    let end = lines.iter().rposition(|l| l.starts_with("##[error]")).unwrap_or(lines.len().saturating_sub(1));
    let start = lines[..=end.min(lines.len().saturating_sub(1))]
        .iter()
        .rposition(|l| l.starts_with("##[group]Run "))
        .unwrap_or(0);
    let step: Vec<&String> = lines[start..=end]
        .iter()
        .filter(|l| !l.trim().is_empty() && !matches!(l.trim(), "##[group]" | "##[endgroup]"))
        .collect();
    let mut keep: Vec<String> = step.iter().map(|s| s.to_string()).collect();
    if step.len() > 60 {
        // A long step: its first line, every failure line with a little context, and its last lines.
        let mut wanted = std::collections::BTreeSet::from([0usize]);
        for (i, l) in step.iter().enumerate() {
            if FAILURE.is_match(l) {
                for j in i.saturating_sub(3)..=(i + 8).min(step.len() - 1) {
                    wanted.insert(j);
                }
            }
        }
        for j in step.len().saturating_sub(25)..step.len() {
            wanted.insert(j);
        }
        let idx: Vec<usize> = wanted.into_iter().collect();
        keep = Vec::new();
        for (k, &j) in idx.iter().enumerate() {
            if k > 0 && j > idx[k - 1] + 1 {
                keep.push("…".into());
            }
            keep.push(step[j].to_string());
        }
        if keep.len() > MAX_LOG_LINES {
            let tail = keep.split_off(keep.len() - MAX_LOG_LINES);
            keep = vec![step[0].to_string(), "…".into()];
            keep.extend(tail);
        }
    }
    let text = keep.join("\n");
    let n = text.chars().count();
    if n > MAX_JOB_CHARS {
        format!("…{}", text.chars().skip(n - MAX_JOB_CHARS).collect::<String>())
    } else {
        text
    }
}

/// A check that failed on a commit, with the failing part of its log when there is one.
#[derive(Debug, Clone, PartialEq)]
pub struct FailedCheck {
    pub name: String,
    pub url: Option<String>,
    pub job: Option<u64>,
    pub description: Option<String>,
    pub excerpt: Option<String>,
    pub missing: Option<String>,
}

/// The failing checks of a commit's statusCheckRollup.contexts nodes (GraphQL JSON).
pub fn failed_checks(nodes: &[serde_json::Value]) -> Vec<FailedCheck> {
    let s = |n: &serde_json::Value, k: &str| n.get(k).and_then(|v| v.as_str()).map(String::from);
    nodes
        .iter()
        .filter_map(|n| match n.get("__typename").and_then(|v| v.as_str()) {
            Some("CheckRun")
                if matches!(
                    n.get("conclusion").and_then(|v| v.as_str()),
                    Some("FAILURE" | "TIMED_OUT" | "STARTUP_FAILURE" | "ACTION_REQUIRED")
                ) =>
            {
                Some(FailedCheck {
                    name: s(n, "name").unwrap_or_default(),
                    url: s(n, "detailsUrl"),
                    job: n.get("databaseId").and_then(|v| v.as_u64()),
                    description: None,
                    excerpt: None,
                    missing: None,
                })
            }
            Some("StatusContext") if matches!(n.get("state").and_then(|v| v.as_str()), Some("FAILURE" | "ERROR")) => {
                Some(FailedCheck {
                    name: s(n, "context").unwrap_or_default(),
                    url: s(n, "targetUrl"),
                    job: None,
                    description: s(n, "description"),
                    excerpt: None,
                    missing: None,
                })
            }
            _ => None,
        })
        .collect()
}

/// The message for a CI failure.
pub fn ci_message(url: &str, number: u64, repo: &str, sha: &str, checks: &[FailedCheck]) -> String {
    let short: String = sha.chars().take(7).collect();
    let mut parts = vec![format!("CI failed on {repo} #{number} ({url}), commit {short}.")];
    for c in checks {
        parts.push(format!("{}: {}", c.name, c.url.as_deref().unwrap_or("(no link)")));
        if let Some(e) = &c.excerpt {
            parts.push(format!("```\n{e}\n```"));
        } else if let Some(m) = &c.missing {
            parts.push(format!("(No log: {m}. Open the link above.)"));
        }
    }
    parts.push(format!("Find the cause, fix it, and push. When CI should pass, reply READY {url}."));
    clip(&parts.join("\n\n"), MAX_MESSAGE)
}

/// One review thread on a PR, as GitHub's GraphQL API gives it.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Thread {
    pub id: String,
    pub resolved: bool,
    pub outdated: bool,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub comments: Vec<Comment>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Comment {
    pub author: String,
    pub body: String,
    pub url: Option<String>,
}

impl Thread {
    /// "src/a.rs:12 (outdated)", or "(general)".
    pub fn place(&self) -> String {
        let mut s = self.path.clone().unwrap_or_else(|| "(general)".into());
        if let Some(l) = self.line {
            s.push_str(&format!(":{l}"));
        }
        if self.outdated {
            s.push_str(" (outdated)");
        }
        s
    }
    pub fn link(&self) -> Option<&str> {
        self.comments.first().and_then(|c| c.url.as_deref())
    }
    fn lines(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .comments
            .iter()
            .map(|c| format!("   @{}: {}", c.author, clip(&one_line(&c.body), MAX_BODY)))
            .collect();
        if let Some(l) = self.link() {
            out.push(format!("   {l}"));
        }
        out
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// The message for a PR's unresolved review threads.
pub fn threads_message(url: &str, number: u64, repo: &str, threads: &[Thread]) -> String {
    let open: Vec<&Thread> = threads.iter().filter(|t| !t.resolved).collect();
    let mut parts = vec![format!("{} on {repo} #{number} ({url}):", plural(open.len(), "unresolved review thread"))];
    for (i, t) in open.iter().enumerate() {
        let mut item = vec![format!("{}. {}", i + 1, t.place())];
        item.extend(t.lines());
        parts.push(item.join("\n"));
    }
    parts.push(format!("For each one: fix it, or explain why not. Push, then reply READY {url}."));
    clip(&parts.join("\n\n"), MAX_MESSAGE)
}

/// What the person decided about one review finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Keep,
    Drop,
}

/// A review pass for the implementer: the findings to fix, and the ones dropped with the reason to
/// reply with. `findings`: (thread, verdict, reason).
pub fn round_message(url: &str, round: u32, findings: &[(&Thread, Verdict, &str)]) -> Result<String, String> {
    let keep: Vec<_> = findings.iter().filter(|f| f.1 == Verdict::Keep).collect();
    let drop: Vec<_> = findings.iter().filter(|f| f.1 == Verdict::Drop).collect();
    let mut parts = vec![format!("Review pass {round} on {url}.")];
    if !keep.is_empty() {
        let mut s = vec![format!("Fix {}:", if keep.len() == 1 { "this finding" } else { "these findings" })];
        for (i, (t, _, note)) in keep.iter().enumerate() {
            s.push(format!("{}. {}", i + 1, t.place()));
            s.extend(t.lines());
            if !note.trim().is_empty() {
                s.push(format!("   Note: {}", one_line(note)));
            }
        }
        parts.push(s.join("\n"));
    }
    if !drop.is_empty() {
        let mut s = vec!["Don't change the code for these. Reply on the thread with the reason, then resolve it:".to_string()];
        for (i, (t, _, why)) in drop.iter().enumerate() {
            s.push(format!("{}. {}", i + 1, t.place()));
            if let Some(l) = t.link() {
                s.push(format!("   {l}"));
            }
            if why.trim().is_empty() {
                return Err(format!("Give a reason for dropping {} before sending", t.place()));
            }
            s.push(format!("   Reason: {}", one_line(why)));
        }
        parts.push(s.join("\n"));
    }
    parts.push(format!(
        "Run the checks again, push, reply on each thread you fixed with the commit, and resolve it. Then end with READY {url}."
    ));
    Ok(clip(&parts.join("\n\n"), MAX_MESSAGE))
}

/// A numbered choice on an agent's screen ("❯ 1. Yes").
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub n: u32,
    pub label: String,
    pub selected: bool,
}

/// The choices on an agent's screen: numbered ("❯ 1. Yes", "  2. No (Esc)"), else a picker without
/// numbers, which gets them here. Only the last block of choices counts: older ones scrolled up are
/// answered already.
pub fn parse_options(screen: &str) -> Vec<Choice> {
    let lines: Vec<String> =
        screen.split('\n').map(|l| l.chars().map(|c| if "│┃║".contains(c) { ' ' } else { c }).collect()).collect();
    let numbered = numbered_options(&lines);
    if numbered.is_empty() { unnumbered_options(&lines) } else { numbered }
}

fn numbered_options(lines: &[String]) -> Vec<Choice> {
    let mut out: Vec<Choice> = Vec::new();
    for l in lines.iter().rev() {
        if let Some(m) = OPTION.captures(l) {
            out.insert(
                0,
                Choice { n: m[2].parse().unwrap_or(0), label: m[3].to_string(), selected: m.get(1).is_some() },
            );
            continue;
        }
        if !out.is_empty() && !l.trim().is_empty() {
            break;
        }
    }
    let ok = out.len() >= 2
        && out.iter().enumerate().all(|(i, o)| o.n == out[0].n + i as u32)
        && out.iter().filter(|o| o.selected).count() == 1;
    if ok { out } else { Vec::new() }
}

/// A picker without numbers (Claude Code's folder trust check): lines in one column, one of them
/// marked, right above a key hint such as "enter to confirm · esc to cancel". The hint keeps a typed
/// prompt ("❯ fix it") with lines under it from passing for a picker.
fn unnumbered_options(lines: &[String]) -> Vec<Choice> {
    let mut rest: Vec<&str> = lines.iter().map(|l| l.trim_end()).filter(|l| !l.trim().is_empty()).collect();
    let mut hints = 0;
    while hints < 2 && rest.last().is_some_and(|l| is_hint(l)) {
        rest.pop();
        hints += 1;
    }
    if hints == 0 {
        return Vec::new();
    }
    let mut out: Vec<Choice> = Vec::new();
    let mut col = None;
    for l in rest.iter().rev() {
        let (c, label, selected) = match MARKED.captures(l) {
            Some(m) => (m[1].chars().count(), m[2].to_string(), true),
            None => (l.chars().count() - l.trim_start().chars().count(), l.trim().to_string(), false),
        };
        if *col.get_or_insert(c) != c || out.len() == 9 {
            break;
        }
        out.insert(0, Choice { n: 0, label, selected });
    }
    for (i, o) in out.iter_mut().enumerate() {
        o.n = i as u32 + 1;
    }
    let ok = out.len() >= 2 && out.iter().filter(|o| o.selected).count() == 1;
    if ok { out } else { Vec::new() }
}

fn is_hint(line: &str) -> bool {
    let l = line.to_lowercase();
    ["enter", "esc", "navigate"].iter().any(|w| l.contains(w)) && !MARKED.is_match(line)
}

/// `screen` without the choices at its end, and what follows them: they're listed apart.
pub fn above_options(screen: &str, options: &[Choice]) -> String {
    let bare = |l: &str| {
        let l = l.trim().trim_start_matches(['❯', '›', '>', '▶', '→']).trim_start();
        let digits = l.len() - l.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let l = if digits > 0 && l[digits..].starts_with(". ") { l[digits + 2..].trim_start() } else { l };
        l.to_string()
    };
    let lines: Vec<&str> = screen.split('\n').collect();
    let Some(first) = options.first() else { return screen.to_string() };
    let starts = |i: usize| {
        bare(lines[i]) == first.label && options.get(1).is_none_or(|o| lines.get(i + 1).is_some_and(|l| bare(l) == o.label))
    };
    match (0..lines.len()).rev().find(|&i| starts(i)) {
        Some(i) => lines[..i].join("\n"),
        None => screen.to_string(),
    }
}

/// The keys that move the selection from the selected choice to `n` and confirm it.
pub fn option_keys(options: &[Choice], n: u32) -> Option<Vec<&'static str>> {
    let from = options.iter().position(|o| o.selected)?;
    let to = options.iter().position(|o| o.n == n)?;
    let dir = if to > from { "down" } else { "up" };
    let mut keys = vec![dir; from.abs_diff(to)];
    keys.push("enter");
    Some(keys)
}

/// The end of an agent's screen, as text: what it's asking. Agents draw dialogs in boxes, so frames
/// and the blank lines inside them go, and so does the indentation every line shares.
pub fn screen_tail(screen: &str, lines: usize) -> String {
    const FRAME: &str = "│┃║╭╮╰╯─━═▀▄▔▁╻╹├┤┬┴┼";
    let all: Vec<String> = screen
        .split('\n')
        .map(|l| l.chars().map(|c| if FRAME.contains(c) { ' ' } else { c }).collect::<String>().trim_end().to_string())
        .filter(|l| !l.trim().is_empty())
        .collect();
    let tail = &all[all.len().saturating_sub(lines)..];
    let indent = tail.iter().map(|l| l.len() - l.trim_start_matches(' ').len()).min().unwrap_or(0);
    tail.iter().map(|l| l[indent..].to_string()).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(s: &str) -> String {
        format!("2026-11-03T21:26:16.1737290Z {s}")
    }

    #[test]
    fn excerpt_keeps_the_failed_step_without_timestamps() {
        let log = [
            "##[group]Run actions/checkout@v4", "checking out", "##[endgroup]", "##[group]Run go test ./...",
            "ok  pkg/a 0.1s", "\x1b]0;title\x07--- FAIL: TestX (0.03s)\x1b[2K", "\x1b[31mFAIL pkg/b\x1b[0m",
            "##[error]Process completed with exit code 1.", "Post job cleanup.",
        ]
        .iter()
        .map(|s| ts(s))
        .collect::<Vec<_>>()
        .join("\n");
        let e = failure_excerpt(&log);
        assert!(e.starts_with("##[group]Run go test"));
        assert!(e.contains("--- FAIL: TestX"));
        assert!(e.contains("\nFAIL pkg/b\n"));
        assert!(!e.contains('\x1b'));
        assert!(e.ends_with("##[error]Process completed with exit code 1."));
        assert!(!e.contains("checking out") && !e.contains("2026-11-03") && !e.contains("cleanup"));
    }

    #[test]
    fn excerpt_cuts_a_long_step_keeping_earlier_failures() {
        let mut lines = vec!["##[group]Run make test".to_string()];
        lines.extend((0..400).map(|i| if i == 10 { "--- FAIL: TestEarly".into() } else { format!("line {i}") }));
        lines.push("##[error]exit 2".into());
        let e = failure_excerpt(&lines.join("\n"));
        assert!(e.split('\n').count() < 160);
        assert!(e.contains("--- FAIL: TestEarly") && e.contains("line 399"));
    }

    #[test]
    fn finds_failed_check_runs_and_statuses() {
        let nodes: Vec<serde_json::Value> = serde_json::from_str(
            r#"[{"__typename":"CheckRun","name":"build","conclusion":"FAILURE","detailsUrl":"u1","databaseId":7},
                {"__typename":"CheckRun","name":"lint","conclusion":"SUCCESS","detailsUrl":"u2","databaseId":8},
                {"__typename":"StatusContext","context":"ci/jenkins","state":"ERROR","targetUrl":"u3"}]"#,
        )
        .unwrap();
        let f = failed_checks(&nodes);
        assert_eq!(f.iter().map(|c| (c.name.as_str(), c.job)).collect::<Vec<_>>(), vec![("build", Some(7)), ("ci/jenkins", None)]);
    }

    #[test]
    fn ci_message_names_each_check_and_asks_for_ready() {
        let checks = vec![
            FailedCheck { name: "build".into(), url: Some("u1".into()), job: None, description: None, excerpt: Some("FAIL x".into()), missing: None },
            FailedCheck { name: "deploy".into(), url: Some("u2".into()), job: None, description: None, excerpt: None, missing: Some("GitHub no longer keeps it".into()) },
        ];
        let m = ci_message("https://github.com/o/r/pull/4", 4, "o/r", "abcdef1234", &checks);
        assert!(m.starts_with("CI failed on o/r #4 (https://github.com/o/r/pull/4), commit abcdef1."));
        assert!(m.contains("```\nFAIL x\n```"));
        assert!(m.contains("(No log: GitHub no longer keeps it. Open the link above.)"));
        assert!(m.ends_with("READY https://github.com/o/r/pull/4."));
    }

    fn thread(path: &str, line: Option<u64>, resolved: bool, body: &str) -> Thread {
        Thread {
            id: format!("T_{path}"),
            resolved,
            outdated: false,
            path: Some(path.into()),
            line,
            comments: vec![Comment { author: "octo-reviewer".into(), body: body.into(), url: Some(format!("L_{path}")) }],
        }
    }

    #[test]
    fn threads_message_lists_unresolved_ones() {
        let mut b = thread("b.go", Some(34), false, "The godoc\nsays more");
        b.outdated = true;
        let m = threads_message("U", 9, "o/r", &[thread("a.go", Some(1), true, "done"), b]);
        assert!(m.starts_with("1 unresolved review thread on o/r #9 (U):"));
        assert!(m.contains("1. b.go:34 (outdated)\n   @octo-reviewer: The godoc says more\n   L_b.go"));
        assert!(!m.contains("a.go"));
    }

    #[test]
    fn messages_stay_under_the_paste_limit() {
        let threads: Vec<Thread> = (0..100).map(|i| thread(&format!("f{i}"), Some(i), false, &"y".repeat(2000))).collect();
        assert!(threads_message("U", 1, "o/r", &threads).chars().count() <= MAX_MESSAGE);
    }

    #[test]
    fn round_message_splits_kept_and_dropped() {
        let a = thread("src/a.rs", Some(3), false, "Off by one");
        let b = thread("src/b.rs", None, false, "Rename this");
        let m = round_message("U", 2, &[(&a, Verdict::Keep, ""), (&b, Verdict::Drop, "the name matches the API")]).unwrap();
        assert!(m.starts_with("Review pass 2 on U."));
        assert!(m.contains("Fix this finding:\n1. src/a.rs:3\n   @octo-reviewer: Off by one"));
        assert!(m.contains("1. src/b.rs\n   L_src/b.rs\n   Reason: the name matches the API"));
        assert!(m.ends_with("READY U."));
    }

    #[test]
    fn refuses_a_saved_drop_without_a_reason() {
        let t = thread("src/a.rs", Some(3), false, "Off by one");
        assert!(round_message("U", 1, &[(&t, Verdict::Drop, " \n ")]).unwrap_err().contains("src/a.rs:3"));
    }

    #[test]
    fn parses_pickers_but_not_lists() {
        let copilot = "│ Do you trust the files in this folder? │\n│ ❯ 1. Yes │\n│   2. Yes, and remember this folder │\n│   3. No (Esc) │\n│ ↑/↓ to navigate │";
        let o = parse_options(copilot);
        assert_eq!(o.iter().map(|o| (o.n, o.selected)).collect::<Vec<_>>(), vec![(1, true), (2, false), (3, false)]);
        assert_eq!(o[1].label, "Yes, and remember this folder");
        assert_eq!(parse_options("Trust this folder?\n\n› 1. Trust and continue\n  2. Back\n\n  enter continue").len(), 2);
        assert!(parse_options("Steps:\n1. build\n2. test\nDone.").is_empty());
    }

    #[test]
    fn numbers_a_picker_without_numbers() {
        let claude = " Quick safety check: Is this a project you created or one you trust?\n\n Security guide\n\n ❯ No, exit\n   Yes, I trust this folder\n\n enter to confirm · esc to cancel";
        let o = parse_options(claude);
        assert_eq!(o.iter().map(|o| (o.n, o.label.as_str(), o.selected)).collect::<Vec<_>>(), vec![(1, "No, exit", true), (2, "Yes, I trust this folder", false)]);
        assert_eq!(option_keys(&o, 2), Some(vec!["down", "enter"]));
        assert_eq!(above_options(&screen_tail(claude, 40), &o), "Quick safety check: Is this a project you created or one you trust?\nSecurity guide");
        // A typed prompt with the status lines under it is no picker.
        assert!(parse_options("❯ fix the tests\n  Est. usage: $0.13\n  ⏵⏵ auto mode on (shift+tab to cycle)").is_empty());
        assert!(parse_options("Done.\n❯ \n  ? for shortcuts").is_empty());
    }

    #[test]
    fn cuts_numbered_choices_from_the_screen() {
        let s = "Allow edit?\n❯ 1. Yes\n  2. Yes, and don't ask again\n  3. No (esc)\nEsc to cancel";
        let o = parse_options(s);
        assert_eq!(above_options(s, &o), "Allow edit?");
    }

    #[test]
    fn option_keys_move_then_enter() {
        let o: Vec<Choice> = [false, true, false].iter().enumerate().map(|(i, &s)| Choice { n: i as u32 + 1, label: String::new(), selected: s }).collect();
        assert_eq!(option_keys(&o, 3), Some(vec!["down", "enter"]));
        assert_eq!(option_keys(&o, 1), Some(vec!["up", "enter"]));
        assert_eq!(option_keys(&o, 2), Some(vec!["enter"]));
        assert_eq!(option_keys(&o, 9), None);
    }

    #[test]
    fn screen_tail_drops_frames_and_shared_indent() {
        let s = "  ╭────╮\n  │ Allow? │\n  │ ❯ 1. Yes │\n  ╰────╯\n\n";
        assert_eq!(screen_tail(s, 10), "Allow?\n❯ 1. Yes");
    }
}
