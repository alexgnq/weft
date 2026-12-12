//! GitHub through the `gh` CLI: one GraphQL query for every PR and branch mission control follows
//! (an alias each), CI failures, review threads and issues to triage. `gh` keeps the token: it never
//! passes through this program, unless settings name a `githubUser`, whose token goes to `gh` only.
//! Values travel as variables, never in the query text, so a branch name can't change a query.

use crate::rounds::{self, Comment, FailedCheck, Thread};
use crate::urls::parse_pr;
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::OnceCell;
use tokio::task::JoinSet;

const FIELDS: &str = "number url title state isDraft reviewDecision createdAt mergedAt closedAt headRefName \
    repository{nameWithOwner} commits(last:1){nodes{commit{oid statusCheckRollup{state}}}} \
    reviewThreads(first:100){nodes{isResolved}}";

/// What mission control keeps of a PR.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Pr {
    pub url: String,
    pub number: u64,
    pub repo: String,
    pub title: String,
    /// OPEN, MERGED or CLOSED.
    pub state: String,
    pub draft: bool,
    pub review: Option<String>,
    /// The latest commit's combined check state: SUCCESS, FAILURE, ERROR, PENDING, EXPECTED.
    pub checks: Option<String>,
    pub head: Option<String>,
    pub open_threads: usize,
    pub branch: Option<String>,
    pub created_at: Option<String>,
    pub merged_at: Option<String>,
    pub closed_at: Option<String>,
}

impl Pr {
    pub fn open(&self) -> bool {
        self.state == "OPEN"
    }
    pub fn failing(&self) -> bool {
        matches!(self.checks.as_deref(), Some("FAILURE" | "ERROR"))
    }
    pub fn pending(&self) -> bool {
        matches!(self.checks.as_deref(), Some("PENDING" | "EXPECTED"))
    }

    fn from_json(v: &Value) -> Option<Pr> {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from);
        let commit = v.pointer("/commits/nodes/0/commit");
        Some(Pr {
            url: s("url")?,
            number: v.get("number")?.as_u64()?,
            repo: v.pointer("/repository/nameWithOwner").and_then(|x| x.as_str()).unwrap_or_default().into(),
            title: s("title").unwrap_or_default(),
            state: s("state").unwrap_or_default(),
            draft: v.get("isDraft").and_then(|x| x.as_bool()).unwrap_or(false),
            review: s("reviewDecision"),
            checks: commit.and_then(|c| c.pointer("/statusCheckRollup/state")).and_then(|x| x.as_str()).map(String::from),
            head: commit.and_then(|c| c.get("oid")).and_then(|x| x.as_str()).map(String::from),
            open_threads: v
                .pointer("/reviewThreads/nodes")
                .and_then(|x| x.as_array())
                .map(|a| a.iter().filter(|t| t.get("isResolved") == Some(&Value::Bool(false))).count())
                .unwrap_or(0),
            branch: s("headRefName"),
            created_at: s("createdAt"),
            merged_at: s("mergedAt"),
            closed_at: s("closedAt"),
        })
    }
}

/// A branch to find the newest PR of.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct BranchAsk {
    pub repo: String,
    pub branch: String,
}

/// prs: urls, branches -> (query, variables), or None when there's nothing to ask.
pub fn build_query(prs: &[String], branches: &[BranchAsk]) -> Option<Value> {
    let (mut decl, mut parts) = (Vec::new(), Vec::new());
    let mut vars = serde_json::Map::new();
    for (i, url) in prs.iter().enumerate() {
        let Some((o, n, x)) = parse_pr(url) else { continue };
        decl.push(format!("$o{i}:String!,$n{i}:String!,$x{i}:Int!"));
        vars.insert(format!("o{i}"), o.into());
        vars.insert(format!("n{i}"), n.into());
        vars.insert(format!("x{i}"), x.into());
        parts.push(format!("p{i}:repository(owner:$o{i},name:$n{i}){{pullRequest(number:$x{i}){{{FIELDS}}}}}"));
    }
    for (i, b) in branches.iter().enumerate() {
        let Some((o, n)) = b.repo.split_once('/') else { continue };
        decl.push(format!("$bo{i}:String!,$bn{i}:String!,$bb{i}:String!"));
        vars.insert(format!("bo{i}"), o.into());
        vars.insert(format!("bn{i}"), n.into());
        vars.insert(format!("bb{i}"), b.branch.clone().into());
        parts.push(format!(
            "b{i}:repository(owner:$bo{i},name:$bn{i}){{pullRequests(headRefName:$bb{i},first:1,orderBy:{{field:CREATED_AT,direction:DESC}}){{nodes{{{FIELDS}}}}}}}"
        ));
    }
    if parts.is_empty() {
        return None;
    }
    Some(json!({ "query": format!("query({}){{{}}}", decl.join(","), parts.join(" ")), "variables": vars }))
}

