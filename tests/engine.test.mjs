import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, mkdir, writeFile, readFile, readdir } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { normalizeWorld, shortId, sameId, createRex } from "../board/rex.js";
import { agentOf, nameOf, knownAgent, readBranch, createEngine, BOARD_APP, READ_VERSION } from "../board/engine.js";

const S1 = "session:01a2aaaa-0000-7000-8000-000000111111";
const S2 = "session:01a2bbbb-0000-7000-8000-000000222222";
const HOST = "host-local";
const PR1 = "https://github.com/acme/billing-api/pull/467";
const PR2 = "https://github.com/acme/billing-api/pull/470";

const rec = (state, at = "2026-12-11T10:00:00Z", over = {}) => ({ app: "claude-code", effective_app: "claude-code", state, updated_at: at, ...over });
const blk = (id, over = {}) => ({ id, label: "shell", creator: "com.superlogical.terminal", host: HOST, window: "window:1", process: { name: "zsh", argv0: "-zsh", cwd: "/tmp" }, title: "", records: [], ...over });

const ghPr = (url, over = {}) => ({
  url, number: Number(url.split("/").pop()), title: "Fix export rounding", state: "OPEN", isDraft: false, reviewDecision: null,
  createdAt: "2026-12-11T09:00:00Z", mergedAt: null, closedAt: null, headRefName: "fix/export",
  commits: { nodes: [{ commit: { statusCheckRollup: { state: "FAILURE" } } }] }, reviewThreads: { nodes: [] }, ...over,
});

// A fake Rex: `world` is the raw script result; captures maps block -> text.
function fakeRex(raw, captures = {}) {
  const calls = { world: 0, capture: [], input: [] };
  return {
    calls,
    stats: { processes: 0 },
    raw,
    async world() { calls.world++; this.stats.processes++; return normalizeWorld(this.raw); },
    async capture(block, lines) { calls.capture.push({ block, lines }); this.stats.processes++; return captures[block] ?? ""; },
    async say(session, block, text) { calls.input.push({ session, block, parts: [{ paste: text }, { key: "enter" }] }); },
    async keys(session, block, keys) { calls.input.push({ session, block, parts: keys.map((key) => ({ key })) }); },
    async focus(session, block, window) { calls.input.push({ session, block, focus: window }); },
  };
}

// A fake GitHub: answers each query alias from `prs` (url -> pr) and `branches` (branch -> url).
function fakeFetch({ prs = {}, branches = {} } = {}) {
  const calls = [];
  const fn = async (url, opts = {}) => {
    calls.push({ url, opts });
    const body = JSON.parse(opts.body);
    const data = {};
    for (const [k, v] of Object.entries(body.variables)) {
      const m = /^x(\d+)$/.exec(k);
      if (m) data[`p${m[1]}`] = { pullRequest: prs[`https://github.com/${body.variables[`o${m[1]}`]}/${body.variables[`n${m[1]}`]}/pull/${v}`] ?? null };
      const b = /^bb(\d+)$/.exec(k);
      if (b) data[`b${b[1]}`] = { pullRequests: { nodes: branches[v] ? [prs[branches[v]]] : [] } };
    }
    return new Response(JSON.stringify({ data }), { status: 200 });
  };
  fn.calls = calls;
  return fn;
}

function fakeExec() {
  const calls = [];
  const fn = async (cmd, args, opts) => {
    calls.push({ cmd, args, env: opts?.env });
    if (cmd === "gh") return { code: 0, stdout: "tok-123\n", stderr: "" };
    if (cmd === "git") return { code: 0, stdout: "git@github.com:acme/billing-api.git\n", stderr: "" };
    return { code: 1, stdout: "", stderr: "" };
  };
  fn.calls = calls;
  return fn;
}

async function repo(branch) {
  const root = await mkdtemp(join(tmpdir(), "rexorch-repo-"));
  await mkdir(join(root, ".git"));
  await writeFile(join(root, ".git", "HEAD"), `ref: refs/heads/${branch}\n`);
  return root;
}

async function setup({ blocks1 = [], blocks2 = [], captures = {}, prs = {}, branches = {}, env = {}, clock } = {}) {
  const dir = await mkdtemp(join(tmpdir(), "rexorch-"));
  const raw = { host: HOST, sessions: [{ id: S1, label: "billing", blocks: blocks1 }, { id: S2, label: "board", blocks: blocks2 }] };
  const rex = fakeRex(raw, captures);
  const fetch = fakeFetch({ prs, branches });
  const exec = fakeExec();
  const t = clock ?? { now: Date.parse("2026-12-11T12:00:00Z") };
  const engine = createEngine({ rex, fetch, exec, dir, now: () => t.now, env: { HOME: dir, ...env } });
  return { dir, rex, fetch, exec, engine, t };
}

