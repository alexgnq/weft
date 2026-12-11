import { test } from "node:test";
import assert from "node:assert/strict";
import { prUrls, prRefs, createdLinks, rowsText } from "../board/urls.js";
import { parsePr, parseRemote, buildQuery, readResult } from "../board/github.js";
import { columnOf, groupsOf, nextBadge, waited } from "../board/model.js";

const pr = (over = {}) => ({
  url: "https://github.com/o/r/pull/1", number: 1, title: "t", state: "OPEN", isDraft: false, reviewDecision: null,
  createdAt: "2026-12-01T10:00:00Z", mergedAt: null, closedAt: null,
  commits: { nodes: [{ commit: { statusCheckRollup: { state: "SUCCESS" } } }] }, reviewThreads: { nodes: [] }, ...over,
});
const checks = (state) => ({ commits: { nodes: [{ commit: { statusCheckRollup: { state } } }] } });

test("prUrls finds links, once each, without trailing punctuation or paths", () => {
  assert.deepEqual(prUrls("READY https://github.com/a/b/pull/12.\nsee https://github.com/a/b/pull/12/files"), ["https://github.com/a/b/pull/12"]);
  assert.equal(prUrls("https://github.com/o/r1/pull/1 and https://github.com/o/r2/pull/2").length, 2);
});

test("prUrls joins a link an agent's TUI wrapped at full width, inside a box", () => {
  const W = 40, row = (s) => ("│ " + s).padEnd(W - 1) + "│";
  const box = [row("Opened the pull request:"), "│ https://github.com/example-corp/rocketr│", row("y/pull/2104"), row("1. next")].join("\n");
  assert.deepEqual(prUrls(box), ["https://github.com/example-corp/rocketry/pull/2104"]);
});

test("prUrls doesn't join a link that ends a short line", () => {
  assert.deepEqual(prUrls("y".repeat(80) + "\nREADY https://github.com/a/b/pull/7\n1. next"), ["https://github.com/a/b/pull/7"]);
});

test("parsePr and parseRemote", () => {
  assert.deepEqual(parsePr("https://github.com/o/r.x/pull/9"), { owner: "o", name: "r.x", number: 9 });
  assert.equal(parsePr("https://gitlab.com/o/r/pull/9"), null);
  assert.equal(parseRemote("git@github.com:o/r.git\n"), "o/r");
  assert.equal(parseRemote("https://github.com/o/r"), "o/r");
  assert.equal(parseRemote("https://gitlab.com/o/r.git"), null);
});

test("buildQuery keeps values out of the query text", () => {
  const q = buildQuery(["https://github.com/o/r/pull/3"], [{ key: "k", repo: "o/r", branch: 'x"){evil}' }]);
  assert.ok(!q.query.includes("evil"));
  assert.equal(q.variables.bb0, 'x"){evil}');
  assert.equal(q.variables.x0, 3);
  assert.equal(buildQuery([], []), null);
});

test("readResult maps aliases back, missing ones to null", () => {
  const prs = ["https://github.com/o/r/pull/1", "https://github.com/o/r/pull/2"];
  const branches = [{ key: "a", repo: "o/r", branch: "feat" }, { key: "b", repo: "o/r", branch: "none" }];
  const found = pr({ url: "https://github.com/o/r/pull/5" });
  const r = readResult({ data: { p0: { pullRequest: pr() }, p1: null, b0: { pullRequests: { nodes: [found] } }, b1: { pullRequests: { nodes: [] } } } }, prs, branches);
  assert.equal(r.info[prs[0]].number, 1);
  assert.equal(r.info[prs[1]], null);
  assert.equal(r.branchPr.a, found.url);
  assert.equal(r.branchPr.b, null);
  assert.equal(r.info[found.url], found);
});

test("columnOf follows the orchestrator's flow", () => {
  const col = (p, fixer) => columnOf(p, fixer).column;
  assert.equal(col(pr(checks("FAILURE"))), "needs");
  assert.equal(columnOf(pr(checks("FAILURE"))).reason, "CI failed");
  assert.equal(col(pr(checks("FAILURE")), { status: "working" }), "review");
  assert.equal(col(pr({ isDraft: true, ...checks("FAILURE") })), "review");
  assert.equal(col(pr(checks("PENDING"))), "review");
  assert.equal(col(pr({ reviewThreads: { nodes: [{ isResolved: false }] } })), "review");
  assert.equal(col(pr({ reviewDecision: "CHANGES_REQUESTED" })), "review");
  assert.equal(col(pr({ reviewDecision: "REVIEW_REQUIRED" })), "review");
  assert.equal(col(pr({ reviewDecision: "APPROVED" })), "ready");
  assert.equal(col(pr()), "ready");
  assert.equal(col(pr(checks(null))), "ready");
  assert.equal(col(pr({ state: "MERGED" }), { status: "working" }), "done");
});

const pane = (terminal, over = {}) => ({ pane: `p-${terminal}`, terminal, status: "idle", branch: "main", cwd: "/repo", title: terminal, ...over });
const ids = (g) => g.prs.map((x) => x.url.split("/").pop());

