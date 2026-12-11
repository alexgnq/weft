// The board's data: which agents each Rex session has, which PRs they produced, and where each PR
// stands. tick() looks at Rex and GitHub and makes the snapshot (RECIPE "Snapshot") that the view,
// cli.js and the Lua actions read.
//
// A session's PRs are the ones its terminals produced: links any of its terminals printed (an agent's
// READY <url>), live or finished, and the PR of each agent's branch.
//
// Cheap by design:
//   - Rex is one `rex do` a tick (rex.js world()): sessions, blocks, processes, titles, status records
//   - a terminal is captured only when its program status changed and it isn't working, which is when
//     an agent has printed a link; never on a timer
//   - GitHub is one HTTPS request for everything (GraphQL, an alias per PR and branch), every 30 s
//     while CI runs or an agent works on a PR, every 5 min otherwise, never with nothing open
//   - merged and closed PRs are stored and never asked for again; references to PRs that don't exist
//     are dropped for a week
//   - branches come from the repo's HEAD file (no process); `git remote get-url origin` runs once per
//     folder, `gh auth token` once; the token stays in memory

import * as nodeFs from "node:fs/promises";
import { execFile } from "node:child_process";
import { homedir } from "node:os";
import { join, dirname, resolve, basename } from "node:path";
import { prRefs, createdLinks } from "./urls.js";
import { API, buildQuery, readResult, parseRemote } from "./github.js";
import { groupsOf, namedBy, clean, workBranch, pending, checksOf, openThreads } from "./model.js";
import { sameId } from "./rex.js";

const ACTIVE_MS = 30000;
const SETTLED_MS = 300000;
const TOKEN_RETRY_MS = 300000;
const BRANCH_MS = 10000; // a folder's branch is looked up again after this
const KEEP_MS = 14 * 86400000;
const REJECTED_MS = 7 * 86400000; // a reference that isn't a PR is not asked about again for a week
// Part of the signature each terminal was last read at: raise it when reading finds more (a new kind
// of reference, a wider window), and every terminal is read once more.
export const READ_VERSION = 1;
export const FIRST_LINES = 4000; // lines of scrollback read the first time
export const LATER_LINES = 400;  // lines read after that
const BATCH = 40;

// The app name the board pane reports its own status records under: never an agent.
export const BOARD_APP = "rex-orchestrator";
export const AGENTS = new Set(["claude", "codex", "copilot", "opencode", "pi", "gemini", "aider"]);
const SHELLS = new Set(["zsh", "bash", "fish", "sh", "dash", "ksh", "tcsh", "nu", "pwsh", "xonsh", "elvish", "login"]);
const RANK = { blocked: 4, error: 3, working: 2, done: 1, idle: 0 };

export const defaultDir = (env = process.env) => join(env.HOME || homedir(), ".config", "rex", "orchestrator");

const prog = (s) => basename(String(s ?? "")).replace(/^-/, "").replace(/\.(m?js|cjs|py)$/, "").toLowerCase();

// A known agent running in the foreground ("claude", or node running codex's script), else null.
export function knownAgent(proc) {
  for (const n of [proc?.script, proc?.argv0, proc?.name].map(prog)) if (AGENTS.has(n)) return n;
  return null;
}

// What the program in a block reports: { app, state, msg, updatedAt } or null when it's no agent.
// An agent is a block with a status record that names an app, or a known agent in the foreground.
// Records left behind by a program that exited (a shell is in the foreground again) don't count.
export function agentOf(block) {
  const known = knownAgent(block.process);
  const shell = !known && SHELLS.has(prog(block.process?.name));
  const records = shell ? [] : (block.records ?? []).filter((r) => (r.effective_app ?? r.app) && (r.effective_app ?? r.app) !== BOARD_APP);
  if (!records.length) return known ? { app: known, state: "idle", msg: null, updatedAt: null } : null;
  // The record that matters most: one that asks, then one that failed, then one that works.
  const r = [...records].sort((a, b) => (RANK[b.state] ?? 0) - (RANK[a.state] ?? 0) || String(b.updated_at).localeCompare(String(a.updated_at)))[0];
  return { app: r.effective_app ?? r.app, state: r.state in RANK ? r.state : "idle", msg: r.msg ?? null, updatedAt: r.updated_at ?? null };
}

