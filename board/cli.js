#!/usr/bin/env node
// One-shot commands for the Lua actions and the board's keys (RECIPE "cli.js"). Each prints JSON on
// stdout and exits 0, or prints { "error": "..." } and exits 1. GitHub is asked only by `ci` and
// `threads`; text and keys go to an agent only through `answer`, `say` and `send`, which the person
// starts by picking something.

import * as nodeFs from "node:fs/promises";
import { realpathSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { createRex, shortId } from "./rex.js";
import { createEngine, defaultDir, findBlock } from "./engine.js";
import { parsePr } from "./github.js";
import { failedChecks, failureExcerpt, ciMessage, threadsMessage, parseOptions, optionKeys, screenTail } from "./rounds.js";

const LOGS = 3; // job logs fetched per round; more failed checks are listed with their links
const STALE_MS = 60000;
const SCREEN_LINES = 80;

const CI_QUERY = `query($o:String!,$n:String!,$x:Int!){repository(owner:$o,name:$n){pullRequest(number:$x){
  commits(last:1){nodes{commit{oid statusCheckRollup{contexts(first:100){nodes{__typename
    ...on CheckRun{name conclusion detailsUrl databaseId}
    ...on StatusContext{context state targetUrl description}}}}}}}}}}`;

const THREADS_QUERY = `query($o:String!,$n:String!,$x:Int!){repository(owner:$o,name:$n){pullRequest(number:$x){
  reviewThreads(first:100){nodes{isResolved isOutdated path line originalLine
    comments(first:20){nodes{author{login} body url}}}}}}}`;

function prOf(url) {
  const p = parsePr(url);
  if (!p) throw new Error("Not a GitHub pull request link");
  return { ...p, repo: `${p.owner}/${p.name}`, variables: { o: p.owner, n: p.name, x: p.number } };
}

// The failed checks of the PR's latest commit, with the failing part of each job's log.
// gh: { githubQuery, githubText } (the engine's).
export async function ciRound(gh, url) {
  const p = prOf(url);
  const d = await gh.githubQuery({ query: CI_QUERY, variables: p.variables });
  const commit = d.repository?.pullRequest?.commits?.nodes?.[0]?.commit;
  if (!commit) throw new Error("GitHub has no such pull request");
  const checks = failedChecks(commit.statusCheckRollup?.contexts?.nodes);
  if (!checks.length) throw new Error("No check failed on the latest commit");
  for (const [i, c] of checks.entries()) {
    if (!c.job) { c.missing = c.description ? `${c.description}, not a GitHub Actions job` : "not a GitHub Actions job"; continue; }
    if (i >= LOGS) { c.missing = "not fetched, more checks failed"; continue; }
    // One log that can't be had doesn't stop the round: that check is sent with its link only.
    try {
      const r = await gh.githubText(`https://api.github.com/repos/${p.repo}/actions/jobs/${c.job}/logs`);
      if (r.status === 200) c.excerpt = failureExcerpt(r.text);
      else c.missing = r.status === 410 ? "GitHub no longer keeps this log" : `GitHub answered ${r.status}`;
    } catch (e) {
      c.missing = String(e?.message ?? e).slice(0, 120);
    }
  }
  return ciMessage({ url, number: p.number, repo: p.repo, sha: commit.oid, checks });
}

// The PR's unresolved review threads.
export async function threadsRound(gh, url) {
  const p = prOf(url);
  const d = await gh.githubQuery({ query: THREADS_QUERY, variables: p.variables });
  const threads = d.repository?.pullRequest?.reviewThreads?.nodes;
  if (!threads) throw new Error("GitHub has no such pull request");
  if (!threads.some((t) => !t.isResolved)) throw new Error("No unresolved review threads");
  return threadsMessage({ url, number: p.number, repo: p.repo, threads });
}

// Who could get a round for a PR: the agent it's under first, then the other live agents of its
// session; every live agent when no session has it.
export function recipients(snapshot, url) {
  const live = (g) => g.block && !g.ended;
  const to = (g) => ({ block: g.block, name: g.name, app: g.app });
  const sessions = snapshot?.sessions ?? [];
  const home = sessions.find((s) => s.groups.some((g) => g.prs.some((p) => p.url === url)));
  if (!home) return sessions.flatMap((s) => s.groups.filter(live).map(to));
  const owner = home.groups.find((g) => g.prs.some((p) => p.url === url));
  // `owner` marks the PR's own agent, only while it runs: the prompt preselects nobody else.
  return [owner, ...home.groups.filter((g) => g !== owner)].filter(live).map((g) => (g === owner ? { ...to(g), owner: true } : to(g)));
}

const USAGE = "Usage: cli.js snapshot | question <block> | answer <block> <n> | say <block> <text> | ci <url> | threads <url> | send <block> <file> | hide <session> <url> | unhide <session> | focus <block>";

// deps: rex (rex.js adapter), fs, dir, makeEngine (readOnly engine), now. Returns the JSON to print.
export async function run(argv, deps = {}) {
  const fs = deps.fs ?? nodeFs;
  const dir = deps.dir ?? defaultDir();
  const rex = deps.rex ?? createRex();
  const now = deps.now ?? Date.now;
  const makeEngine = deps.makeEngine ?? (() => createEngine({ rex, fs, dir, now, readOnly: true }));
  const readJson = async (p) => { try { return JSON.parse(await fs.readFile(p, "utf8")); } catch { return null; } };
  const need = (v, what) => { if (v === undefined || v === "") throw new Error(`Missing ${what}. ${USAGE}`); return v; };

  // The latest snapshot the board wrote, or a fresh one when it's older than a minute.
  async function snapshot() {
    const s = await readJson(join(dir, "snapshot.json"));
    if (s?.at && now() - s.at < STALE_MS) return s;
    return makeEngine().tick({ force: true });
  }
  async function block(id) {
    const f = findBlock(await rex.world(), need(id, "block"));
    if (!f) throw new Error(`No block ${id}`);
    if (!f.block.terminal) throw new Error(`${f.name} is not a terminal`);
    return f;
  }
  async function screen(f) {
    const text = await rex.capture(f.block.id, SCREEN_LINES);
    return { screen: screenTail(text), options: parseOptions(screenTail(text, 40)) };
  }
  async function editHidden(edit) {
    const path = join(dir, "hidden.json");
    const h = (await readJson(path)) ?? {};
    edit(h);
    await fs.mkdir(dir, { recursive: true });
    await fs.writeFile(path, JSON.stringify(h));
    return h;
  }

  const [cmd, ...args] = argv;
  switch (cmd) {
    case "snapshot":
      return snapshot();
    case "question": {
      const f = await block(args[0]);
      return { block: f.block.id, session: f.session.id, name: f.name, app: f.agent?.app ?? null, msg: f.agent?.msg ?? null, ...(await screen(f)) };
    }
    case "answer": {
      const f = await block(args[0]);
      const n = Number(need(args[1], "choice"));
      const { options } = await screen(f);
      if (!options.length) throw new Error(`${f.name} shows no choices`);
      const keys = optionKeys(options, n);
      if (!keys) throw new Error(`${f.name} has no choice ${n}`);
      await rex.keys(f.session.id, f.block.id, keys);
      return { block: f.block.id, name: f.name, choice: options.find((o) => o.n === n).label, keys };
    }
    case "say": {
      const f = await block(args[0]);
      const text = need(args.slice(1).join(" "), "text");
      await rex.say(f.session.id, f.block.id, text);
      return { block: f.block.id, name: f.name, sent: text.length };
    }
    case "send": {
      const f = await block(args[0]);
      const text = await fs.readFile(need(args[1], "file"), "utf8");
      if (!text.trim()) throw new Error("Nothing to send");
      // A round typed into an agent that's asking something would answer its question.
      if (f.agent?.state === "blocked" && !args.includes("--force")) throw new Error(`${f.name} is asking something: answer it first`);
      await rex.say(f.session.id, f.block.id, text.replace(/\s+$/, ""));
      return { block: f.block.id, name: f.name, sent: text.length };
    }
    case "ci":
    case "threads": {
      const url = need(args[0], "url");
      const engine = makeEngine();
      const text = await (cmd === "ci" ? ciRound : threadsRound)(engine, url);
      return { text, to: recipients(await snapshot(), url) };
    }
    case "hide": {
      const sid = shortId(need(args[0], "session")), url = need(args[1], "url");
      await editHidden((h) => { h[sid] = [...new Set([...(h[sid] ?? []), url])]; });
      return { hidden: url, session: sid };
    }
    case "unhide": {
      const sid = shortId(need(args[0], "session"));
      await editHidden((h) => { delete h[sid]; for (const k of Object.keys(h)) if (shortId(k) === sid) delete h[k]; });
      return { unhidden: sid };
    }
    case "focus": {
      const f = await block(args[0]);
      await rex.focus(f.session.id, f.block.id, f.block.window);
      return { block: f.block.id, session: f.session.id, name: f.name };
    }
    default:
      throw new Error(cmd ? `Unknown command ${cmd}. ${USAGE}` : USAGE);
  }
}

// Run as a program (also through a symlink, which node resolves for import.meta.url).
const main = (() => { try { return pathToFileURL(realpathSync(process.argv[1])).href; } catch { return null; } })();
if (import.meta.url === main) {
  run(process.argv.slice(2)).then(
    (out) => { process.stdout.write(`${JSON.stringify(out)}\n`); },
    (e) => { process.stdout.write(`${JSON.stringify({ error: String(e?.message ?? e) })}\n`); process.exitCode = 1; },
  );
}