test("normalizeWorld takes Lua's {} for an empty list and marks remote blocks", () => {
  const w = normalizeWorld({ host: HOST, sessions: [{ id: S1, label: "x", blocks: [blk("block:a", { records: {} }), blk("block:b", { host: "other" })] }, { id: S2, label: "y", blocks: {} }] });
  assert.equal(w.sessions[0].short, "111111");
  assert.deepEqual(w.sessions[0].blocks[0].records, []);
  assert.equal(w.sessions[0].blocks[0].local, true);
  assert.equal(w.sessions[0].blocks[1].local, false);
  assert.deepEqual(w.sessions[1].blocks, []);
  assert.equal(shortId("a1b2c3"), "a1b2c3");
  assert.ok(sameId("111111", S1) && !sameId("222222", S1));
});

test("agentOf: a status record with an app, or a known agent in the foreground", () => {
  assert.equal(agentOf(blk("b", { process: { name: "claude" }, records: [rec("blocked", "2026-12-11T10:00:00Z", { msg: "Allow edit?" })] })).state, "blocked");
  assert.deepEqual(agentOf(blk("b", { process: { name: "node", script: "/usr/lib/node_modules/@openai/codex/bin/codex.js" } })), { app: "codex", state: "idle", msg: null, updatedAt: null });
  // Records a program left behind once a shell is in the foreground again: no agent.
  assert.equal(agentOf(blk("b", { records: [rec("done")] })), null);
  assert.equal(agentOf(blk("b", { process: { name: "node" }, records: [rec("blocked", undefined, { app: BOARD_APP, effective_app: BOARD_APP })] })), null);
  // The record that asks wins over a newer working one.
  const a = agentOf(blk("b", { process: { name: "claude" }, records: [rec("working", "2026-12-11T11:00:00Z"), rec("blocked", "2026-12-11T10:00:00Z", { id: "x" })] }));
  assert.equal(a.state, "blocked");
  assert.equal(knownAgent({ name: "zsh", argv0: "-zsh" }), null);
});

test("nameOf: cleaned title, else a given label, else the app", () => {
  assert.equal(nameOf(blk("b", { title: "✳ Fix the billing export" }), { app: "claude-code" }), "Fix the billing export");
  assert.equal(nameOf(blk("b", { label: "octo" }), { app: "codex" }), "octo");
  assert.equal(nameOf(blk("b"), { app: "codex" }), "codex");
});

test("readBranch reads HEAD, through a worktree's .git file too", async () => {
  const root = await repo("fix/export");
  await mkdir(join(root, "sub"));
  assert.equal(await readBranch(join(root, "sub")), "fix/export");
  const wt = await mkdtemp(join(tmpdir(), "rexorch-wt-"));
  await mkdir(join(root, ".git", "worktrees", "w"), { recursive: true });
  await writeFile(join(root, ".git", "worktrees", "w", "HEAD"), "ref: refs/heads/feat/octo\n");
  await writeFile(join(wt, ".git"), `gitdir: ${join(root, ".git", "worktrees", "w")}\n`);
  assert.equal(await readBranch(wt), "feat/octo");
  await writeFile(join(root, ".git", "HEAD"), "0123abcd\n");
  assert.equal(await readBranch(root), "HEAD");
});

test("a PR an agent opened goes under it; the board's own session comes first", async () => {
  const cwd = await repo("fix/export");
  const text = "$ gh pr create --fill\nCreating pull request\n" + PR1 + "\nmentioned billing-api#470 too\n";
  const { engine, rex, fetch, exec, dir } = await setup({
    blocks1: [blk("block:agent1", { process: { name: "claude", cwd }, title: "✳ Fix the billing export", records: [rec("idle")] }), blk("block:shell1")],
    blocks2: [blk("block:board", { process: { name: "node", cwd: "/tmp" } })],
    captures: { "block:agent1": text },
    prs: { [PR1]: ghPr(PR1), [PR2]: ghPr(PR2, { isDraft: true, headRefName: "other" }) },
    branches: { "fix/export": PR1 },
    env: { REX_SESSION: S2, REX_BLOCK: "block:board", GITHUB_TOKEN: "env-token" },
  });
  await writeFile(join(dir, "settings.json"), JSON.stringify({ githubUser: "octo" }));
  const snap = await engine.tick();
  assert.deepEqual(snap.sessions.map((s) => s.id), ["222222", "111111"]);
  assert.equal(snap.sessions[0].groups.length, 0, "the board pane is no agent");
  const [g] = snap.sessions[1].groups;
  assert.equal(g.block, "block:agent1");
  assert.equal(g.name, "Fix the billing export");
  assert.equal(g.app, "claude-code");
  assert.equal(g.branch, "fix/export");
  assert.deepEqual(g.prs.map((p) => [p.number, p.column]).sort(), [[467, "needs"], [470, "review"]]);
  const p467 = g.prs.find((p) => p.number === 467);
  assert.equal(p467.reason, "CI failed");
  assert.equal(p467.repo, "billing-api");
  assert.equal(p467.owner, "acme");
  assert.equal(snap.needs, 1);
  assert.equal(engine.state().found[S1][PR1].creator, "block:agent1");
  // Every block is read once, the first time with the long window.
  assert.deepEqual(rex.calls.capture.map((c) => [c.block, c.lines]), [["block:agent1", 4000], ["block:shell1", 4000]]);
  // gh: without the environment's tokens, for the configured user; the token goes only to GitHub.
  const gh = exec.calls.find((c) => c.cmd === "gh");
  assert.deepEqual(gh.args, ["auth", "token", "--hostname", "github.com", "--user", "octo"]);
  assert.equal(gh.env.GITHUB_TOKEN, undefined);
  assert.ok(fetch.calls.every((c) => c.url === "https://api.github.com/graphql" && c.opts.headers.Authorization === "bearer tok-123"));
  assert.equal(exec.calls.filter((c) => c.cmd === "git").length, 1);
  // Written: state and snapshot, never the token.
  const files = await readdir(dir);
  assert.ok(files.includes("state.json") && files.includes("snapshot.json"));
  assert.ok(!(await readFile(join(dir, "state.json"), "utf8")).includes("tok-123"));
  assert.equal(JSON.parse(await readFile(join(dir, "snapshot.json"), "utf8")).needs, 1);
});