// An agent's name: its cleaned title, else its block's label (not Rex's default "shell"), else its app.
export function nameOf(block, agent) {
  const label = block.label && block.label !== "shell" ? block.label : "";
  return clean(block.title) || label || agent?.app || block.process?.cwd?.split("/").filter(Boolean).pop() || block.id;
}

// A block by full id or suffix in a world, with what the board knows of it.
export function findBlock(world, id) {
  for (const s of world.sessions) for (const b of s.blocks) {
    if (!sameId(id, b.id)) continue;
    const agent = agentOf(b);
    return { session: s, block: b, agent, name: nameOf(b, agent) };
  }
  return null;
}

function defaultExec(cmd, args, { env, timeout = 15000 } = {}) {
  return new Promise((done) => {
    execFile(cmd, args, { env, timeout, encoding: "utf8" }, (err, stdout, stderr) =>
      done({ code: err ? (typeof err.code === "number" ? err.code : 1) : 0, stdout: stdout ?? "", stderr: stderr ?? "" }));
  });
}

// The branch a folder's checkout is on, from its HEAD file: "HEAD" when detached, null outside a repo.
export async function readBranch(cwd, fs = nodeFs) {
  for (let dir = resolve(cwd); ; dir = dirname(dir)) {
    const dotgit = join(dir, ".git");
    let gitdir = null;
    try {
      const st = await fs.stat(dotgit);
      if (st.isDirectory()) gitdir = dotgit;
      else {
        const m = /^gitdir:\s*(.+)$/m.exec(await fs.readFile(dotgit, "utf8"));
        if (m) gitdir = resolve(dir, m[1].trim());
      }
    } catch {}
    if (gitdir) {
      try {
        const head = (await fs.readFile(join(gitdir, "HEAD"), "utf8")).trim();
        const m = /^ref:\s*refs\/heads\/(.+)$/.exec(head);
        return m ? m[1] : "HEAD";
      } catch { return null; }
    }
    if (dirname(dir) === dir) return null;
  }
}

