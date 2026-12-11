import { test } from "node:test";
import assert from "node:assert/strict";
import { render, displayWidth, truncate, spread, paint, link, safe, agentMark, statusReports, prRecordId, osc7501, demoSnapshot, SPIN_MS } from "../board/view.js";

const NOW = Date.parse("2026-12-11T12:00:00Z");
const MIN = 60000;
const plain = (s) => s.replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, "").replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, "");
const text = (lines) => lines.map(plain).join("\n");

const pr = (repo, number, title, over = {}) => ({
  url: `https://github.com/acme/${repo}/pull/${number}`, repo, owner: "acme", number, title, branch: `b/${number}`,
  column: "review", reason: null, checks: "SUCCESS", threads: 0, review: null, draft: false, state: "OPEN", fixer: null, ...over,
});

function snap() {
  return {
    at: NOW, needs: 1, asks: 1, self: "s1",
    sessions: [
      {
        id: "s1", label: "billing", local: true, notes: { doneEarlier: 2, hidden: 1 },
        groups: [
          {
            key: "block:a", block: "block:a", name: "Fix the export", app: "claude-code", state: "blocked", msg: "Allow edit to api.ts?",
            since: NOW - 6 * MIN, ended: false,
            prs: [
              pr("billing-api", 467, "Fix export rounding", { column: "needs", reason: "CI failed", checks: "FAILURE", review: "REVIEW_REQUIRED" }),
              pr("billing-api", 455, "Old fix", { column: "done", state: "MERGED" }),
            ],
          },
          {
            key: "block:b", block: "block:b", name: "Alerts", app: "codex", state: "working", since: NOW - 12 * MIN, ended: false,
            prs: [
              pr("billing-api", 470, "Add usage alerts", { column: "ready", review: "APPROVED" }),
              pr("billing-api", 471, "Thresholds", { column: "review", checks: "PENDING", threads: 2 }),
            ],
          },
          { key: "block:c", block: null, name: "Gone", app: "codex", state: "ended", ended: true, prs: [pr("billing-api", 460, "Closed one", { column: "done", state: "CLOSED" })] },
        ],
      },
      {
        id: "s2", label: "docs-site", local: true, notes: {},
        groups: [{ key: "block:d", block: "block:d", name: "Search", app: "codex", state: "idle", since: NOW - 30 * MIN, ended: false, prs: [] }],
      },
      { id: "s3", label: "empty", local: true, notes: {}, groups: [] },
    ],
  };
}

test("displayWidth ignores colours and links, counts wide characters twice and marks zero", () => {
  assert.equal(displayWidth(paint("abc", "red", "bold")), 3);
  assert.equal(displayWidth(link("repo #1", "https://github.com/acme/r/pull/1")), 7);
  assert.equal(displayWidth("日本"), 4);
  assert.equal(displayWidth("🚀x"), 3);
  assert.equal(displayWidth("é"), 1);
  assert.equal(displayWidth("✓✗●○⠋▌│⎇"), 8);
});

test("truncate cuts to the width with …, keeps escapes whole and closes what it cut into", () => {
  assert.equal(truncate("hello", 5), "hello");
  assert.equal(truncate("hello world", 6), "hello…");
  assert.equal(truncate("日本語", 4), "日…");
  const cut = truncate(paint("red text here", "red"), 5);
  assert.equal(plain(cut), "red …");
  assert.ok(cut.endsWith("\x1b[0m"));
  const linked = truncate(link("a long link text", "https://github.com/acme/r/pull/1"), 6);
  assert.equal(plain(linked), "a lon…");
  assert.ok(linked.includes("\x1b]8;;\x1b\\"), "closes the link");
  assert.equal(truncate("abc", 0), "");
});

test("spread fills the width, keeping the right part when it can", () => {
  const line = spread("left", "right", 20);
  assert.equal(displayWidth(line), 20);
  assert.ok(line.startsWith("left") && line.endsWith("right"));
  const tight = spread("a long left part here", "right", 20);
  assert.equal(displayWidth(tight), 20);
  assert.ok(plain(tight).endsWith("right"));
  assert.equal(spread("only", "", 10), "only");
});

