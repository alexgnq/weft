import { test } from "node:test";
import assert from "node:assert/strict";
import { failureExcerpt, failedChecks, ciMessage, threadsMessage, parseOptions, optionKeys, screenTail, MAX_MESSAGE } from "../board/rounds.js";

const ts = (s) => `2026-11-03T21:26:16.1737290Z ${s}`;

test("failureExcerpt keeps the step that failed, without timestamps", () => {
  const log = [
    ts("##[group]Run actions/checkout@v4"), ts("checking out"), ts("##[endgroup]"),
    ts("##[group]Run go test ./..."), ts("ok  pkg/a 0.1s"), ts("--- FAIL: TestX (0.03s)"), ts("FAIL pkg/b"),
    ts("##[error]Process completed with exit code 1."), ts("Post job cleanup."),
  ].join("\n");
  const e = failureExcerpt(log);
  assert.ok(e.startsWith("##[group]Run go test"));
  assert.ok(e.includes("--- FAIL: TestX"));
  assert.ok(e.endsWith("##[error]Process completed with exit code 1."));
  assert.ok(!e.includes("checking out") && !e.includes("2026-11-03") && !e.includes("cleanup"));
});

test("failureExcerpt cuts a long step to its tail, keeping earlier failures", () => {
  const body = Array.from({ length: 400 }, (_, i) => (i === 10 ? "--- FAIL: TestEarly" : `line ${i}`));
  const e = failureExcerpt(["##[group]Run make test", ...body, "##[error]exit 2"].join("\n"));
  const lines = e.split("\n");
  assert.ok(lines.length < 160);
  assert.ok(e.includes("--- FAIL: TestEarly"));
  assert.ok(e.includes("line 399"));
});

test("failedChecks finds failed check runs and statuses", () => {
  const f = failedChecks([
    { __typename: "CheckRun", name: "build", conclusion: "FAILURE", detailsUrl: "u1", databaseId: 7 },
    { __typename: "CheckRun", name: "lint", conclusion: "SUCCESS", detailsUrl: "u2", databaseId: 8 },
    { __typename: "StatusContext", context: "ci/jenkins", state: "ERROR", targetUrl: "u3" },
  ]);
  assert.deepEqual(f.map((c) => [c.name, c.job]), [["build", 7], ["ci/jenkins", null]]);
});

test("ciMessage names the PR, each failed check, and asks for READY", () => {
  const m = ciMessage({ url: "https://github.com/o/r/pull/4", number: 4, repo: "o/r", sha: "abcdef1234",
    checks: [{ name: "build", url: "u1", excerpt: "FAIL x" }, { name: "deploy", url: "u2", missing: "GitHub no longer keeps it" }] });
  assert.match(m, /^CI failed on o\/r #4 .* commit abcdef1\./);
  assert.ok(m.includes("```\nFAIL x\n```"));
  assert.ok(m.includes("(No log: GitHub no longer keeps it. Open the link above.)"));
  assert.ok(m.trimEnd().endsWith("READY https://github.com/o/r/pull/4."));
});

test("threadsMessage lists unresolved threads only, with place, authors and link", () => {
  const m = threadsMessage({ url: "U", number: 9, repo: "o/r", threads: [
    { isResolved: true, path: "a.go", line: 1, comments: { nodes: [{ author: { login: "x" }, body: "done" }] } },
    { isResolved: false, isOutdated: true, path: "b.go", line: null, originalLine: 34,
      comments: { nodes: [{ author: { login: "copilot" }, body: "The godoc\nsays more", url: "L1" }, { author: { login: "me" }, body: "why?" }] } },
  ] });
  assert.match(m, /^1 unresolved review thread on o\/r #9 \(U\):/);
  assert.ok(m.includes("1. b.go:34 (outdated)\n   @copilot: The godoc says more\n   @me: why?\n   L1"));
  assert.ok(!m.includes("a.go"));
});

test("messages never exceed the size an agent gets pasted", () => {
  const threads = Array.from({ length: 100 }, (_, i) => ({ isResolved: false, path: `f${i}`, line: i, comments: { nodes: [{ author: { login: "x" }, body: "y".repeat(2000) }] } }));
  assert.ok(threadsMessage({ url: "U", number: 1, repo: "o/r", threads }).length <= MAX_MESSAGE);
});

test("parseOptions reads Copilot's and Codex's pickers, not old answered ones", () => {
  const copilot = ["│ Do you trust the files in this folder? │", "│ ❯ 1. Yes │", "│   2. Yes, and remember this folder │", "│   3. No (Esc) │", "│ ↑/↓ to navigate │"].join("\n");
  assert.deepEqual(parseOptions(copilot).map((o) => [o.n, o.selected]), [[1, true], [2, false], [3, false]]);
  assert.equal(parseOptions(copilot)[1].label, "Yes, and remember this folder");
  const codex = "Trust this folder?\n\n› 1. Trust and continue\n  2. Back\n\n  enter continue";
  assert.equal(parseOptions(codex).length, 2);
  assert.deepEqual(parseOptions("Steps:\n1. build\n2. test\nDone."), []); // a list, nothing selected
});

test("optionKeys moves from the selected choice to the wanted one, then enter", () => {
  const o = [{ n: 1, selected: false }, { n: 2, selected: true }, { n: 3, selected: false }];
  assert.deepEqual(optionKeys(o, 3), ["down", "enter"]);
  assert.deepEqual(optionKeys(o, 1), ["up", "enter"]);
  assert.deepEqual(optionKeys(o, 2), ["enter"]);
  assert.equal(optionKeys(o, 9), null);
});

test("screenTail drops trailing blank lines", () => {
  assert.equal(screenTail("a\nb\n\n  \n", 5), "a\nb");
});

test("screenTail unboxes Copilot's dialog so the question and its choices show", () => {
  const W = 60, row = (s) => ("│ " + s).padEnd(W - 1) + "│";
  const screen = ["╭" + "─".repeat(W - 2) + "╮", row('Launch extension "plugin:x"?'), row(""), row("❯ 1. Yes"), row("  2. Yes, and always allow"),
    row("  3. No (Esc)"), row(""), row("↑/↓ to navigate · enter to select"), "╰" + "─".repeat(W - 2) + "╯", "", ""].join("\n");
  const tail = screenTail(screen, 10);
  assert.equal(tail.split("\n")[0], 'Launch extension "plugin:x"?');
  assert.ok(!/[│╭╰─]/.test(tail));
  assert.deepEqual(parseOptions(tail).map((o) => [o.n, o.selected]), [[1, true], [2, false], [3, false]]);
});

test("failureExcerpt drops the log's colour codes", () => {
  const log = "2026-12-01T10:00:00.0Z ##[group]Run make test\n\x1b[36;1mmake test\x1b[0m\n##[error]Process completed with exit code 1.";
  assert.equal(failureExcerpt(log), "##[group]Run make test\nmake test\n##[error]Process completed with exit code 1.");
});
