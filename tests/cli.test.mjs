import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, writeFile, readFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { run, recipients, ciRound, threadsRound } from "../board/cli.js";
import { normalizeWorld } from "../board/rex.js";

const S1 = "session:01a2aaaa-0000-7000-8000-000000111111";
const PR = "https://github.com/acme/billing-api/pull/467";
const SCREEN = [
  "Edit file api.ts?",
  "╭──────────────────────────╮",
  "│ Do you want to proceed?  │",
  "│ ❯ 1. Yes                 │",
  "│   2. Yes, and don't ask  │",
  "│   3. No (esc)            │",
  "╰──────────────────────────╯",
].join("\n");

function fakeRex(state = "blocked") {
  const sent = [];
  const raw = { host: "h", sessions: [{ id: S1, label: "billing", blocks: [
    { id: "block:01a2-agent-aaaaaa", label: "shell", creator: "com.superlogical.terminal", host: "h", window: "window:1",
      process: { name: "claude", cwd: "/src/billing-api" }, title: "✳ Fix the billing export",
      records: [{ app: "claude-code", effective_app: "claude-code", state, msg: "Allow edit to api.ts?", updated_at: "2026-12-11T10:00:00Z" }] },
  ] }] };
  return {
    sent,
    stats: { processes: 0 },
    async world() { return normalizeWorld(raw); },
    async capture() { return SCREEN; },
    async keys(session, block, keys) { sent.push({ session, block, keys }); },
    async say(session, block, text) { sent.push({ session, block, text }); },
    async focus(session, block, window) { sent.push({ session, block, window }); },
  };
}

const deps = async (rex = fakeRex(), extra = {}) => ({ rex, dir: await mkdtemp(join(tmpdir(), "rexorch-cli-")), now: () => 1765400000000, ...extra });

test("question shows the agent's screen end and its choices", async () => {
  const q = await run(["question", "aaaaaa"], await deps());
  assert.equal(q.name, "Fix the billing export");
  assert.equal(q.app, "claude-code");
  assert.equal(q.msg, "Allow edit to api.ts?");
  assert.deepEqual(q.options.map((o) => [o.n, o.selected]), [[1, true], [2, false], [3, false]]);
  assert.ok(q.screen.startsWith("Edit file api.ts?"));
});

test("answer sends the keys that pick a choice; a choice that isn't there sends nothing", async () => {
  const rex = fakeRex();
  const d = await deps(rex);
  const a = await run(["answer", "block:01a2-agent-aaaaaa", "3"], d);
  assert.deepEqual(rex.sent, [{ session: S1, block: "block:01a2-agent-aaaaaa", keys: ["down", "down", "enter"] }]);
  assert.equal(a.choice, "No (esc)");
  await assert.rejects(run(["answer", "aaaaaa", "7"], d), /no choice 7/);
  await assert.rejects(run(["answer", "zzzzzz", "1"], d), /No block zzzzzz/);
  assert.equal(rex.sent.length, 1);
});

test("say pastes and submits; send won't type into an agent that asks", async () => {
  const rex = fakeRex();
  const d = await deps(rex);
  await run(["say", "aaaaaa", "use", "the", "fixture"], d);
  assert.deepEqual(rex.sent[0], { session: S1, block: "block:01a2-agent-aaaaaa", text: "use the fixture" });
  const file = join(d.dir, "round.txt");
  await writeFile(file, "CI failed on acme/billing-api #467\n");
  await assert.rejects(run(["send", "aaaaaa", file], d), /is asking something/);
  const idle = fakeRex("idle");
  await run(["send", "aaaaaa", file], { ...d, rex: idle });
  assert.equal(idle.sent[0].text, "CI failed on acme/billing-api #467");
});

test("hide and unhide edit hidden.json under the session's short id", async () => {
  const d = await deps();
  await run(["hide", S1, PR], d);
  await run(["hide", "111111", PR], d);
  assert.deepEqual(JSON.parse(await readFile(join(d.dir, "hidden.json"), "utf8")), { "111111": [PR] });
  await run(["unhide", "111111"], d);
  assert.deepEqual(JSON.parse(await readFile(join(d.dir, "hidden.json"), "utf8")), {});
});