test("a quiet tick costs one rex call: no reads, no processes, no GitHub request", async () => {
  const cwd = await repo("main");
  const { engine, rex, fetch, exec, t } = await setup({
    blocks1: [blk("block:a", { process: { name: "claude", cwd }, records: [rec("idle")] })],
    captures: { "block:a": `READY ${PR1}\n` },
    prs: { [PR1]: ghPr(PR1, { commits: { nodes: [{ commit: { statusCheckRollup: { state: "SUCCESS" } } }] } }) },
  });
  await engine.tick();
  const before = { captures: rex.calls.capture.length, fetches: fetch.calls.length, execs: exec.calls.length };
  t.now += 60000;
  const snap = await engine.tick();
  assert.deepEqual({ captures: rex.calls.capture.length, fetches: fetch.calls.length, execs: exec.calls.length }, before);
  assert.equal(rex.calls.world, 2);
  assert.equal(snap.sessions[0].groups[0].prs[0].column, "ready");
  // Settled: GitHub again after five minutes.
  t.now += 300000;
  await engine.tick();
  assert.equal(fetch.calls.length, before.fetches + 1);
});

test("a working agent isn't read; it is when its turn ends", async () => {
  const { engine, rex, t } = await setup({
    blocks1: [blk("block:a", { process: { name: "codex" }, records: [rec("working", "2026-12-11T11:00:00Z", { app: "codex", effective_app: "codex" })] })],
    captures: { "block:a": "" },
  });
  await engine.tick();
  assert.equal(rex.calls.capture.length, 0);
  rex.raw.sessions[0].blocks[0].records = [rec("done", "2026-12-11T11:05:00Z", { app: "codex", effective_app: "codex" })];
  t.now += 5000;
  await engine.tick();
  assert.deepEqual(rex.calls.capture.map((c) => c.lines), [4000]);
  assert.equal(engine.state().sigs["block:a"], `${READ_VERSION}|idle|2026-12-11T11:05:00Z`);
  // Seen again unchanged, and as idle once the person looked at it: no read.
  rex.raw.sessions[0].blocks[0].records = [rec("idle", "2026-12-11T11:05:00Z", { app: "codex", effective_app: "codex" })];
  await engine.tick();
  assert.equal(rex.calls.capture.length, 1);
});

test("an agent that asks comes first, longest waiting first, with its message", async () => {
  const { engine } = await setup({
    blocks1: [
      blk("block:a", { process: { name: "claude" }, title: "alpha", records: [rec("idle")] }),
      blk("block:b", { process: { name: "claude" }, title: "beta", records: [rec("blocked", "2026-12-11T11:30:00Z", { msg: "Allow edit?" })] }),
      blk("block:c", { process: { name: "claude" }, title: "gamma", records: [rec("blocked", "2026-12-11T11:00:00Z")] }),
    ],
  });
  const snap = await engine.tick();
  const groups = snap.sessions[0].groups;
  assert.deepEqual(groups.map((g) => g.name), ["gamma", "beta", "alpha"]);
  assert.equal(groups[1].msg, "Allow edit?");
  assert.equal(groups[1].since, Date.parse("2026-12-11T11:30:00Z"));
  assert.equal(snap.asks, 2);
});

