// The board as text: a snapshot (RECIPE "Snapshot") -> lines with ANSI colours and OSC 8 links, and
// the program status records (OSC 7501) that put PRs in Rex's Activity sidebar. Pure: no Rex, no
// GitHub, no clock (`now` comes in), so tests run it under plain node.
//
// Colours are the terminal's ANSI palette, so the board follows the Rex theme: green ok, red failed,
// yellow running or asking you, magenta merged, dim for what's quiet.

import { COLUMNS, LIST_ORDER, waited } from "./model.js";

// --- Text that knows its width ------------------------------------------------------------------

const SGR = { bold: "1", dim: "2", red: "31", green: "32", yellow: "33", magenta: "35", cyan: "36" };
const RESET = "\x1b[0m";
const LINK_END = "\x1b]8;;\x1b\\";
// CSI (colours, cursor), OSC (links, titles; ended by BEL or ST), and two-byte escapes.
const ESCAPE = /(\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[@-Z\\-_]))/;
const WIDE = /[ᄀ-ᅟ⺀-〾ぁ-㏿㐀-䶿一-鿿ꀀ-꓏가-힣豈-﫿︰-﹏＀-｠￠-￦\u{1f300}-\u{1f64f}\u{1f900}-\u{1f9ff}\u{20000}-\u{3fffd}]|\p{Emoji_Presentation}|️/u;
const ZERO = /^[\p{Mn}\p{Me}\p{Cf}]+$/u;
const graphemes = new Intl.Segmenter("en", { granularity: "grapheme" });

const cellWidth = (g) => (ZERO.test(g) ? 0 : WIDE.test(g) ? 2 : 1);

// Text from outside (PR titles, agent names, messages) never carries control characters or
// direction overrides onto the screen.
export const safe = (s) => String(s ?? "").replace(/[\u0000-\u001f\u007f-\u009f‪-‮⁦-⁩]/g, " ");

export const paint = (text, ...styles) => (text && styles.length ? `\x1b[${styles.map((s) => SGR[s] ?? s).join(";")}m${text}${RESET}` : text);
// An OSC 8 hyperlink: Cmd-click opens it. Only plain https URLs.
export const link = (text, url) => (/^https:\/\/[\x21-\x7e]+$/.test(url ?? "") ? `\x1b]8;;${url}\x1b\\${text}${LINK_END}` : text);

// Columns the text takes on screen: escapes count 0, wide characters 2, combining marks 0.
export function displayWidth(s) {
  let n = 0;
  for (const [i, part] of String(s).split(ESCAPE).entries()) {
    if (i % 2) continue;
    for (const { segment } of graphemes.segment(part)) n += cellWidth(segment);
  }
  return n;
}