test("a PR goes under the agent that created it: the implementer in its worktree, not the orchestrator that relayed it", () => {
  const p1 = pr({ url: "https://github.com/o/r/pull/1" }), p2 = pr({ url: "https://github.com/o/r/pull/2", createdAt: "2026-12-01T11:00:00Z" });
  const orch = pane("t1"), impl = pane("t2", { branch: "feat/a", cwd: "/wt/a" });
  const { groups } = groupsOf({
    panes: [orch, impl],
    // The implementer printed READY first; the orchestrator named both PRs later.
    prs: [{ url: p1.url, pr: p1, entry: { seen: { t2: 100, t1: 200 } } }, { url: p2.url, pr: p2, entry: { seen: { t1: 300 } } }],
    branchPr: { "/wt/a\nfeat/a": p1.url },
  });
  assert.deepEqual(groups.map((g) => [g.terminal, ids(g)]), [["t1", ["2"]], ["t2", ["1"]]]);
});

test("in a checkout several agents share, the branch tells nothing: the first to print a PR made it", () => {
  const a = pr({ url: "https://github.com/o/r/pull/466" }), b = pr({ url: "https://github.com/o/r/pull/467" }), c = pr({ url: "https://github.com/o/x/pull/34" });
  const shared = { branch: "perf/x", cwd: "/repo" };
  const panes = [pane("t1", shared), pane("t2", shared), pane("t19", { ...shared, program: { name: "Copilot" } })];
  const { groups } = groupsOf({
    panes,
    prs: [{ url: a.url, pr: a, entry: { seen: { t19: 10, t1: 50 } } }, { url: b.url, pr: b, entry: { seen: { t1: 60 } } }, { url: c.url, pr: c, entry: { seen: { t1: 70 } } }],
    branchPr: { "/repo\nperf/x": a.url },
  });
  assert.deepEqual(groups.map((g) => [g.terminal, g.prs.length]), [["t1", 2], ["t2", 0], ["t19", 1]]);
});

test("a PR found only by a branch: its agent in its own worktree, else Other PRs", () => {
  const a = pr({ url: "https://github.com/o/r/pull/5" });
  const solo = groupsOf({ panes: [pane("t1"), pane("t2", { branch: "feat/a", cwd: "/wt/a" })], prs: [{ url: a.url, pr: a, entry: { branch: "t2", seen: {} } }], branchPr: { "/wt/a\nfeat/a": a.url } });
  assert.deepEqual(solo.groups.find((g) => g.terminal === "t2").prs.map((x) => x.url), [a.url]);
  const shared = groupsOf({ panes: [pane("t1", { branch: "feat/a" }), pane("t2", { branch: "feat/a" })], prs: [{ url: a.url, pr: a, entry: { seen: {} } }], branchPr: { "/repo\nfeat/a": a.url } });
  assert.equal(shared.groups.at(-1).id, "other");
  assert.deepEqual(ids(shared.groups.at(-1)), ["5"]);
});

test("a helper an agent started counts as that agent; an ended agent keeps its PRs under its name", () => {
  const a = pr({ url: "https://github.com/o/r/pull/7" }), b = pr({ url: "https://github.com/o/r/pull/8" });
  const { groups } = groupsOf({
    panes: [pane("t1")],
    prs: [{ url: a.url, pr: a, entry: { seen: { t9: 1 } } }, { url: b.url, pr: b, entry: { seen: { t5: 1 } } }],
    parents: { t9: "t1" },
    names: { t5: { name: "Copilot: fix login", program: null } },
  });
  assert.deepEqual(groups.map((g) => [g.terminal, g.ended, g.name, ids(g)]), [["t1", false, "repo", ["7"]], ["t5", true, "Copilot: fix login", ["8"]]]);
});

test("a fixer working on a PR's branch keeps it in review; old merged PRs fold away", () => {
  const now = Date.parse("2026-12-01T12:00:00Z");
  const failingPr = pr({ url: "https://github.com/o/r/pull/3", ...checks("FAILURE") });
  const old = pr({ url: "https://github.com/o/r/pull/2", state: "MERGED", mergedAt: "2026-11-20T00:00:00Z" });
  const { groups, older } = groupsOf({
    panes: [pane("t1"), pane("t2", { status: "working", branch: "fix/ci", cwd: "/wt/ci" })],
    prs: [{ url: failingPr.url, pr: failingPr, entry: { seen: { t1: 1 } } }, { url: old.url, pr: old, entry: { seen: { t1: 1 } } }],
    branchPr: { "/wt/ci\nfix/ci": failingPr.url }, now,
  });
  assert.equal(older, 1);
  // The agent in its own worktree on the branch made it, and it's working on it: in review.
  const t2 = groups.find((g) => g.terminal === "t2");
  assert.equal(t2.prs[0].column, "review");
  assert.equal(t2.prs[0].fixer.terminal, "t2");
});