// deps: rex (rex.js adapter, or a fake), now, fs, exec (for git and gh), fetch, dir, env, readOnly
// (true for one-shot cli runs: never writes state.json or snapshot.json).
export function createEngine({
  rex, now = Date.now, fs = nodeFs, exec = defaultExec, fetch = globalThis.fetch,
  env = process.env, dir = defaultDir(env), readOnly = false,
} = {}) {
  const paths = {
    state: join(dir, "state.json"), hidden: join(dir, "hidden.json"),
    snapshot: join(dir, "snapshot.json"), settings: join(dir, "settings.json"),
  };
  const E = {
    loaded: false,
    busy: null,
    // Saved: found PRs per session, merged/closed PRs (final), rejected references, git remotes per
    // folder, agents' last names, the signature each terminal was last read at, folds, scope.
    state: { found: {}, closed: {}, rejected: {}, remotes: {}, names: {}, sigs: {}, folded: [], scope: "all" },
    info: {},       // open PRs this run: url -> pr
    branchPr: {},   // "cwd\nbranch" -> url | null
    branches: new Map(), // cwd -> { at, branch }
    since: new Map(),    // block -> { state, since }: when its state last changed
    token: null,
    tokenFailedAt: -Infinity,
    nextGithub: 0,
    error: null,
    dirty: false,
    live: new Set(),
    sessionIds: new Set(),
    snapshot: null,
    written: null,
    stats: { since: now(), processes: 0, requests: 0, reads: 0 },
  };
  const processes = () => E.stats.processes + (rex?.stats?.processes ?? 0);
  const infoOf = (url) => E.state.closed[url] ?? E.info[url];

  async function readJson(path) {
    try { return JSON.parse(await fs.readFile(path, "utf8")); } catch { return null; }
  }
  async function writeJson(path, value) {
    await fs.mkdir(dir, { recursive: true });
    const tmp = `${path}.${process.pid}.tmp`;
    await fs.writeFile(tmp, JSON.stringify(value));
    await fs.rename(tmp, path);
  }

  async function load() {
    const s = await readJson(paths.state);
    if (s && typeof s === "object") for (const k of Object.keys(E.state)) if (s[k] && typeof s[k] === typeof E.state[k]) E.state[k] = s[k];
    E.loaded = true;
  }

  async function save() {
    if (!E.dirty || readOnly) return;
    E.dirty = false;
    const t = now();
    for (const b of Object.keys(E.state.sigs)) if (!E.live.has(b)) delete E.state.sigs[b];
    for (const [u, at] of Object.entries(E.state.rejected)) if (t - at > REJECTED_MS) delete E.state.rejected[u];
    // Names are kept for agents that named a PR, so an ended agent's group keeps its name.
    const named = new Set(Object.values(E.state.found).flatMap((urls) => Object.values(urls).flatMap((e) => [...Object.keys(namedBy(e)), e.creator].filter(Boolean))));
    for (const b of Object.keys(E.state.names)) if (!E.live.has(b) && !named.has(b)) delete E.state.names[b];
    for (const [sid, urls] of Object.entries(E.state.found)) {
      if (E.sessionIds.has(sid) || !Object.values(urls).every((u) => t - u.at > KEEP_MS)) continue;
      for (const u of Object.keys(urls)) delete E.state.closed[u];
      delete E.state.found[sid];
    }
    await writeJson(paths.state, { ...E.state, stats: { ...E.stats, processes: processes() } });
  }

  // A PR a terminal named (by: its block), or one found on an agent's branch (viaBranch).
  function remember(session, url, by, viaBranch = false) {
    if (E.state.rejected[url]) return false;
    const s = (E.state.found[session] ??= {});
    const e = s[url];
    if (!e) {
      s[url] = viaBranch ? { at: now(), seen: {}, branch: by } : { at: now(), seen: { [by]: now() } };
      E.dirty = true;
      return true;
    }
    if (!viaBranch && !namedBy(e)[by]) {
      e.seen = { ...namedBy(e), [by]: now() };
      E.dirty = true;
    }
    return false;
  }

  // A link or reference GitHub has no PR for: forget it everywhere, and don't ask again for a while.
  function forget(url) {
    for (const urls of Object.values(E.state.found)) delete urls[url];
    E.state.rejected[url] = now();
    E.dirty = true;
    delete E.info[url];
  }

  async function branchOf(cwd) {
    const c = E.branches.get(cwd);
    if (c && now() - c.at < BRANCH_MS) return c.branch;
    const branch = await readBranch(cwd, fs).catch(() => null);
    E.branches.set(cwd, { at: now(), branch });
    return branch;
  }

  async function token() {
    if (E.token) return E.token;
    if (now() - E.tokenFailedAt < TOKEN_RETRY_MS) return null;
    const user = (await readJson(paths.settings))?.githubUser;
    // A stray GITHUB_TOKEN or GH_TOKEN would pick another identity: ask gh's own store.
    const { GITHUB_TOKEN, GH_TOKEN, ...rest } = env;
    const r = await exec("gh", ["auth", "token", "--hostname", "github.com", ...(user ? ["--user", user] : [])], { env: rest, timeout: 15000 }).catch(() => null);
    E.stats.processes++;
    E.token = r?.code === 0 ? r.stdout.trim() || null : null;
    if (!E.token) {
      E.tokenFailedAt = now();
      E.error = user ? `gh has no token for ${user}. Run: gh auth login` : "gh has no GitHub token. Run: gh auth login";
    }
    return E.token;
  }

  const HEADERS = (t) => ({ Authorization: `bearer ${t}`, "User-Agent": "rex-orchestrator" });

  // One GraphQL query for an action: its data, or an Error saying why not.
  async function githubQuery(body) {
    const t = await token();
    if (!t) throw new Error(E.error ?? "No GitHub token");
    const res = await fetch(API, { method: "POST", headers: { ...HEADERS(t), "Content-Type": "application/json" }, body: JSON.stringify(body) });
    E.stats.requests++;
    if (res.status === 401) { E.token = null; throw new Error("GitHub refused the token. Run: gh auth login"); }
    const json = await res.json();
    if (!json?.data) throw new Error(String(json?.message ?? json?.errors?.[0]?.message ?? `GitHub answered ${res.status}`));
    return json.data;
  }

  // A text download from GitHub's REST API (a job log): { status, text }. GitHub answers a log with a
  // redirect to short-lived signed storage on another host. The redirect isn't followed with the
  // token: the signed link needs none, so it's fetched on its own, as a browser would.
  async function githubText(url) {
    const t = await token();
    if (!t) throw new Error(E.error ?? "No GitHub token");
    let res = await fetch(url, { headers: HEADERS(t), redirect: "manual" });
    E.stats.requests++;
    if (res.status >= 300 && res.status < 400) {
      const to = res.headers.get("location");
      if (!to || !/^https:\/\//.test(new URL(to, url).href)) throw new Error("GitHub's log link couldn't be followed");
      res = await fetch(new URL(to, url).href, { headers: { "User-Agent": "rex-orchestrator" }, redirect: "follow" });
      E.stats.requests++;
    }
    return { status: res.status, text: res.status === 200 ? await res.text() : "" };
  }

  // Asks GitHub about urls and branches, one request per batch.
  async function ask(urls, branches) {
    if (!urls.length && !branches.length) return;
    const t = await token();
    if (!t) return;
    for (let i = 0; i < Math.max(urls.length, branches.length); i += BATCH) {
      const u = urls.slice(i, i + BATCH), b = branches.slice(i, i + BATCH);
      const q = buildQuery(u, b);
      if (!q) continue;
      let res, json;
      try {
        res = await fetch(API, { method: "POST", headers: { ...HEADERS(t), "Content-Type": "application/json" }, body: JSON.stringify(q) });
        E.stats.requests++;
        json = await res.json();
      } catch (e) {
        E.error = `GitHub unreachable: ${String(e?.message ?? e).slice(0, 120)}`;
        return;
      }
      if (res.status === 401) { E.token = null; E.error = "GitHub refused the token. Run: gh auth login"; return; }
      if (!json?.data) { E.error = String(json?.message ?? json?.errors?.[0]?.message ?? `GitHub answered ${res.status}`).slice(0, 160); return; }
      E.error = null;
      const r = readResult(json, u, b);
      for (const [url, pr] of Object.entries(r.info)) {
        if (!pr) forget(url);
        else if (pr.state !== "OPEN") { E.state.closed[url] = pr; delete E.info[url]; E.dirty = true; }
        else E.info[url] = pr;
      }
      for (const item of b) {
        E.branchPr[item.key] = r.branchPr[item.key];
        if (r.branchPr[item.key]) remember(item.session, r.branchPr[item.key], item.terminal, true);
      }
    }
  }

  const hiddenOf = (hidden, s) => new Set([...(hidden[s.short] ?? []), ...(hidden[s.id] ?? [])]);
  const followed = (hidden, sessions) => [...new Set(Object.entries(E.state.found).flatMap(([sid, urls]) => {
    const s = sessions.find((x) => x.id === sid);
    const h = s ? hiddenOf(hidden, s) : new Set();
    return Object.keys(urls).filter((u) => !h.has(u));
  }))];

  // Every block of a session as a pane for model.js groupsOf.
  async function panesOf(session) {
    const out = [];
    for (const b of session.blocks) {
      if (!b.terminal || b.id === env.REX_BLOCK) continue;
      const agent = agentOf(b);
      const cwd = b.process?.cwd ?? null;
      const state = agent?.state ?? "";
      const at = Date.parse(agent?.updatedAt ?? "") || now();
      const prev = E.since.get(b.id);
      if (!prev || prev.state !== state) E.since.set(b.id, { state, since: at });
      // A finished agent that's looked at goes from done to idle: that's no reason to read it again.
      const word = state === "done" ? "idle" : state;
      out.push({
        terminal: b.id, block: b, local: b.local, status: state, app: agent?.app ?? null, msg: agent?.msg ?? null,
        since: agent ? E.since.get(b.id).since : null, cwd, title: b.title,
        name: agent ? nameOf(b, agent) : null, program: agent?.app ?? null,
        branch: agent && b.local && cwd ? await branchOf(cwd) : null,
        sig: `${READ_VERSION}|${word}|${agent?.updatedAt ?? ""}`,
      });
    }
    return out;
  }

  function rememberNames(panes) {
    for (const p of panes) {
      if (!p.status) continue;
      const next = { name: p.name, program: p.app };
      if (JSON.stringify(E.state.names[p.terminal]) === JSON.stringify(next)) continue;
      E.state.names[p.terminal] = next;
      E.dirty = true;
    }
  }

  const ownersOf = (panes) => [...new Set(panes.map((p) => (p.cwd ? E.state.remotes[p.cwd] : null)).filter(Boolean).map((r) => r.split("/")[0]))];

  function branchItems(bySession) {
    const out = [];
    for (const [sid, panes] of bySession) for (const p of panes) {
      const repo = p.status && p.local && p.cwd && workBranch(p.branch) ? E.state.remotes[p.cwd] : null;
      if (repo) out.push({ key: `${p.cwd}\n${p.branch}`, repo, branch: p.branch, session: sid, terminal: p.terminal });
    }
    return out;
  }

  function build(world, bySession, hidden) {
    // The board's own session: the one holding its block (REX_SESSION goes stale when a window moves).
    const own = world.sessions.find((s) => env.REX_BLOCK && s.blocks.some((b) => b.id === env.REX_BLOCK))
      ?? world.sessions.find((s) => sameId(env.REX_SESSION, s.id));
    const sessions = [...world.sessions].sort((a, b) => Number(b === own) - Number(a === own));
    let needs = 0, asks = 0;
    const out = sessions.map((s) => {
      const panes = bySession.get(s.id) ?? [];
      const h = hiddenOf(hidden, s);
      const entries = Object.entries(E.state.found[s.id] ?? {});
      const prs = entries.filter(([u]) => !h.has(u) && infoOf(u)).map(([u, entry]) => ({ url: u, pr: infoOf(u), entry }));
      const { groups, older } = groupsOf({ panes, prs, branchPr: E.branchPr, names: E.state.names, now: now() });
      return {
        id: s.short, sessionId: s.id, label: s.label,
        local: s.blocks.every((b) => b.local),
        folded: E.state.folded.includes(s.id),
        notes: { doneEarlier: older, hidden: entries.filter(([u]) => h.has(u)).length },
        groups: groups.map((g) => {
          const a = g.agent;
          if (a?.status === "blocked") asks++;
          return {
            key: g.id, block: g.terminal, name: g.name,
            app: a?.app ?? g.program ?? null,
            state: g.ended ? "ended" : a?.status || "idle",
            msg: a?.msg ?? null, since: a?.since ?? null, ended: g.ended,
            cwd: a?.cwd ?? null, branch: a?.branch ?? null,
            prs: g.prs.map((c) => {
              if (c.column === "needs") needs++;
              const [, , , owner, repo] = c.url.split("/");
              return {
                url: c.url, repo, owner, number: c.pr.number, title: c.pr.title ?? "", branch: c.pr.headRefName ?? null,
                column: c.column, reason: c.reason ?? null, checks: checksOf(c.pr), threads: openThreads(c.pr),
                review: c.pr.reviewDecision ?? null, draft: Boolean(c.pr.isDraft), state: c.pr.state,
                createdAt: c.pr.createdAt ?? null, mergedAt: c.pr.mergedAt ?? null, closedAt: c.pr.closedAt ?? null,
                fixer: c.fixer ? { block: c.fixer.terminal, app: c.fixer.app, state: c.fixer.status } : null,
              };
            }),
          };
        }),
      };
    });
    return {
      at: now(), needs, asks, self: own?.short ?? null, scope: E.state.scope, error: E.error,
      stats: { since: E.stats.since, processes: processes(), requests: E.stats.requests, reads: E.stats.reads },
      sessions: out,
    };
  }

  async function step(force) {
    if (!E.loaded) await load();
    const hidden = (await readJson(paths.hidden)) ?? {};
    const world = await rex.world();
    E.live = new Set(world.sessions.flatMap((s) => s.blocks.map((b) => b.id)));
    E.sessionIds = new Set(world.sessions.map((s) => s.id));
    const bySession = new Map();
    for (const s of world.sessions) bySession.set(s.id, await panesOf(s));
    const all = [...bySession.values()].flat();
    rememberNames(all);

    // Remotes first: they tell which owner a short "repo#12" belongs to.
    const cwds = [...new Set(all.filter((p) => p.status && p.local && p.cwd && !(p.cwd in E.state.remotes)).map((p) => p.cwd))];
    for (const cwd of cwds) {
      const r = await exec("git", ["-C", cwd, "remote", "get-url", "origin"], { env, timeout: 10000 }).catch(() => null);
      E.stats.processes++;
      E.state.remotes[cwd] = r?.code === 0 ? parseRemote(r.stdout) ?? "" : "";
      E.dirty = true;
    }

    // Read a terminal when its program's status changed and it isn't working.
    const reads = [...bySession].flatMap(([sid, panes]) => panes.filter((p) => p.local && p.status !== "working" && E.state.sigs[p.terminal] !== p.sig).map((p) => ({ sid, p, panes })));
    for (const { sid, p, panes } of reads) {
      const first = !(p.terminal in E.state.sigs);
      E.state.sigs[p.terminal] = p.sig;
      E.dirty = true;
      let text;
      try { text = await rex.capture(p.terminal, first ? FIRST_LINES : LATER_LINES); } catch { continue; }
      E.stats.reads++;
      for (const url of prRefs(text, ownersOf(panes))) remember(sid, url, p.terminal);
      // The terminal that ran `gh pr create` for a PR created it: that decides whose it is.
      for (const url of createdLinks(text)) {
        const e = E.state.found[sid]?.[url];
        if (e && !e.creator) { e.creator = p.terminal; E.dirty = true; }
      }
    }

    const items = branchItems(bySession);
    const due = force || now() >= E.nextGithub || reads.length > 0;
    if (due) {
      await ask(followed(hidden, world.sessions).filter((u) => !E.state.closed[u]), items);
      const open = followed(hidden, world.sessions).map(infoOf).filter((p) => p?.state === "OPEN");
      const working = new Set(all.filter((p) => p.status === "working").map((p) => p.terminal));
      const active = open.some(pending) || items.some((b) => working.has(b.terminal) && E.branchPr[b.key]);
      // Nothing open and no branch to watch: wait for a terminal to print a link.
      E.nextGithub = active ? now() + ACTIVE_MS : open.length || items.length ? now() + SETTLED_MS : Infinity;
    } else {
      await ask(followed(hidden, world.sessions).filter((u) => infoOf(u) === undefined), items.filter((b) => !(b.key in E.branchPr)));
    }
    await save();

    E.snapshot = build(world, bySession, hidden);
    // Written when something besides the time and the counters changed.
    const key = JSON.stringify({ ...E.snapshot, at: 0, stats: 0 });
    if (!readOnly && key !== E.written) {
      await writeJson(paths.snapshot, E.snapshot);
      E.written = key;
    }
    return E.snapshot;
  }

  return {
    paths,
    // Looks at Rex (and GitHub when due) and returns the new snapshot. Calls while one runs share it.
    tick({ force = false } = {}) {
      E.busy ??= step(force).finally(() => { E.busy = null; });
      return E.busy;
    },
    snapshot: () => E.snapshot,
    githubQuery,
    githubText,
    // Folds a session in the board (by full or short id), or opens it again.
    async toggleFold(session) {
      if (!E.loaded) await load();
      const id = [...E.sessionIds].find((s) => sameId(session, s)) ?? session;
      const f = new Set(E.state.folded);
      f.has(id) ? f.delete(id) : f.add(id);
      E.state.folded = [...f];
      E.dirty = true;
      await save();
    },
    // The kanban shows every session ("all") or only the board's own ("session").
    async setScope(scope) {
      if (!E.loaded) await load();
      E.state.scope = scope === "session" ? "session" : "all";
      E.dirty = true;
      await save();
    },
    // Asks GitHub on the next tick, whatever the timer says.
    refresh() { E.nextGithub = 0; },
    state: () => E.state,
  };
}