test("hidden PRs, rejected references, and an agent that ended keep their place", async () => {
  const bogus = "https://github.com/acme/billing-api/pull/999";
  const { engine, rex, dir, t } = await setup({
    blocks1: [blk("block:a", { process: { name: "claude" }, title: "builder", records: [rec("idle")] })],
    captures: { "block:a": `READY ${PR1}\nsee ${PR2}\nand ${bogus}\n` },
    prs: { [PR1]: ghPr(PR1), [PR2]: ghPr(PR2) },
  });
  await writeFile(join(dir, "hidden.json"), JSON.stringify({ "111111": [PR2] }));
  let snap = await engine.tick();
  assert.deepEqual(snap.sessions[0].groups[0].prs.map((p) => p.url), [PR1]);
  assert.deepEqual(snap.sessions[0].notes, { doneEarlier: 0, hidden: 1 });
  assert.ok(engine.state().rejected[bogus]);
  assert.equal(engine.state().found[S1][bogus], undefined);
  // The agent's block closes: its PR stays under its last name, ended.
  rex.raw.sessions[0].blocks = [];
  t.now += 1000;
  snap = await engine.tick();
  const [g] = snap.sessions[0].groups;
  assert.equal(g.name, "builder");
  assert.equal(g.state, "ended");
  assert.equal(g.ended, true);
  assert.equal(g.prs[0].url, PR1);
});

test("blocks on another host are shown but not read", async () => {
  const { engine, rex } = await setup({
    blocks1: [blk("block:r", { host: "elsewhere", process: { name: "claude", cwd: "/src" }, records: [rec("idle")] })],
    captures: { "block:r": `READY ${PR1}\n` },
  });
  const snap = await engine.tick();
  assert.equal(rex.calls.capture.length, 0);
  assert.equal(snap.sessions[0].local, false);
  assert.equal(snap.sessions[0].groups[0].branch, null);
});

test("readOnly engines write nothing", async () => {
  const dir = await mkdtemp(join(tmpdir(), "rexorch-"));
  const rex = fakeRex({ host: HOST, sessions: [{ id: S1, label: "x", blocks: [blk("block:a", { process: { name: "claude" }, records: [rec("idle")] })] }] }, { "block:a": "" });
  const engine = createEngine({ rex, dir, readOnly: true, fetch: fakeFetch(), exec: fakeExec(), env: {} });
  await engine.tick();
  assert.deepEqual(await readdir(dir), []);
});

test("a job log's redirect is followed without the token", async () => {
  const calls = [];
  const fetch = async (url, opts = {}) => {
    calls.push({ url, auth: opts.headers?.Authorization, redirect: opts.redirect });
    if (url.startsWith("https://api.github.com/")) return new Response(null, { status: 302, headers: { location: "https://logs.example-corp.net/job/1?sig=x" } });
    return new Response("##[error]boom", { status: 200 });
  };
  const engine = createEngine({ rex: fakeRex({ sessions: [] }), dir: await mkdtemp(join(tmpdir(), "rexorch-")), fetch, exec: fakeExec(), env: {} });
  const r = await engine.githubText("https://api.github.com/repos/acme/billing-api/actions/jobs/1/logs");
  assert.deepEqual(r, { status: 200, text: "##[error]boom" });
  assert.equal(calls[0].auth, "bearer tok-123");
  assert.equal(calls[0].redirect, "manual");
  assert.equal(calls[1].url, "https://logs.example-corp.net/job/1?sig=x");
  assert.equal(calls[1].auth, undefined);
});

test("rex.js presses keys one send-key each and pastes with block.event, never starting a server", async () => {
  const calls = [];
  const exec = async (bin, args, opts) => { calls.push({ bin, args, input: opts?.input }); return { code: 0, stdout: "true\n", stderr: "" }; };
  const rex = createRex({ bin: "/bin/rex", exec });
  await rex.keys(S1, "block:a", ["down", "enter"]);
  assert.deepEqual(calls.map((c) => c.args), [
    ["--autostart=false", "send-key", "-s", S1, "-b", "block:a", "down"],
    ["--autostart=false", "send-key", "-s", S1, "-b", "block:a", "enter"],
  ]);
  calls.length = 0;
  await rex.say(S1, "block:a", "fix it\nthen push");
  assert.deepEqual(calls[0].args.slice(0, 4), ["--autostart=false", "do", "-s", S1]);
  assert.match(calls[0].args.join(" "), /block\.event/);
  assert.deepEqual(JSON.parse(calls[0].input), { session: S1, block: "block:a", text: "fix it\nthen push" });
  assert.deepEqual(calls[1].args.slice(-1), ["enter"]);
  assert.equal(rex.stats.processes, 4);
  const failing = createRex({ bin: "/bin/rex", exec: async () => ({ code: 1, stdout: "", stderr: "Error: no such block\nmore" }) });
  await assert.rejects(failing.capture("block:x", 10), /no such block/);
});