test("a plain shell is a group only when it owns a PR", () => {
  const a = pr({ url: "https://github.com/o/r/pull/4" });
  assert.equal(groupsOf({ panes: [pane("t3", { status: null })], prs: [] }).groups.length, 0);
  assert.equal(groupsOf({ panes: [pane("t3", { status: null })], prs: [{ url: a.url, pr: a, entry: { seen: { t3: 1 } } }] }).groups.length, 1);
});

test("nextBadge clears what an earlier run left, then sets only on change", () => {
  assert.deepEqual(nextBadge(undefined, 0), { value: null, set: true });
  assert.deepEqual(nextBadge(null, 0), { value: null, set: false });
  assert.deepEqual(nextBadge(null, 2), { value: "2", set: true });
  assert.deepEqual(nextBadge("2", 2), { value: "2", set: false });
});

test("prRefs finds the short references agents write, for the space's owners", () => {
  const text = "The fix is reviewed in billing-api#467 and release-bot#34. Merge #467 first.\nSee octo/tools#12 and https://github.com/a/b/pull/5.";
  assert.deepEqual(prRefs(text, ["acme"]).sort(), [
    "https://github.com/a/b/pull/5",
    "https://github.com/acme/billing-api/pull/467",
    "https://github.com/acme/release-bot/pull/34",
    "https://github.com/octo/tools/pull/12",
  ]);
});

test("prRefs skips bare numbers, words that aren't repos, and parts of links", () => {
  assert.deepEqual(prRefs("PR#12, issue#3, step#2, round#1 and #467", ["acme"]), []);
  assert.deepEqual(prRefs("see https://github.com/a/b/pull/5#discussion_r1", ["acme"]), ["https://github.com/a/b/pull/5"]);
  assert.deepEqual(prRefs("billing-api#467", []), []); // no owner known: can't tell whose repo
  assert.deepEqual(prRefs("tools#9", ["acme", "octo"]).sort(), ["https://github.com/acme/tools/pull/9", "https://github.com/octo/tools/pull/9"]);
});

test("createdLinks finds the PR a terminal opened with gh pr create, not ones it only relays", () => {
  const box = (l) => `  ${l}`.padEnd(70) + "┃";
  const copilot = [
    box("$ gh pr create --title \"perf(db): tune the chart\" --body \"$(cat <<'EOF'"),
    box("  Roll the chart out outside peak hours."),
    ...Array.from({ length: 90 }, (_, i) => box(`  body line ${i}`)),
    box("  EOF"),
    box("  )\""),
    box("https://github.com/acme/billing-api/pull/466"),
    box("hint: if you need to wait for this pull request to be reviewed, use this instead of polling:"),
    box("    gh event listen --resource https://github.com/acme/billing-api/pull/466 --event x"),
  ].join("\n");
  assert.deepEqual(createdLinks(copilot), ["https://github.com/acme/billing-api/pull/466"]);
  const orchestrator = "Implementer says:\nREADY https://github.com/acme/billing-api/pull/466\nNext, merge #467.";
  assert.deepEqual(createdLinks(orchestrator), []);
  // A link alone on a line without a gh pr create before it is a mention, not a creation.
  assert.deepEqual(createdLinks("Opened earlier:\nhttps://github.com/acme/billing-api/pull/12"), []);
});

test("the terminal that ran gh pr create owns the PR, ahead of anyone who named it first", () => {
  const a = pr({ url: "https://github.com/o/r/pull/466" });
  const shared = { branch: "perf/x", cwd: "/repo" };
  const { groups } = groupsOf({ panes: [pane("t1", shared), pane("t19", shared)], prs: [{ url: a.url, pr: a, entry: { seen: { t1: 10, t19: 50 }, creator: "t19" } }] });
  assert.deepEqual(groups.map((g) => [g.terminal, g.prs.length]), [["t1", 0], ["t19", 1]]);
});

test("rowsText joins rows the program wrapped and keeps the others apart", () => {
  const row = (s, wrapped = false) => ({ wrapped, cells: [...s].map((ch) => ({ text: ch === "_" ? "" : ch, wide: false })) });
  const text = rowsText([row("READY https://github.com/acme/bil", true), row("ling-api/pull/7"), row("next__line")]);
  assert.equal(text, "READY https://github.com/acme/billing-api/pull/7\nnext  line\n");
  assert.deepEqual(prUrls(text), ["https://github.com/acme/billing-api/pull/7"]);
});

test("agents that ask come first, the one that waited longest first; waited() is short", () => {
  const { groups } = groupsOf({ panes: [pane("t1"), pane("t2", { status: "blocked", since: 2000 }), pane("t3", { status: "blocked", since: 1000 })], prs: [] });
  assert.deepEqual(groups.map((g) => g.terminal), ["t3", "t2", "t1"]);
  const now = Date.parse("2026-12-03T12:00:00Z");
  assert.equal(waited(now - 30000, now), "now");
  assert.equal(waited(now - 6 * 60000, now), "6m");
  assert.equal(waited(now - 3 * 3600000, now), "3h");
  assert.equal(waited(now - 2 * 86400000, now), "2d");
  assert.equal(waited(null, now), "");
});