/// The answer to `build_query`: each url's PR (None: no such PR, or no access) and each branch's PR url.
pub fn read_result(
    data: &Value,
    prs: &[String],
    branches: &[BranchAsk],
) -> (BTreeMap<String, Option<Pr>>, BTreeMap<BranchAsk, Option<String>>) {
    let mut info = BTreeMap::new();
    let mut by_branch = BTreeMap::new();
    for (i, url) in prs.iter().enumerate() {
        info.insert(url.clone(), data.pointer(&format!("/p{i}/pullRequest")).and_then(Pr::from_json));
    }
    for (i, b) in branches.iter().enumerate() {
        let pr = data.pointer(&format!("/b{i}/pullRequests/nodes/0")).and_then(Pr::from_json);
        by_branch.insert(b.clone(), pr.as_ref().map(|p| p.url.clone()));
        if let Some(p) = pr {
            info.insert(p.url.clone(), Some(p));
        }
    }
    (info, by_branch)
}

/// An issue to triage.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Issue {
    pub url: String,
    pub number: u64,
    pub repo: String,
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub updated_at: String,
    pub author: String,
}

const ISSUES_QUERY: &str = "query($q:String!){search(query:$q,type:ISSUE,first:50){nodes{...on Issue{\
    number url title body updatedAt author{login} repository{nameWithOwner} labels(first:6){nodes{name}}}}}}";

pub fn read_issues(data: &Value) -> Vec<Issue> {
    let nodes = data.pointer("/search/nodes").and_then(|n| n.as_array()).cloned().unwrap_or_default();
    nodes
        .iter()
        .filter_map(|n| {
            let s = |k: &str| n.get(k).and_then(|x| x.as_str()).map(String::from);
            Some(Issue {
                url: s("url")?,
                number: n.get("number")?.as_u64()?,
                repo: n.pointer("/repository/nameWithOwner")?.as_str()?.into(),
                title: s("title").unwrap_or_default(),
                body: s("body").unwrap_or_default(),
                labels: n
                    .pointer("/labels/nodes")
                    .and_then(|l| l.as_array())
                    .map(|a| a.iter().filter_map(|l| l.get("name")?.as_str().map(String::from)).collect())
                    .unwrap_or_default(),
                updated_at: s("updatedAt").unwrap_or_default(),
                author: n.pointer("/author/login").and_then(|x| x.as_str()).unwrap_or("ghost").into(),
            })
        })
        .collect()
}

const CI_QUERY: &str = "query($o:String!,$n:String!,$x:Int!){repository(owner:$o,name:$n){pullRequest(number:$x){\
    commits(last:1){nodes{commit{oid statusCheckRollup{contexts(first:100){nodes{__typename \
    ...on CheckRun{name conclusion detailsUrl databaseId} \
    ...on StatusContext{context state targetUrl description}}}}}}}}}}";

const THREADS_QUERY: &str = "query($o:String!,$n:String!,$x:Int!){repository(owner:$o,name:$n){pullRequest(number:$x){\
    reviewThreads(first:100){nodes{id isResolved isOutdated path line originalLine \
    comments(first:20){nodes{author{login} body url}}}}}}}";

