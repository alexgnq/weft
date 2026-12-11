// The board's groups and columns, worked out from Herdr's panes and GitHub's PRs. Pure (no Herdr
// calls), so tests run it under plain node.
//
// A space is a session. In it, every agent is a group, and each PR goes under the agent that created
// it: the terminal that ran `gh pr create` for it, else the agent in its own worktree on the PR's
// branch, else the agent that first printed or named it.

export const BASE = new Set(["main", "master", "trunk", "develop"]);
export const DAY = 86400000;

export const COLUMNS = [
  { id: "needs", label: "Needs you" },
  { id: "review", label: "In review" },
  { id: "ready", label: "Ready" },
  { id: "done", label: "Merged" },
];
// The side list shows what needs you first.
export const LIST_ORDER = ["needs", "ready", "review", "done"];

export const checksOf = (pr) => pr?.commits?.nodes?.[0]?.commit?.statusCheckRollup?.state ?? null;
export const openThreads = (pr) => (pr?.reviewThreads?.nodes ?? []).filter((n) => !n.isResolved).length;
export const failing = (pr) => ["FAILURE", "ERROR"].includes(checksOf(pr));
export const pending = (pr) => ["PENDING", "EXPECTED"].includes(checksOf(pr));
export const workBranch = (b) => Boolean(b) && !BASE.has(b);

// Drops an agent's status glyph or spinner before its title ("⠋ Fixing", "[ ! ] Codex").
export const clean = (s) => (s ?? "").replace(/^(?:\[ [!.] \] |[^\p{L}\p{N}\p{Ps}\p{Pi}~/])+/u, "").trim();
// A pane's name: the one it was given, else its title, else (a shell whose title is just its address) its folder.
export function agentName(p) {
  const title = clean(p.title);
  return p.name || (title && title !== p.terminal ? title : null) || p.cwd?.split("/").filter(Boolean).pop() || p.program?.name || p.terminal;
}

// Where a PR stands, and why when it needs you. `fixer`: an agent working on its branch.
//   needs:  CI failed on a PR that isn't a draft, and no agent is working on it
//   review: a draft, CI running, open threads, changes requested, an approval the repo requires,
//           or an agent working on its branch
//   ready:  CI green (or none), nothing unresolved, approved or no approval required: it can be merged
//   done:   merged or closed
export function columnOf(pr, fixer = null) {
  if (pr.state !== "OPEN") return { column: "done" };
  if (fixer?.status === "working" || pr.isDraft) return { column: "review" };
  if (failing(pr)) return { column: "needs", reason: "CI failed" };
  if (pending(pr) || openThreads(pr) || ["CHANGES_REQUESTED", "REVIEW_REQUIRED"].includes(pr.reviewDecision)) return { column: "review" };
  return { column: "ready" };
}

// The Dock badge after a count: always set the first time (prev undefined: what an earlier run of the
// board left there is unknown), then only when it changes.
export function nextBadge(prev, needs) {
  const value = needs > 0 ? String(needs) : null;
  return { value, set: prev === undefined || prev !== value };
}

// The terminals that named a PR: { terminal: when }. Older saved entries have only `by`.
export const namedBy = (entry) => entry?.seen ?? (entry?.by && !entry.branch ? { [entry.by]: entry.at ?? 0 } : {});

// One space's groups.
//   panes:    the space's terminal panes: { pane, terminal, status, branch, cwd, name, title, program }
//   prs:      [{ url, pr, entry }] visible PRs (pr non-null);
//             entry: { seen: { terminal: at }, creator?: terminal that opened it, branch? }
//   branchPr: { "cwd\nbranch": url | null }
//   parents:  { terminal: parent terminal }: a helper an agent started counts as that agent
//   names:    { terminal: { name, program } } remembered for agents that have ended
// -> { groups: [{ id, terminal, agent, name, program, ended, prs: [{ url, pr, column, reason, fixer }] }], older }
//    A group per agent pane (prs may be empty), per ended agent that still has PRs, and "other" for
//    PRs no agent can be told to have created (found only by a branch in a folder agents share).
export function groupsOf({ panes, prs, branchPr = {}, parents = {}, names = {}, now = Date.now() }) {
  const live = new Map(panes.filter((p) => p.terminal).map((p) => [p.terminal, p]));
  const root = (t) => {
    const seen = new Set();
    while (parents[t] && !seen.has(t) && (live.has(parents[t]) || names[parents[t]])) { seen.add(t); t = parents[t]; }
    return t;
  };
  // How many agents sit in each folder: a checkout several agents share says nothing about who made
  // a PR on its branch.
  const inFolder = new Map();
  for (const p of panes) if (p.status && p.cwd) inFolder.set(p.cwd, (inFolder.get(p.cwd) ?? 0) + 1);

  const owned = new Map();
  let older = 0;
  for (const { url, pr, entry } of prs) {
    const onBranch = panes.filter((p) => p.status && workBranch(p.branch) && branchPr[`${p.cwd}\n${p.branch}`] === url);
    const fixer = onBranch.find((p) => p.status === "working") ?? null;
    const { column, reason } = columnOf(pr, fixer);
    if (column === "done" && now - Date.parse(pr.mergedAt ?? pr.closedAt ?? 0) > DAY) { older++; continue; }
    // The creator: the terminal that opened it, else the one agent in its own worktree on the PR's
    // branch, else the first to name it.
    const builders = onBranch.filter((p) => inFolder.get(p.cwd) === 1);
    const first = Object.entries(namedBy(entry)).map(([t, at]) => ({ t: root(t), at })).sort((a, b) => a.at - b.at)[0]?.t;
    const owner = (entry?.creator ? root(entry.creator) : null) ?? (builders.length === 1 ? root(builders[0].terminal) : null) ?? first ?? "other";
    owned.set(owner, [...(owned.get(owner) ?? []), { url, pr, column, reason, fixer }]);
  }
  const newest = (a, b) => String(b.pr.createdAt ?? "").localeCompare(String(a.pr.createdAt ?? ""));
  const groups = [];
  for (const p of panes) {
    if (!p.status && !owned.has(p.terminal)) continue; // a plain shell is a group only if it owns a PR
    groups.push({ id: p.terminal, terminal: p.terminal, agent: p, name: agentName(p), program: p.program, ended: false, prs: (owned.get(p.terminal) ?? []).sort(newest) });
  }
  for (const [t, list] of owned) {
    if (t === "other" || live.has(t)) continue;
    groups.push({ id: t, terminal: t, agent: null, name: names[t]?.name ?? t, program: names[t]?.program ?? null, ended: true, prs: list.sort(newest) });
  }
  if (owned.has("other")) groups.push({ id: "other", terminal: null, agent: null, name: "Other PRs", program: null, ended: false, prs: owned.get("other").sort(newest) });
  return { groups: byWaiting(groups), older };
}

// Agents that ask you something first, the one that has waited longest first; the rest keep their order.
export function byWaiting(groups) {
  const asks = groups.filter((g) => g.agent?.status === "blocked").sort((a, b) => (a.agent.since ?? Infinity) - (b.agent.since ?? Infinity));
  return [...asks, ...groups.filter((g) => g.agent?.status !== "blocked")];
}

// "4m", "2h", "3d": how long ago `since` (epoch ms) was, short.
export function waited(since, now = Date.now()) {
  if (!since) return "";
  const m = Math.max(0, Math.floor((now - since) / 60000));
  return m < 1 ? "now" : m < 60 ? `${m}m` : m < 1440 ? `${Math.floor(m / 60)}h` : `${Math.floor(m / 1440)}d`;
}