test("focus goes to the block's window", async () => {
  const rex = fakeRex();
  await run(["focus", "aaaaaa"], await deps(rex));
  assert.deepEqual(rex.sent, [{ session: S1, block: "block:01a2-agent-aaaaaa", window: "window:1" }]);
});

test("snapshot: the board's when fresh, else one computed without writing", async () => {
  const d = await deps();
  await writeFile(join(d.dir, "snapshot.json"), JSON.stringify({ at: 1765400000000 - 1000, sessions: [], mark: 1 }));
  assert.equal((await run(["snapshot"], d)).mark, 1);
  let made = 0;
  const stale = { ...d, now: () => 1765400000000 + 120000, makeEngine: () => ({ tick: async () => { made++; return { at: 1, sessions: [] }; } }) };
  assert.equal((await run(["snapshot"], stale)).at, 1);
  assert.equal(made, 1);
});

test("an unknown command says how to use it", async () => {
  await assert.rejects(run(["dance"], await deps()), /Unknown command dance\. Usage/);
});

test("recipients: the PR's agent first, then the session's other live agents", () => {
  const g = (block, name, prs = [], ended = false) => ({ block, name, app: "codex", ended, prs: prs.map((url) => ({ url })) });
  const snap = { sessions: [
    { groups: [g("block:x", "elsewhere")] },
    { groups: [g("block:a", "alpha"), g("block:b", "beta", [PR]), g("block:c", "gone", [], true), g(null, "Other PRs")] },
  ] };
  assert.deepEqual(recipients(snap, PR).map((t) => t.name), ["beta", "alpha"]);
  assert.deepEqual(recipients(snap, "https://github.com/acme/octo/pull/1").map((t) => t.name), ["elsewhere", "alpha", "beta"]);
});

test("ciRound: each failed job's log excerpt, a check without a job by its link", async () => {
  const gh = {
    async githubQuery() {
      return { repository: { pullRequest: { commits: { nodes: [{ commit: { oid: "abc1234def", statusCheckRollup: { contexts: { nodes: [
        { __typename: "CheckRun", name: "test", conclusion: "FAILURE", detailsUrl: "https://github.com/acme/billing-api/actions/runs/1/job/9", databaseId: 9 },
        { __typename: "StatusContext", context: "deploy/preview", state: "ERROR", targetUrl: "https://ci.example-corp.net/1", description: "Preview failed" },
        { __typename: "CheckRun", name: "lint", conclusion: "SUCCESS" },
      ] } } } }] } } } };
    },
    async githubText(url) {
      assert.equal(url, "https://api.github.com/repos/acme/billing-api/actions/jobs/9/logs");
      return { status: 200, text: "2026-12-11T10:00:00.0Z ##[group]Run npm test\nexpected 2 got 3\n##[error]Process completed with exit code 1." };
    },
  };
  const text = await ciRound(gh, PR);
  assert.match(text, /CI failed on acme\/billing-api #467 .* commit abc1234/);
  assert.match(text, /expected 2 got 3/);
  assert.match(text, /deploy\/preview: https:\/\/ci\.example-corp\.net\/1/);
  assert.match(text, /Preview failed, not a GitHub Actions job/);
  assert.doesNotMatch(text, /lint/);
  await assert.rejects(ciRound(gh, "https://example.com/x"), /Not a GitHub pull request link/);
});

test("threadsRound lists unresolved threads and refuses when there are none", async () => {
  const thread = (isResolved) => ({ isResolved, path: "src/export.ts", line: 12, comments: { nodes: [{ author: { login: "octo" }, body: "Round half up?", url: `${PR}#r1` }] } });
  const gh = (threads) => ({ githubQuery: async () => ({ repository: { pullRequest: { reviewThreads: { nodes: threads } } } }) });
  const text = await threadsRound(gh([thread(false), thread(true)]), PR);
  assert.match(text, /^1 unresolved review thread on acme\/billing-api #467/);
  assert.match(text, /src\/export\.ts:12/);
  assert.match(text, /@octo: Round half up\?/);
  await assert.rejects(threadsRound(gh([thread(true)]), PR), /No unresolved review threads/);
});