pub fn read_threads(data: &Value) -> Option<Vec<Thread>> {
    let nodes = data.pointer("/repository/pullRequest/reviewThreads/nodes")?.as_array()?;
    Some(
        nodes
            .iter()
            .map(|t| Thread {
                id: t.get("id").and_then(|x| x.as_str()).unwrap_or_default().into(),
                resolved: t.get("isResolved").and_then(|x| x.as_bool()).unwrap_or(false),
                outdated: t.get("isOutdated").and_then(|x| x.as_bool()).unwrap_or(false),
                path: t.get("path").and_then(|x| x.as_str()).map(String::from),
                line: t.get("line").and_then(|x| x.as_u64()).or_else(|| t.get("originalLine").and_then(|x| x.as_u64())),
                comments: t
                    .pointer("/comments/nodes")
                    .and_then(|c| c.as_array())
                    .map(|a| {
                        a.iter()
                            .map(|c| Comment {
                                author: c.pointer("/author/login").and_then(|x| x.as_str()).unwrap_or("someone").into(),
                                body: c.get("body").and_then(|x| x.as_str()).unwrap_or_default().into(),
                                url: c.get("url").and_then(|x| x.as_str()).map(String::from),
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            })
            .collect(),
    )
}

/// Runs `gh`. `user`: optional settings `githubUser`, whose token is fetched lazily once and handed
/// to gh alone without blocking TUI startup.
#[derive(Clone, Default)]
pub struct Gh {
    user: Option<String>,
    token: Arc<OnceCell<Result<String, String>>>,
}

impl Gh {
    pub fn for_user(user: Option<String>) -> Self {
        Gh { user, token: Arc::new(OnceCell::new()) }
    }

    /// Resolves and caches the token for `githubUser`, if configured.
    pub async fn ensure_token(&self) -> Result<Option<String>> {
        let Some(user) = &self.user else { return Ok(None) };
        let res = self
            .token
            .get_or_init(|| async { Self::token_for(user).await.map_err(|e| e.to_string()) })
            .await;
        match res {
            Ok(t) => Ok(Some(t.clone())),
            Err(e) => bail!("{e}"),
        }
    }

    async fn run_raw(token: Option<&str>, args: &[&str], input: Option<&[u8]>) -> Result<(bool, String, String)> {
        let mut cmd = Command::new("gh");
        cmd.args(args).env_remove("GITHUB_TOKEN").env_remove("GH_TOKEN");
        if let Some(t) = token {
            cmd.env("GH_TOKEN", t);
        }
        cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().context("gh isn't installed")?;
        if let Some(i) = input {
            child.stdin.take().unwrap().write_all(i).await?;
        } else {
            drop(child.stdin.take());
        }
        let out = tokio::time::timeout(std::time::Duration::from_secs(60), child.wait_with_output())
            .await
            .map_err(|_| anyhow!("gh took longer than a minute"))??;
        Ok((out.status.success(), String::from_utf8_lossy(&out.stdout).into(), String::from_utf8_lossy(&out.stderr).into()))
    }

    async fn run(&self, args: &[&str], input: Option<&[u8]>) -> Result<(bool, String, String)> {
        let token = match self.ensure_token().await {
            Ok(t) => t,
            Err(_) => None,
        };
        Self::run_raw(token.as_deref(), args, input).await
    }

    /// The token gh keeps for `user`.
    pub async fn token_for(user: &str) -> Result<String> {
        let (ok, out, _) = Self::run_raw(None, &["auth", "token", "--hostname", "github.com", "--user", user], None).await?;
        if !ok || out.trim().is_empty() {
            bail!("gh has no token for {user}. Run: gh auth login");
        }
        Ok(out.trim().to_string())
    }

    /// One GraphQL request: its data, or why not.
    pub async fn graphql(&self, body: &Value) -> Result<Value> {
        let (ok, out, err) = self.run(&["api", "graphql", "--input", "-"], Some(body.to_string().as_bytes())).await?;
        let json: Value = serde_json::from_str(&out).unwrap_or(Value::Null);
        if let Some(d) = json.get("data").filter(|d| !d.is_null()) {
            return Ok(d.clone());
        }
        let msg = json
            .pointer("/errors/0/message")
            .and_then(|m| m.as_str())
            .map(String::from)
            .unwrap_or_else(|| first_line(&err));
        if !ok && msg.contains("auth") {
            bail!("gh isn't signed in. Run: gh auth login");
        }
        bail!("GitHub: {}", rounds::clip(&msg, 160))
    }

    /// A text from GitHub's REST API (a job log): Ok(text) or Err(why).
    pub async fn text(&self, path: &str) -> Result<String> {
        // Job logs carry colour codes: gh refuses to print them unless told to. They're stripped
        // before anything is sent on.
        let (mut ok, mut out, mut err) = self.run(&["api", "--allow-escape-sequences", path], None).await?;
        if !ok && err.contains("unknown flag") {
            (ok, out, err) = self.run(&["api", path], None).await?;
        }
        if ok {
            return Ok(out);
        }
        if err.contains("410") {
            bail!("GitHub no longer keeps this log");
        }
        bail!("{}", rounds::clip(&first_line(&err), 120))
    }

    pub async fn issues(&self, query: &str) -> Result<Vec<Issue>> {
        Ok(read_issues(&self.graphql(&json!({ "query": ISSUES_QUERY, "variables": { "q": query } })).await?))
    }

    pub async fn threads(&self, url: &str) -> Result<Vec<Thread>> {
        let (o, n, x) = parse_pr(url).ok_or_else(|| anyhow!("Not a GitHub pull request link"))?;
        let d = self.graphql(&json!({ "query": THREADS_QUERY, "variables": { "o": o, "n": n, "x": x } })).await?;
        read_threads(&d).ok_or_else(|| anyhow!("GitHub has no such pull request"))
    }

    /// The message for the failed checks of the PR's latest commit, with the failing part of up to
    /// three jobs' logs.
    pub async fn ci_round(&self, url: &str) -> Result<String> {
        let (o, n, x) = parse_pr(url).ok_or_else(|| anyhow!("Not a GitHub pull request link"))?;
        let repo = format!("{o}/{n}");
        let d = self.graphql(&json!({ "query": CI_QUERY, "variables": { "o": o, "n": n, "x": x } })).await?;
        let commit = d.pointer("/repository/pullRequest/commits/nodes/0/commit").ok_or_else(|| anyhow!("GitHub has no such pull request"))?;
        let nodes = commit.pointer("/statusCheckRollup/contexts/nodes").and_then(|n| n.as_array()).cloned().unwrap_or_default();
        let mut checks: Vec<FailedCheck> = rounds::failed_checks(&nodes);
        if checks.is_empty() {
            bail!("No check failed on the latest commit");
        }
        let mut set = JoinSet::new();
        for (i, c) in checks.iter_mut().enumerate() {
            let Some(job) = c.job else {
                c.missing = Some(match &c.description {
                    Some(d) => format!("{d}, not a GitHub Actions job"),
                    None => "not a GitHub Actions job".into(),
                });
                continue;
            };
            if i >= 3 {
                c.missing = Some("not fetched, more checks failed".into());
                continue;
            }
            let gh = self.clone();
            let path = format!("repos/{repo}/actions/jobs/{job}/logs");
            set.spawn(async move { (i, gh.text(&path).await) });
        }
        while let Some(joined) = set.join_next().await {
            if let Ok((i, res)) = joined {
                match res {
                    Ok(log) => checks[i].excerpt = Some(rounds::failure_excerpt(&log)),
                    Err(e) => checks[i].missing = Some(e.to_string()),
                }
            }
        }
        let sha = commit.get("oid").and_then(|s| s.as_str()).unwrap_or_default();
        Ok(rounds::ci_message(url, x, &repo, sha, &checks))
    }
}

fn first_line(s: &str) -> String {
    s.trim().lines().next().unwrap_or("gh failed").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_stay_out_of_the_query_text() {
        let q = build_query(
            &["https://github.com/acme/web/pull/3".into()],
            &[BranchAsk { repo: "acme/web".into(), branch: "fix\"){evil}".into() }],
        )
        .unwrap();
        let text = q["query"].as_str().unwrap();
        assert!(!text.contains("evil") && !text.contains("acme"));
        assert_eq!(q["variables"]["bb0"], "fix\"){evil}");
        assert_eq!(q["variables"]["x0"], 3);
        assert!(build_query(&[], &[]).is_none());
    }

    #[test]
    fn maps_aliases_back() {
        let data: Value = serde_json::from_str(
            r#"{"p0":{"pullRequest":{"number":3,"url":"https://github.com/acme/web/pull/3","title":"Fix","state":"OPEN",
                 "isDraft":false,"repository":{"nameWithOwner":"acme/web"},
                 "commits":{"nodes":[{"commit":{"oid":"abc","statusCheckRollup":{"state":"FAILURE"}}}]},
                 "reviewThreads":{"nodes":[{"isResolved":false},{"isResolved":true}]}}},
                "p1":null,
                "b0":{"pullRequests":{"nodes":[]}}}"#,
        )
        .unwrap();
        let urls = vec!["https://github.com/acme/web/pull/3".to_string(), "https://github.com/acme/web/pull/9".to_string()];
        let b = BranchAsk { repo: "acme/web".into(), branch: "x".into() };
        let (info, by_branch) = read_result(&data, &urls, std::slice::from_ref(&b));
        let pr = info[&urls[0]].clone().unwrap();
        assert!(pr.failing() && pr.open_threads == 1 && pr.head.as_deref() == Some("abc"));
        assert_eq!(info[&urls[1]], None);
        assert_eq!(by_branch[&b], None);
    }
}