test("safe drops control characters and direction overrides from outside text", () => {
  assert.equal(safe("a\x1b[2Jb‮\nc"), "a [2Jb  c");
});

test("agentMark: spinner working (moving with now), dots asks and done, ring idle", () => {
  assert.notEqual(plain(agentMark("working", 0)), plain(agentMark("working", SPIN_MS)));
  assert.equal(plain(agentMark("blocked")), "●");
  assert.equal(plain(agentMark("done")), "●");
  assert.equal(plain(agentMark("idle")), "○");
  assert.ok(agentMark("blocked").includes("\x1b[33m"));
  assert.ok(agentMark("done").includes("\x1b[32m"));
});

test("no line is wider than the pane, in both views and at any width", () => {
  for (const mode of ["list", "kanban"]) for (const width of [20, 34, 50, 80, 120, 160, 200]) {
    const { lines } = render(demoSnapshot(NOW), { width, mode, now: NOW, selected: "a1b2c3|block:01a2" });
    for (const l of lines) assert.ok(displayWidth(l) <= width, `${mode} ${width}: ${displayWidth(l)} "${plain(l)}"`);
  }
});

test("list: agents with their open PRs, what needs you first, merged ones only counted", () => {
  const { lines, items } = render(snap(), { width: 60, now: NOW });
  const t = text(lines);
  assert.match(lines[0], /2 need you/); // an agent that asks, and a PR in Needs you
  assert.match(t, /Fix the export\s+1 open\s+asks · 6m/);
  assert.match(t, /Allow edit to api\.ts\?/);
  assert.match(t, /✗ billing-api #467\s+CI failed · Needs approval/);
  assert.match(t, /● billing-api #471\s+2 threads/);
  assert.match(t, /✓ billing-api #470\s+Approved/);
  assert.doesNotMatch(t, /#455|#460|Gone/); // merged and closed are on the kanban; the ended agent has nothing open
  assert.match(t, /2 merged or closed today/);
  assert.match(t, /1 hidden/);
  assert.doesNotMatch(t, /before today/);
  assert.match(t, /docs-site/);
  assert.doesNotMatch(t, /empty/); // another session with no agents isn't listed
  // Selection order: the agent, its PRs (Needs you, Ready, In review), the next agent...
  assert.deepEqual(items.map((i) => i.key), [
    "s1|block:a", "s1|https://github.com/acme/billing-api/pull/467",
    "s1|block:b", "s1|https://github.com/acme/billing-api/pull/470", "s1|https://github.com/acme/billing-api/pull/471",
    "s2|block:d",
  ]);
  const p = items[1];
  assert.equal(p.kind, "pr");
  assert.equal(p.url, "https://github.com/acme/billing-api/pull/467");
  assert.equal(p.block, "block:a");
  assert.equal(p.session, "s1");
  assert.equal(items[0].block, "block:a");
});

test("list: PR names and titles are OSC 8 links", () => {
  const { lines } = render(snap(), { width: 60, now: NOW });
  const url = "https://github.com/acme/billing-api/pull/467";
  assert.equal(lines.filter((l) => l.includes(`\x1b]8;;${url}\x1b\\`)).length, 2);
});

test("the selected item has the bar on each of its lines", () => {
  const key = "s1|https://github.com/acme/billing-api/pull/467";
  const { lines } = render(snap(), { width: 60, now: NOW, selected: key });
  const marked = lines.filter((l) => l.startsWith("\x1b[36m▌"));
  assert.equal(marked.length, 2);
  assert.match(plain(marked[0]), /#467/);
  assert.match(plain(lines.at(-1)), /⏎ open\s+c send CI\s+x hide/);
});

test("footer hints follow the selection", () => {
  const ask = render(snap(), { width: 80, now: NOW, selected: "s1|block:a" });
  assert.match(plain(ask.lines.at(-1)), /⏎ go to\s+a answer/);
  const threads = render(snap(), { width: 80, now: NOW, selected: "s1|https://github.com/acme/billing-api/pull/471" });
  assert.match(plain(threads.lines.at(-1)), /t threads/);
  assert.doesNotMatch(plain(threads.lines.at(-1)), /send CI/);
  const flash = render(snap(), { width: 80, now: NOW, flash: "No agent is asking you anything" });
  assert.equal(plain(flash.lines.at(-1)).trim(), "No agent is asking you anything");
});

test("kanban: column titles with counts, a lane per agent, merged PRs in Merged", () => {
  const { lines, items } = render(snap(), { width: 160, mode: "kanban", now: NOW });
  const t = text(lines);
  assert.match(plain(lines[1]), /Needs you 1\s+In review 1\s+Ready 1\s+Merged 2/);
  assert.match(t, /Gone codex\s+ended\s+no open PRs/);
  assert.match(t, /Merged/);
  assert.match(t, /#455/);
  assert.match(t, /2 merged or closed before today/);
  assert.match(t, /⎇ b\/467/);
  // Cards sit in their column: #467 (Needs you) at the left, #470 (Ready) in the third.
  const row = lines.find((l) => plain(l).includes("#471"));
  const at = (s) => plain(row).indexOf(s);
  assert.ok(at("#471") > 40 && at("#470") > at("#471"));
  // Column-major order inside a lane.
  const lane = items.filter((i) => i.group === "block:b").map((i) => i.key.split("/").pop());
  assert.deepEqual(lane, ["s1|block:b", "471", "470"]);
});

test("kanban: the selected card's edge is the bar", () => {
  const key = "s1|https://github.com/acme/billing-api/pull/470";
  const { lines } = render(snap(), { width: 160, mode: "kanban", now: NOW, selected: key });
  assert.equal(lines.filter((l) => l.includes("\x1b[36m▌")).length, 3);
});

test("scope session shows only the board's own session", () => {
  const s = snap();
  s.self = "s2";
  const t = text(render(s, { width: 60, scope: "session", now: NOW }).lines);
  assert.match(t, /docs-site/);
  assert.doesNotMatch(t, /billing/);
  assert.match(t, /this session/);
});

test("empty states", () => {
  assert.match(text(render(null, { width: 50 }).lines), /Looking for agents/);
  assert.match(text(render({ sessions: [] }, { width: 50 }).lines), /No agents yet/);
  const s = snap();
  s.self = "s3";
  assert.match(text(render(s, { width: 50, scope: "session" }).lines), /No agents in this session yet/);
});

test("a remote session says its PRs aren't looked up", () => {
  const s = snap();
  s.sessions[1].local = false;
  assert.match(text(render(s, { width: 70, now: NOW }).lines), /only found for sessions on this computer/);
});

test("height: exactly that many lines, scrolled so the selection shows", () => {
  const snapshot = demoSnapshot(NOW);
  const all = render(snapshot, { width: 50, now: NOW });
  const last = all.items.at(-1).key;
  const { lines, scroll } = render(snapshot, { width: 50, height: 12, now: NOW, selected: last });
  assert.equal(lines.length, 12);
  assert.ok(scroll > 0);
  assert.ok(lines.some((l) => l.startsWith("\x1b[36m▌")));
  // Moving back up scrolls back.
  const top = render(snapshot, { width: 50, height: 12, now: NOW, selected: all.items[0].key, scroll });
  assert.equal(top.scroll, 0);
});

test("text from GitHub or agents can't put escapes on the screen", () => {
  const s = snap();
  s.sessions[0].groups[0].prs[0].title = "evil\x1b[2J\x1b]8;;https://x\x07title";
  s.sessions[0].groups[0].name = "name\x07";
  const out = render(s, { width: 80, now: NOW }).lines.join("\n");
  assert.ok(!out.includes("\x1b[2J"));
  assert.ok(!out.includes("\x07"));
});

test("an error shows in the header", () => {
  assert.match(plain(render(snap(), { width: 60, now: NOW, error: "GitHub: bad credentials" }).lines[0]), /✗ GitHub: bad credentials/);
});

// --- OSC 7501 ---

const parse = (seq) => {
  const m = /^\x1b\]7501;(.*)\x1b\\$/.exec(seq);
  assert.ok(m, JSON.stringify(seq));
  return Object.fromEntries(m[1].split(":").map((p) => p.split("=")).map(([k, ...v]) => [k, v.join("=")]));
};
const decode = (b) => Buffer.from(b, "base64").toString("utf8");

test("statusReports: first call clears the terminal, then a record per PR that needs you or is ready", () => {
  const { records, out } = statusReports(null, snap());
  assert.equal(out[0], osc7501("state=clear"));
  const reports = out.slice(1).map(parse);
  const root = reports.find((r) => !r.id);
  assert.equal(root.state, "idle");
  assert.equal(root.app, "rex-orchestrator");
  assert.equal(decode(root.msg), "1 PR needs you · 1 ready to merge");
  const needs = reports.find((r) => r.id === "pr/acme/billing-api/467");
  assert.equal(needs.state, "blocked");
  assert.equal(needs.kind, undefined);
  assert.equal(needs.app, "rex-orchestrator");
  assert.equal(decode(needs.title), "billing-api #467");
  assert.equal(decode(needs.msg), "CI failed: billing-api #467 · Fix export rounding");
  const ready = reports.find((r) => r.id === "pr/acme/billing-api/470");
  assert.equal(ready.state, "done");
  assert.equal(decode(ready.msg), "Ready to merge: billing-api #470 · Add usage alerts");
  assert.equal(reports.length, 3); // root, needs, ready: In review and Merged have none
  assert.equal(Object.keys(records).length, 3);
});

test("statusReports: nothing when nothing changed, clear for a PR that left, new for one that moved", () => {
  const first = statusReports(null, snap());
  assert.deepEqual(statusReports(first.records, snap()).out, []);
  const s = snap();
  s.sessions[0].groups[0].prs[0].column = "review"; // a fixer took #467
  s.sessions[0].groups[1].prs[1].column = "ready"; // #471 is ready now
  const { out } = statusReports(first.records, s);
  const reports = out.map(parse);
  assert.ok(reports.some((r) => r.state === "clear" && r.id === "pr/acme/billing-api/467"));
  assert.ok(reports.some((r) => r.state === "done" && r.id === "pr/acme/billing-api/471"));
  assert.ok(reports.some((r) => !r.id && decode(r.msg) === "2 ready to merge"));
  assert.ok(!reports.some((r) => r.id === "pr/acme/billing-api/470"), "an unchanged record isn't sent again");
});

test("statusReports: ids and values stay inside the protocol's grammar and limits", () => {
  const s = snap();
  const p = s.sessions[0].groups[0].prs[0];
  p.repo = "a-very-long-repository-name-that-goes-on-and-on";
  p.url = `https://github.com/example-corp/${p.repo}/pull/467`;
  p.owner = "example-corp";
  p.title = `Line\none\x1b[31m ${"x".repeat(5000)}`;
  const { out } = statusReports(null, s);
  for (const seq of out) {
    assert.ok(Buffer.byteLength(seq) < 4096);
    const r = parse(seq);
    for (const v of Object.values(r)) assert.match(v, /^[A-Za-z0-9_.,+/=-]*$/);
    if (r.id) {
      const segs = r.id.split("/");
      assert.ok(Buffer.byteLength(r.id) <= 128 && segs.length <= 8);
      for (const seg of segs) assert.match(seg, /^[A-Za-z0-9_.+-]{1,32}$/);
    }
    if (r.msg) {
      assert.ok(r.msg.length <= 2732);
      assert.doesNotMatch(decode(r.msg), /[\u0000-\u001f\u007f-\u009f]/);
    }
  }
  const id = prRecordId(p);
  assert.equal(id, prRecordId({ ...p })); // stable
  assert.notEqual(id, prRecordId({ ...p, repo: `${p.repo}-2` }));
});

test("statusReports: a PR on two sessions' boards is one record", () => {
  const s = snap();
  s.sessions[1].groups[0].prs = [s.sessions[0].groups[0].prs[0]];
  const { out } = statusReports(null, s);
  assert.equal(out.filter((o) => o.includes("id=pr/acme/billing-api/467")).length, 1);
});

test("this-session scope says how many other sessions have agents", () => {
  const snap = demoSnapshot(NOW);
  const { lines } = render(snap, { width: 80, scope: "session", now: NOW });
  const others = snap.sessions.filter((s) => s.id !== snap.self && s.groups.length).length;
  assert.ok(others > 0);
  assert.match(plain(lines[0]), new RegExp(`this session · ${others} more \\(s\\)`));
});
