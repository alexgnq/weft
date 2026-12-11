// What the board sends an agent: a CI failure, a PR's unresolved review threads, or an answer to a
// question on its screen. Pure (no Herdr calls), so tests run it under plain node.

const MAX_LOG_LINES = 120;
const MAX_JOB_CHARS = 8000;
const MAX_BODY = 700;
export const MAX_MESSAGE = 16000;

const clip = (s, n) => (s.length <= n ? s : `${s.slice(0, n - 1).trimEnd()}…`);
const STAMP = /^\d{4}-\d\d-\d\dT[\d:.]+Z ?/;
const COLOUR = /\x1b\[[0-9;]*m/g;
const FAILURE = /\b(FAIL|FAILED|ERROR|Error|error|panic|Traceback|AssertionError|failed)\b|✗|^##\[error\]/;

// The part of a GitHub Actions job log that explains the failure: the step that ended in the last
// ##[error], without timestamps or colour codes, cut to its last lines (keeping earlier FAIL/error lines too).
export function failureExcerpt(log) {
  const lines = String(log ?? "").split(/\r?\n/).map((l) => l.replace(STAMP, "").replace(COLOUR, ""));
  let end = -1;
  for (let i = lines.length - 1; i >= 0; i--) if (lines[i].startsWith("##[error]")) { end = i; break; }
  if (end < 0) end = lines.length - 1;
  let start = 0;
  for (let i = end; i >= 0; i--) if (lines[i].startsWith("##[group]Run ")) { start = i; break; }
  const step = lines.slice(start, end + 1).filter((l) => l.trim() && !/^##\[(end)?group\]$/.test(l.trim()));
  let keep = step;
  if (step.length > 60) {
    // A long step: its first line, every failure line with a little context, and its last lines.
    const wanted = new Set([0]);
    step.forEach((l, i) => {
      if (FAILURE.test(l)) for (let j = Math.max(0, i - 3); j <= Math.min(step.length - 1, i + 8); j++) wanted.add(j);
    });
    for (let j = Math.max(0, step.length - 25); j < step.length; j++) wanted.add(j);
    const idx = [...wanted].sort((a, b) => a - b);
    keep = idx.flatMap((j, k) => (k > 0 && j > idx[k - 1] + 1 ? ["…", step[j]] : [step[j]]));
    if (keep.length > MAX_LOG_LINES) keep = [step[0], "…", ...keep.slice(-MAX_LOG_LINES)];
  }
  let text = keep.join("\n");
  if (text.length > MAX_JOB_CHARS) text = `…${text.slice(-MAX_JOB_CHARS)}`;
  return text;
}

// The failing checks of a commit's statusCheckRollup.contexts nodes.
export function failedChecks(nodes) {
  return (nodes ?? []).flatMap((n) => {
    if (n?.__typename === "CheckRun" && ["FAILURE", "TIMED_OUT", "STARTUP_FAILURE", "ACTION_REQUIRED"].includes(n.conclusion))
      return [{ name: n.name, url: n.detailsUrl, job: n.databaseId ?? null }];
    if (n?.__typename === "StatusContext" && ["FAILURE", "ERROR"].includes(n.state))
      return [{ name: n.context, url: n.targetUrl, job: null, description: n.description }];
    return [];
  });
}

// The message for a CI failure. checks: [{ name, url, excerpt?, missing? }].
export function ciMessage({ url, number, repo, sha, checks }) {
  const parts = [`CI failed on ${repo} #${number} (${url}), commit ${String(sha ?? "").slice(0, 7)}.`];
  for (const c of checks) {
    parts.push(`${c.name}: ${c.url ?? "(no link)"}`);
    if (c.excerpt) parts.push("```\n" + c.excerpt + "\n```");
    else if (c.missing) parts.push(`(No log: ${c.missing}. Open the link above.)`);
  }
  parts.push(`Find the cause, fix it, and push. When CI should pass, reply READY ${url}.`);
  return clip(parts.join("\n\n"), MAX_MESSAGE);
}

// The message for a PR's unresolved review threads (GraphQL reviewThreads nodes).
export function threadsMessage({ url, number, repo, threads }) {
  const open = (threads ?? []).filter((t) => !t.isResolved);
  const items = open.map((t, i) => {
    const where = `${t.path ?? "(general)"}${t.line ?? t.originalLine ? `:${t.line ?? t.originalLine}` : ""}${t.isOutdated ? " (outdated)" : ""}`;
    const comments = (t.comments?.nodes ?? []).map((c) => `   @${c.author?.login ?? "someone"}: ${clip(String(c.body ?? "").trim().replace(/\s*\n\s*/g, " "), MAX_BODY)}`);
    const link = t.comments?.nodes?.[0]?.url;
    return [`${i + 1}. ${where}`, ...comments, ...(link ? [`   ${link}`] : [])].join("\n");
  });
  const head = `${open.length} unresolved review thread${open.length === 1 ? "" : "s"} on ${repo} #${number} (${url}):`;
  const tail = `For each one: fix it, or explain why not. Push, then reply READY ${url}.`;
  return clip([head, ...items, tail].join("\n\n"), MAX_MESSAGE);
}

// Numbered choices on an agent's screen ("❯ 1. Yes", "  2. No (Esc)"): [{ n, label, selected }].
// Only the last block of choices counts: older ones scrolled up are answered already.
export function parseOptions(screen) {
  const lines = String(screen ?? "").split("\n").map((l) => l.replace(/[│┃║]/g, " "));
  const out = [];
  for (let i = lines.length - 1; i >= 0; i--) {
    const m = /^\s*([❯›>▶→])?\s*(\d{1,2})\.\s+(\S.*?)\s*$/.exec(lines[i]);
    if (m) { out.unshift({ n: Number(m[2]), label: m[3], selected: Boolean(m[1]) }); continue; }
    if (out.length && lines[i].trim()) break;
  }
  const ok = out.length >= 2 && out.every((o, i) => o.n === out[0].n + i) && out.filter((o) => o.selected).length === 1;
  return ok ? out : [];
}

// The keys that move the selection from the selected choice to `n` and confirm it.
export function optionKeys(options, n) {
  const from = options.findIndex((o) => o.selected), to = options.findIndex((o) => o.n === n);
  if (from < 0 || to < 0) return null;
  return [...Array(Math.abs(to - from)).fill(to > from ? "down" : "up"), "enter"];
}

const FRAME = /[│┃║╭╮╰╯─━═▀▄▔▁╻╹├┤┬┴┼]/g;

// The end of an agent's screen, as text: what it's asking. Agents draw dialogs in boxes, so frames
// and the blank lines inside them go, and so does the indentation every line shares.
export function screenTail(screen, lines = 28) {
  const all = String(screen ?? "").split("\n").map((l) => l.replace(FRAME, " ").trimEnd()).filter((l) => l.trim());
  const tail = all.slice(-lines);
  const indent = Math.min(...tail.map((l) => l.match(/^ */)[0].length));
  return tail.map((l) => l.slice(Number.isFinite(indent) ? indent : 0)).join("\n");
}
