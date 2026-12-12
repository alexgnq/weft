//! GitHub pull requests in terminal text: full links, and the short references agents write
//! ("billing-api#467", "octo/tools#12"). A short reference may be an issue or a word that only looks
//! like a repo: the engine asks GitHub about every one and keeps only real PRs.

use regex::Regex;
use std::collections::BTreeSet;
use std::sync::LazyLock;

static PR_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"https://github\.com/([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)/pull/(\d+)").unwrap());
static PR_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^https://github\.com/([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)/pull/(\d+)$").unwrap());
static OWNER_REF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[^A-Za-z0-9_./-])([A-Za-z0-9][A-Za-z0-9-]*)/([A-Za-z0-9][A-Za-z0-9_.-]*)#(\d+)\b").unwrap()
});
static REPO_REF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[^A-Za-z0-9_./#-])([A-Za-z0-9][A-Za-z0-9_.-]*[A-Za-z0-9])#(\d+)\b").unwrap()
});
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https?://\S+").unwrap());
static LINK_AT_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https?://\S*$").unwrap());
static GH_PR_CREATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bgh\s+pr\s+create\b").unwrap());

const BOX: &[char] = &['│', '┃', '║', '╎', '╏', '▏', '▕'];
/// Words that come before a number but are no repo.
const NOT_REPOS: &[&str] = &[
    "pr", "prs", "pull", "issue", "issues", "ticket", "item", "step", "round", "no", "nr", "number", "line", "page",
    "id", "run", "job", "build", "commit", "version", "v",
];

pub fn pr_url(owner: &str, name: &str, n: &str) -> String {
    format!("https://github.com/{owner}/{name}/pull/{}", n.parse::<u64>().unwrap_or(0))
}

fn unbox(l: &str) -> String {
    l.chars().map(|c| if BOX.contains(&c) { ' ' } else { c }).collect()
}

/// Agents' TUIs wrap long lines themselves: a link that runs to the end of a full-width line
/// continues at the start of the next.
pub fn unwrap(text: &str) -> String {
    let lines: Vec<String> = text.split('\n').map(|l| unbox(l).trim_end().to_string()).collect();
    let width = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let mut joined = Vec::new();
    let mut acc = String::new();
    for l in &lines {
        acc = if acc.is_empty() { l.clone() } else { acc + l.trim_start() };
        let full = l.chars().count() + 2 >= width;
        if !(full && LINK_AT_END.is_match(l)) {
            joined.push(std::mem::take(&mut acc));
        }
    }
    if !acc.is_empty() {
        joined.push(acc);
    }
    joined.join("\n")
}

/// Full PR links only.
pub fn pr_urls(text: &str) -> Vec<String> {
    let mut found = BTreeSet::new();
    let mut out = Vec::new();
    for m in PR_URL.captures_iter(&unwrap(text)) {
        let u = pr_url(&m[1], &m[2], &m[3]);
        if found.insert(u.clone()) {
            out.push(u);
        }
    }
    out
}

/// The PRs this terminal opened: `gh pr create` prints the new PR's link on a line of its own. A
/// link alone on a line, up to 250 lines after a `gh pr create`, counts; a "READY <url>" or a
/// mention in a sentence doesn't, so an orchestrator relaying links isn't taken for their creator.
pub fn created_links(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut since: Option<usize> = None;
    for (i, raw) in text.split('\n').enumerate() {
        let l = unbox(raw);
        let l = l.trim();
        if GH_PR_CREATE.is_match(l) {
            since = Some(i);
        }
        if let Some(s) = since {
            if i - s <= 250 {
                if let Some(m) = PR_LINE.captures(l) {
                    let u = pr_url(&m[1], &m[2], &m[3]);
                    if !out.contains(&u) {
                        out.push(u);
                    }
                    since = None;
                }
            }
        }
    }
    out
}

/// Full links, "owner/repo#n", and "repo#n" for each of `owners` (the owners of the repos the
/// session works in). Candidates, to check with GitHub.
pub fn pr_refs(text: &str, owners: &[String]) -> Vec<String> {
    let flat = unwrap(text);
    let mut out = pr_urls(&flat);
    let add = |u: String, out: &mut Vec<String>| {
        if !out.contains(&u) {
            out.push(u);
        }
    };
    let without_links = LINK.replace_all(&flat, " ").to_string();
    for m in OWNER_REF.captures_iter(&without_links) {
        add(pr_url(&m[1], &m[2], &m[3]), &mut out);
    }
    let without_owned = OWNER_REF.replace_all(&without_links, " ").to_string();
    for m in REPO_REF.captures_iter(&without_owned) {
        let repo = &m[1];
        if NOT_REPOS.contains(&repo.to_lowercase().as_str()) || repo.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        for owner in owners {
            add(pr_url(owner, repo, &m[2]), &mut out);
        }
    }
    out
}