// Cut to `width` columns with "…", keeping escapes whole and closing a colour or link it cut into.
export function truncate(s, width) {
  s = String(s);
  if (displayWidth(s) <= width) return s;
  if (width <= 0) return "";
  const budget = width - 1;
  let out = "", used = 0, styled = false, linked = false;
  outer: for (const [i, part] of s.split(ESCAPE).entries()) {
    if (i % 2) {
      out += part;
      if (part.startsWith("\x1b]8;")) linked = !part.startsWith("\x1b]8;;\x1b") && !part.startsWith("\x1b]8;;\x07");
      else if (part.endsWith("m")) styled = !/^\x1b\[0?m$/.test(part);
      continue;
    }
    for (const { segment } of graphemes.segment(part)) {
      const w = cellWidth(segment);
      if (used + w > budget) break outer;
      out += segment;
      used += w;
    }
  }
  return `${out}…${linked ? LINK_END : ""}${styled ? RESET : ""}`;
}

export const pad = (s, width) => s + " ".repeat(Math.max(0, width - displayWidth(s)));
const fit = (s, width) => pad(truncate(s, width), width);

// `left` and `right` on one line of `width`: the right part keeps its place, the left one gives way
// first, down to a few columns, then the right one is cut too.
export function spread(left, right, width) {
  if (!right) return truncate(left, width);
  const lw = displayWidth(left), rw = displayWidth(right);
  if (lw + 1 + rw <= width) return left + " ".repeat(width - lw - rw) + right;
  const minLeft = Math.min(lw, 12);
  if (rw <= width - 1 - minLeft) return pad(truncate(left, width - 1 - rw), width - rw) + right;
  if (width - 1 - minLeft < 4) return truncate(left, width);
  return `${truncate(left, minLeft)} ${truncate(right, width - 1 - minLeft)}`;
}

// --- Marks --------------------------------------------------------------------------------------

const SPIN = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏";
export const SPIN_MS = 500;
const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;
const sep = paint(" · ", "dim");

// An agent's status: spinner working, filled dot asks (blocked) or done, ring idle.
export function agentMark(state, now = 0) {
  switch (state) {
    case "working": return paint(SPIN[Math.floor(now / SPIN_MS) % SPIN.length], "cyan");
    case "blocked": return paint("●", "yellow");
    case "done": return paint("●", "green");
    case "idle": return paint("○", "dim");
    case "error": return paint("✗", "red");
    case "other": return paint("#", "dim");
    default: return paint("·", "dim"); // ended, or unknown
  }
}

const CI = { SUCCESS: ["✓", "green"], FAILURE: ["✗", "red"], ERROR: ["✗", "red"], PENDING: ["●", "yellow"], EXPECTED: ["●", "yellow"] };
const ciMark = (checks) => (CI[checks] ? paint(...CI[checks]) : paint("·", "dim"));
const repoOf = (p) => p.repo ?? String(p.url ?? "").split("/")[4] ?? "";
const prName = (p) => `${safe(repoOf(p))} #${p.number}`;
const isOpen = (p) => (p.state ?? "OPEN") === "OPEN";
const failingChecks = (p) => ["FAILURE", "ERROR"].includes(p.checks);

// What a PR card says after its name: why it needs you, open threads, the review, its state. As many
// as fit in `room` beside the name, the first ones first.
function chips(p, room = Infinity) {
  const out = [];
  const open = isOpen(p);
  if (p.reason) out.push(paint(safe(p.reason), "yellow"));
  if (open && p.threads > 0) out.push(paint(plural(p.threads, "thread"), "yellow"));
  const review = open && { APPROVED: ["Approved", "green"], CHANGES_REQUESTED: ["Changes", "red"], REVIEW_REQUIRED: ["Needs approval", "dim"] }[p.review];
  if (review) out.push(paint(...review));
  if (p.state === "MERGED") out.push(paint("Merged", "magenta"));
  else if (p.state === "CLOSED") out.push(paint("Closed", "dim"));
  else if (p.draft) out.push(paint("Draft", "dim"));
  let text = "";
  for (const c of out) {
    const next = text ? text + sep + c : c;
    if (displayWidth(next) > room) return text || c;
    text = next;
  }
  return text;
}

// The agent working on a PR's branch (a fix round).
const fixerChip = (p, now) => (p.fixer ? `${agentMark(p.fixer.state, now)} ${paint(safe(p.fixer.app || "agent"), "dim")}` : "");

const prHead = (p) => `${ciMark(p.checks)} ${link(prName(p), p.url)}`;
// A PR's first line: its CI mark and name, and the chips that fit beside it.
const prLine = (p, width) => spread(prHead(p), chips(p, width - displayWidth(prHead(p)) - 1), width);
const prTitle = (p, bold = false) => link(paint(safe(p.title), ...(isOpen(p) ? (bold ? ["bold"] : []) : ["dim"])), p.url);

// An agent's header: status, name, then "ended", how many open, how long since its state changed.
function groupLine(g, width, now, withApp = false) {
  const prs = g.prs ?? [];
  const open = prs.filter(isOpen).length;
  const other = g.key === "other";
  const asks = g.state === "blocked" && !g.ended;
  const ended = g.ended ? paint("ended", "dim") : "";
  const count = paint(open ? `${open} open` : prs.length ? "no open PRs" : "no PRs", "dim");
  const wait = g.since && !g.ended && !other ? (asks ? paint(`asks · ${waited(g.since, now)}`, "yellow") : paint(waited(g.since, now), "dim")) : "";
  const mark = agentMark(other ? "other" : g.ended ? "ended" : g.state, now);
  const name = paint(safe(g.name) || "agent", g.ended || other ? "dim" : "bold");
  const app = withApp && g.app && !other ? ` ${paint(safe(g.app), "dim")}` : "";
  const left = `${mark} ${name}${app}`;
  // When it's tight, the count goes first, then "ended"; how long it has asked stays.
  const room = width - 1 - Math.min(displayWidth(left), Math.max(12, Math.floor(width / 2)));
  const right = [[ended, count, wait], [ended, wait], [wait]].map((parts) => parts.filter(Boolean).join("  "))
    .find((r) => displayWidth(r) <= room) ?? wait;
  return spread(left, right, width);
}

// --- Which sessions ------------------------------------------------------------------------------

// The board's own session: `snapshot.self`, else the first (the engine puts it first).
const selfId = (snapshot) => snapshot?.self ?? snapshot?.sessions?.[0]?.id ?? null;

function shownSessions(snapshot, scope) {
  const all = snapshot?.sessions ?? [];
  const own = selfId(snapshot);
  if (scope === "session") return all.filter((s) => s.id === own);
  return all.filter((s) => s.id === own || (s.groups ?? []).length);
}

// What needs you in these sessions: agents that ask, and PRs in Needs you.
export function needsYou(sessions) {
  let n = 0;
  for (const s of sessions) for (const g of s.groups ?? []) {
    if (g.state === "blocked" && !g.ended) n++;
    n += (g.prs ?? []).filter((p) => p.column === "needs").length;
  }
  return n;
}

function notes(s, { merged = 0, list = false } = {}) {
  const out = [];
  if (s.local === false) out.push("PRs are only found for sessions on this computer.");
  if (merged) out.push(`${merged} merged or closed today`);
  if (!list && s.notes?.doneEarlier) out.push(`${s.notes.doneEarlier} merged or closed before today`);
  if (s.notes?.hidden) out.push(`${s.notes.hidden} hidden (u shows)`);
  return out;
}

function sessionLine(s, own, width) {
  const open = (s.groups ?? []).reduce((n, g) => n + (g.prs ?? []).filter(isOpen).length, 0);
  const name = own ? paint(safe(s.label || s.id), "bold") : safe(s.label || s.id);
  return spread(name, open ? paint(plural(open, "open PR"), "dim") : "", width);
}

// --- The two views --------------------------------------------------------------------------------

const groupItem = (s, g) => ({ kind: "group", key: `${s.id}|${g.key}`, block: g.block ?? null, session: s.id, group: g.key, state: g.state, ended: Boolean(g.ended), name: g.name });
const prItem = (s, g, p) => ({
  kind: "pr", key: `${s.id}|${p.url}`, url: p.url, block: g.block ?? null, session: s.id, group: g.key,
  column: p.column, open: isOpen(p), failing: failingChecks(p), threads: p.threads ?? 0,
});

// The side list: per session its agents, under each its open PRs (Needs you, Ready, In review).
function listBody(sessions, own, CW, now, add) {
  const rank = (p) => LIST_ORDER.indexOf(p.column);
  sessions.forEach((s, si) => {
    if (si) add("");
    add(sessionLine(s, s.id === own, CW));
    let merged = 0;
    const groups = s.groups ?? [];
    for (const g of groups) {
      const prs = g.prs ?? [];
      const open = prs.filter((p) => p.column !== "done");
      merged += prs.length - open.length;
      // An ended agent, or Other PRs, with nothing open left: only on the kanban.
      if ((g.ended || g.key === "other") && !open.length) continue;
      const gi = groupItem(s, g);
      add(groupLine(g, CW, now), gi);
      if (g.state === "blocked" && !g.ended && g.msg) add(`  ${truncate(paint(safe(g.msg), "yellow"), CW - 2)}`, gi);
      for (const p of [...open].sort((a, b) => rank(a) - rank(b))) {
        const pi = prItem(s, g, p);
        const guide = paint("│", "dim");
        add(`  ${guide} ${prLine(p, CW - 4)}`, pi);
        add(`  ${guide}   ${spread(prTitle(p), fixerChip(p, now), CW - 6)}`, pi);
      }
    }
    if (!groups.length) add(paint("No agents or PRs yet.", "dim"));
    for (const n of notes(s, { merged, list: true })) add(truncate(paint(n, "dim"), CW));
  });
}

const GAP = 2;

// A kanban card: an edge (yellow in Needs you, cyan when selected), name and chips, title, branch
// and the agent working on it.
function card(p, w, now, selected) {
  const edge = selected ? paint("▌", "cyan") : paint("▎", p.column === "needs" ? "yellow" : "dim");
  const inner = Math.max(1, w - 2);
  const branch = p.branch ? paint(`⎇ ${safe(p.branch)}`, "dim") : "";
  return [
    `${edge} ${prLine(p, inner)}`,
    `${edge} ${truncate(prTitle(p, selected), inner)}`,
    `${edge} ${spread(branch, fixerChip(p, now), inner)}`,
  ];
}

// The kanban: per session, a lane per agent with its PRs in the four columns.
function kanbanBody(sessions, own, CW, now, selected, add, span) {
  const colW = Math.max(10, Math.floor((CW - GAP * (COLUMNS.length - 1)) / COLUMNS.length));
  sessions.forEach((s, si) => {
    if (si && add.last() !== "") add("");
    add(sessionLine(s, s.id === own, CW));
    const groups = s.groups ?? [];
    for (const g of groups) {
      const gi = groupItem(s, g);
      add(groupLine(g, CW, now, true), gi);
      if (g.state === "blocked" && !g.ended && g.msg) add(`  ${truncate(paint(safe(g.msg), "yellow"), CW - 2)}`, gi);
      const cols = COLUMNS.map((c) => (g.prs ?? []).filter((p) => p.column === c.id));
      const base = add.count();
      const stacks = cols.map((list) => list.flatMap((p, k) => {
        const pi = prItem(s, g, p);
        span(pi, base + k * 4, base + k * 4 + 3);
        return [...(k ? [""] : []), ...card(p, colW, now, pi.key === selected)];
      }));
      const h = Math.max(0, ...stacks.map((x) => x.length));
      for (let r = 0; r < h; r++) add(stacks.map((x) => fit(x[r] ?? "", colW)).join(" ".repeat(GAP)).trimEnd());
      add("");
    }
    if (!groups.length) add(paint("No agents or PRs yet.", "dim"));
    for (const n of notes(s)) add(truncate(paint(n, "dim"), CW));
  });
  return colW;
}

// Key hints for what's selected first, then the general ones, as many as fit.
function footer(item, mode, scope, width) {
  const hints = [];
  if (item?.kind === "pr") {
    hints.push("⏎ open");
    if (item.open && item.failing) hints.push("c send CI");
    if (item.open && item.threads > 0) hints.push("t threads");
    hints.push("x hide");
  } else if (item?.kind === "group") {
    if (item.block) hints.push("⏎ go to");
    if (item.state === "blocked" && !item.ended) hints.push("a answer");
  }
  hints.push("q quit", `K ${mode === "kanban" ? "list" : "kanban"}`, `s ${scope === "session" ? "all" : "session"}`, "r refresh", "↑↓ move");
  let out = "";
  for (const h of hints) {
    const next = out ? `${out}  ${h}` : h;
    if (displayWidth(next) > width) break;
    out = next;
  }
  return paint(out, "dim");
}

// The board, one frame.
//   snapshot: RECIPE "Snapshot", or null before the first tick
//   width, height: the pane's size; height 0 means as tall as it needs (no scrolling)
//   mode: "list" | "kanban"; scope: "session" (the board's own) | "all"
//   selected: an item key; scroll: the first body row shown last frame (render returns the new one)
//   flash: a short message in place of the key hints; error: what went wrong, in the header
// -> { lines, items: [{ kind, key, url?, block, session, ... }] in selection order, scroll }
export function render(snapshot, opts = {}) {
  const { width = 50, height = 0, mode = "list", scope = "all", selected = null, now = Date.now(), flash = null, error = null } = opts;
  const W = Math.max(20, Math.floor(width));
  const CW = W - 1; // column 0 is the selection bar
  const own = selfId(snapshot);
  const sessions = shownSessions(snapshot, scope);

  const rows = [];
  const items = [];
  const spans = new Map();
  const span = (item, start, end) => { items.push(item); spans.set(item.key, [start, end]); };
  const add = (text, item = null) => {
    if (item) {
      const sp = spans.get(item.key);
      if (sp) sp[1] = rows.length + 1;
      else span(item, rows.length, rows.length + 1);
    }
    rows.push({ text, bar: item?.key ?? null });
  };
  add.count = () => rows.length;
  add.last = () => rows.at(-1)?.text;

  // Header: the title, what needs you, the scope; for the kanban the column titles and counts.
  const n = needsYou(sessions);
  const left = `${paint("Board", "bold")}${n ? `  ${paint(`${n} need${n === 1 ? "s" : ""} you`, "yellow")}` : ""}`;
  // In "this session", say how many other sessions have agents, so they're never hidden silently.
  const others = scope === "session" ? (snapshot?.sessions ?? []).filter((s) => !sessions.includes(s) && (s.groups ?? []).length).length : 0;
  const where = scope === "session" ? `this session${others ? ` · ${others} more (s)` : ""}` : mode === "kanban" ? plural(sessions.length, "session") : "all sessions";
  const right = error ? paint(`✗ ${safe(error)}`, "red") : paint(where, "dim");
  const head = [spread(left, right, CW)];

  if (!snapshot) rows.push({ text: paint("Looking for agents…", "dim") });
  else if (!sessions.some((s) => (s.groups ?? []).length)) {
    const elsewhere = scope === "session" && (snapshot.sessions ?? []).some((s) => (s.groups ?? []).length);
    const text = elsewhere ? "No agents in this session yet. s shows all sessions."
      : "No agents yet. Start agents in a Rex session and their PRs show up here.";
    for (const l of wrap(text, CW)) rows.push({ text: paint(l, "dim") });
  } else if (mode === "kanban") {
    const colW = kanbanBody(sessions, own, CW, now, selected, add, span);
    const count = (id) => sessions.reduce((k, s) => k + (s.groups ?? []).reduce((m, g) => m + (g.prs ?? []).filter((p) => p.column === id).length, 0), 0);
    head.push(COLUMNS.map((c) => {
      const k = count(c.id);
      return fit(`${paint(c.label, c.id === "needs" && k ? "yellow" : "bold")} ${paint(String(k), "dim")}`, colW);
    }).join(" ".repeat(GAP)).trimEnd());
  } else listBody(sessions, own, CW, now, add);
  while (rows.length && rows.at(-1).text === "") rows.pop();
  head.push(paint("─".repeat(CW), "dim"));

  const sel = items.find((i) => i.key === selected) ?? null;
  const foot = flash ? truncate(safe(flash), CW) : footer(sel, mode, scope, CW);

  // Scroll so the selected item shows; height 0 shows everything.
  let scroll = 0, shown = rows;
  if (height > 0) {
    const bodyH = Math.max(1, height - head.length - 1);
    const max = Math.max(0, rows.length - bodyH);
    scroll = Math.min(Math.max(0, opts.scroll ?? 0), max);
    const sp = sel && spans.get(sel.key);
    if (sp) {
      if (sp[1] > scroll + bodyH) scroll = sp[1] - bodyH;
      if (sp[0] < scroll || sp[1] - sp[0] > bodyH) scroll = sp[0];
      if (sel === items[0]) scroll = 0; // back at the top: show the header above it too
      scroll = Math.min(Math.max(0, scroll), max);
    }
    shown = rows.slice(scroll, scroll + bodyH);
    while (shown.length < bodyH) shown = [...shown, { text: "" }];
  }
  const bar = (r) => (r.bar && r.bar === selected ? paint("▌", "cyan") : " ");
  // Kanban columns have a minimum width: a pane narrower than four of them cuts them off.
  const lines = [...head.map((h) => ` ${h}`), ...shown.map((r) => `${bar(r)}${r.text}`), ` ${foot}`].map((l) => truncate(l, W));
  return { lines, items, scroll };
}

function wrap(text, width) {
  const out = [];
  let line = "";
  for (const word of text.split(/\s+/)) {
    if (line && displayWidth(`${line} ${word}`) > width) { out.push(line); line = word; }
    else line = line ? `${line} ${word}` : word;
  }
  if (line) out.push(line);
  return out;
}

// --- Program status (OSC 7501) ----------------------------------------------------------------------

const MAX_TITLE = 192, MAX_MSG = 2048;

// UTF-8 base64 of one line, cut to `max` bytes on a character boundary.
function b64(text, max) {
  let s = safe(text).replace(/\s+/g, " ").trim();
  if (Buffer.byteLength(s) > max) {
    const chars = [...s];
    while (chars.length && Buffer.byteLength(`${chars.join("")}…`) > max) chars.pop();
    s = `${chars.join("")}…`;
  }
  return Buffer.from(s).toString("base64");
}

// An id segment: [A-Za-z0-9_.+-]{1,32}; a longer one keeps its start and a hash of the whole.
function segment(s) {
  const clean = String(s ?? "").replace(/[^A-Za-z0-9_.+-]/g, "-") || "-";
  if (clean.length <= 32) return clean;
  let h = 0x811c9dc5;
  for (const c of clean) h = Math.imul(h ^ c.codePointAt(0), 0x01000193) >>> 0;
  return `${clean.slice(0, 23)}-${h.toString(16).padStart(8, "0")}`;
}

export const osc7501 = (body) => `\x1b]7501;${body}\x1b\\`;

// The record id of a PR: pr/<owner>/<repo>/<number>.
export function prRecordId(p) {
  const [, , , owner, repo] = String(p.url ?? "").split("/");
  return ["pr", p.owner ?? owner, p.repo ?? repo, p.number].map(segment).join("/");
}

// The board's program status records, from all sessions whatever the view shows: a `blocked` record
// per PR in Needs you, a `done` record per Ready PR, and the root record (idle, app=rex-orchestrator,
// what needs you). prev: the records of the last call ({ id: body }), or null on the first call,
// which clears whatever an earlier board left on this terminal.
// -> { records, out: [OSC strings to write, only for what changed] }
export function statusReports(prev, snapshot) {
  const records = {};
  let needs = 0, ready = 0;
  for (const s of snapshot?.sessions ?? []) for (const g of s.groups ?? []) for (const p of g.prs ?? []) {
    if (p.column !== "needs" && p.column !== "ready") continue;
    const id = prRecordId(p);
    if (records[id]) continue;
    const name = `${repoOf(p)} #${p.number}`;
    const what = p.column === "needs" ? `${p.reason || "Needs you"}: ${name}` : `Ready to merge: ${name}`;
    const msg = p.title ? `${what} · ${p.title}` : what;
    records[id] = `state=${p.column === "needs" ? "blocked" : "done"}:id=${id}:app=rex-orchestrator:title=${b64(name, MAX_TITLE)}:msg=${b64(msg, MAX_MSG)}`;
    if (p.column === "needs") needs++;
    else ready++;
  }
  const summary = needs || ready
    ? [needs && `${plural(needs, "PR")} need${needs === 1 ? "s" : ""} you`, ready && `${ready} ready to merge`].filter(Boolean).join(" · ")
    : "No PR needs you";
  records[""] = `state=idle:app=rex-orchestrator:title=${b64("Orchestrator", MAX_TITLE)}:msg=${b64(summary, MAX_MSG)}`;

  const out = [];
  if (!prev) out.push(osc7501("state=clear"));
  for (const id of Object.keys(prev ?? {})) if (id && !(id in records)) out.push(osc7501(`state=clear:id=${id}`));
  for (const [id, body] of Object.entries(records)) if (prev?.[id] !== body) out.push(osc7501(body));
  return { records, out };
}

// --- A made-up board, for --demo and screenshots ------------------------------------------------------

export function demoSnapshot(now = Date.now()) {
  const min = 60000;
  const today = (h) => now - h * 3600000;
  const pr = (repo, number, title, over = {}) => ({
    url: `https://github.com/${over.owner ?? "acme"}/${repo}/pull/${number}`, repo, owner: over.owner ?? "acme", number, title,
    branch: null, column: "review", reason: null, checks: "SUCCESS", threads: 0, review: null, draft: false, state: "OPEN", fixer: null, ...over,
  });
  return {
    at: now - 20000, needs: 1, asks: 1, self: "a1b2c3",
    sessions: [
      {
        id: "a1b2c3", label: "billing", local: true, notes: { doneEarlier: 2, hidden: 1 },
        groups: [
          {
            key: "block:01a2", block: "block:01a2", name: "Fix the billing export", app: "claude-code", state: "blocked",
            msg: "Allow edit to src/export/api.ts?", since: now - 6 * min, ended: false, cwd: "/src/billing-api", branch: "fix/export",
            prs: [
              pr("billing-api", 467, "Fix export rounding for invoices in other currencies", { branch: "fix/export", column: "needs", reason: "CI failed", checks: "FAILURE", review: "REVIEW_REQUIRED" }),
              pr("billing-api", 455, "Export totals as decimals", { branch: "fix/totals", column: "done", state: "MERGED", mergedAt: today(2) }),
            ],
          },
          {
            key: "block:03c4", block: "block:03c4", name: "Usage alerts", app: "codex", state: "working",
            msg: "Running the tests", since: now - 12 * min, ended: false, cwd: "/src/billing-api-alerts", branch: "feat/alerts",
            prs: [
              pr("billing-api", 470, "Add usage alerts", { branch: "feat/alerts", column: "ready", review: "APPROVED" }),
              pr("billing-api", 471, "Alert thresholds per plan", { branch: "feat/thresholds", column: "review", checks: "PENDING", threads: 2, review: "CHANGES_REQUESTED" }),
              pr("octo-ui", 88, "Usage alert banner", { owner: "octo", branch: "feat/banner", column: "review", checks: null, draft: true }),
            ],
          },
          { key: "block:05e6", block: "block:05e6", name: "Docs for the export", app: "claude-code", state: "idle", since: now - 25 * min, ended: false, prs: [] },
          {
            key: "block:07a8", block: null, name: "Refactor invoices", app: "codex", state: "ended", since: null, ended: true,
            prs: [pr("billing-api", 460, "Split the invoice model", { branch: "refactor/invoice", column: "done", state: "CLOSED", checks: "FAILURE", closedAt: today(1) })],
          },
          {
            key: "other", block: null, name: "Other PRs", app: null, state: null, since: null, ended: false,
            prs: [pr("ledger", 1204, "Bump the ledger client", { owner: "example-corp", branch: "deps/ledger", column: "ready" })],
          },
        ],
      },
      {
        id: "9f0e1d", label: "docs-site", local: true, notes: { doneEarlier: 0, hidden: 0 },
        groups: [
          {
            key: "block:0b2c", block: "block:0b2c", name: "Search page", app: "claude-code", state: "done", since: now - 3 * min, ended: false,
            prs: [
              pr("docs-site", 312, "Search with filters", { owner: "example-corp", branch: "feat/search", column: "review", checks: "FAILURE", fixer: { block: "block:0d3e", app: "codex", state: "working" } }),
              pr("docs-site", 309, "Fix broken anchors", { owner: "example-corp", branch: "fix/anchors", column: "done", state: "MERGED", mergedAt: today(3) }),
            ],
          },
          { key: "block:0d3e", block: "block:0d3e", name: "Fix search CI", app: "codex", state: "working", since: now - 1 * min, ended: false, prs: [] },
        ],
      },
    ],
  };
}