/// "https://github.com/o/r/pull/12" -> (owner, name, number).
pub fn parse_pr(url: &str) -> Option<(String, String, u64)> {
    let m = PR_LINE.captures(url)?;
    Some((m[1].to_string(), m[2].to_string(), m[3].parse().ok()?))
}

pub fn repo_name(input: &str) -> Option<&str> {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9_.-]+$").unwrap());
    let repo = input.trim().trim_start_matches("https://github.com/").trim_end_matches('/');
    (RE.is_match(repo) && !repo.ends_with("/.") && !repo.ends_with("/..")).then_some(repo)
}

/// A git remote url -> "owner/name" when it is on github.com.
pub fn parse_remote(remote: &str) -> Option<String> {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"github\.com[:/]([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+?)(?:\.git)?/?$").unwrap());
    let m = RE.captures(remote.trim())?;
    Some(format!("{}/{}", &m[1], &m[2]))
}

/// The last `READY <pr url>` an agent printed, as the orchestrator skill's implementers end.
pub fn ready_link(text: &str) -> Option<String> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\bREADY\s+https://github\.com/([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)/pull/(\d+)").unwrap()
    });
    let flat = unwrap(text);
    RE.captures_iter(&flat).last().map(|m| pr_url(&m[1], &m[2], &m[3]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_repo_names_and_github_links_but_not_partial_paths() {
        assert_eq!(repo_name(" https://github.com/acme/billing-api/ "), Some("acme/billing-api"));
        assert_eq!(repo_name("octo/billing-api"), Some("octo/billing-api"));
        for invalid in ["acme/", "/billing-api", "acme/..", "acme/two words", "acme/billing-api/issues"] {
            assert!(repo_name(invalid).is_none());
        }
    }

    #[test]
    fn finds_full_links_once() {
        let t = "see https://github.com/acme/billing-api/pull/12 and https://github.com/acme/billing-api/pull/12.";
        assert_eq!(pr_urls(t), vec!["https://github.com/acme/billing-api/pull/12"]);
    }

    #[test]
    fn joins_a_link_wrapped_by_the_agent() {
        let t = "READY https://github.com/acme/billing-api/pu\nll/467\nnext line is short";
        // The first line is the widest, so it counts as full and the link continues.
        assert_eq!(pr_urls(t), vec!["https://github.com/acme/billing-api/pull/467"]);
    }

    #[test]
    fn short_references_need_an_owner() {
        let owners = vec!["acme".to_string()];
        let refs = pr_refs("fixed in billing-api#467, see octo/tools#12, step#3 and PR#4", &owners);
        assert_eq!(
            refs,
            vec!["https://github.com/octo/tools/pull/12", "https://github.com/acme/billing-api/pull/467"]
        );
        assert!(pr_refs("billing-api#467", &[]).is_empty());
    }

    #[test]
    fn a_link_alone_after_gh_pr_create_is_created() {
        let t = "$ gh pr create --fill\n\nhttps://github.com/acme/web/pull/3\nREADY https://github.com/acme/web/pull/4";
        assert_eq!(created_links(t), vec!["https://github.com/acme/web/pull/3"]);
        assert!(created_links("https://github.com/acme/web/pull/3").is_empty());
    }

    #[test]
    fn parses_prs_and_remotes() {
        assert_eq!(parse_pr("https://github.com/acme/web/pull/3"), Some(("acme".into(), "web".into(), 3)));
        assert_eq!(parse_remote("git@github.com:acme/web.git"), Some("acme/web".into()));
        assert_eq!(parse_remote("https://github.com/acme/web"), Some("acme/web".into()));
        assert_eq!(parse_remote("https://gitlab.com/acme/web"), None);
    }

    #[test]
    fn ready_link_is_the_last_one() {
        let t = "READY https://github.com/acme/web/pull/3\nmore\nREADY https://github.com/acme/web/pull/3";
        assert_eq!(ready_link(t).as_deref(), Some("https://github.com/acme/web/pull/3"));
        assert_eq!(ready_link("nothing"), None);
    }
}
