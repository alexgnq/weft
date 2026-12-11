#!/usr/bin/env node
// The board pane: a terminal program in a Rex pane. It ticks the engine (every 5 s, and on `r`),
// draws the snapshot with view.js on the alternate screen, takes keys (RECIPE "Board pane keys"), and
// writes program status records (OSC 7501) so PRs that need you show in Rex's Activity sidebar.
//
//   node board/board.js [--demo] [--mode list|kanban] [--scope all|session]
//   node board/board.js --demo --once --width 50 [--height 30] [--select n]   one frame on stdout, then exit
//
// --demo draws a made-up board and needs neither Rex nor GitHub; it writes no status records.

import { spawn } from "node:child_process";
import { accessSync, constants } from "node:fs";
import { homedir } from "node:os";
import { join, delimiter } from "node:path";
import { fileURLToPath } from "node:url";
import { render, statusReports, demoSnapshot, osc7501 } from "./view.js";

const TICK_MS = 5000;
const FRAME_MS = 500; // the spinner's step; a frame is written only when it changed
const FLASH_MS = 3000;
const CLI = fileURLToPath(new URL("./cli.js", import.meta.url));

function parseArgs(argv) {
  const o = { demo: false, once: false, width: 0, height: 0, mode: "list", scope: null, select: -1 };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    const val = () => (a.includes("=") ? a.slice(a.indexOf("=") + 1) : argv[++i]);
    if (a === "--demo") o.demo = true;
    else if (a === "--once") o.once = true;
    else if (a.startsWith("--width")) o.width = Number(val());
    else if (a.startsWith("--height")) o.height = Number(val());
    else if (a.startsWith("--mode")) o.mode = val() === "kanban" ? "kanban" : "list";
    else if (a.startsWith("--scope")) o.scope = val() === "session" ? "session" : "all";
    else if (a.startsWith("--select")) o.select = Number(val());
  }
  return o;
}

// The rex binary: rex.js's findBin when it's there, else the same lookup here.
async function rexBin() {
  try {
    const rex = await import("./rex.js");
    if (typeof rex.findBin === "function") return rex.findBin();
  } catch {}
  if (process.env.REX_BIN) return process.env.REX_BIN;
  for (const dir of String(process.env.PATH ?? "").split(delimiter).filter(Boolean)) {
    try { accessSync(join(dir, "rex"), constants.X_OK); return join(dir, "rex"); } catch {}
  }
  return join(process.env.HOME || homedir(), "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex");
}

function once(opts) {
  const snapshot = demoSnapshot(Date.now());
  if (!opts.demo) {
    process.stderr.write("--once draws the made-up board only: use it with --demo\n");
    process.exit(2);
  }
  const view = { width: opts.width || process.stdout.columns || 50, height: opts.height, mode: opts.mode, scope: opts.scope ?? "all", now: snapshot.at + 20000 };
  // --select n: the n-th item selected, to see the highlight.
  const selected = opts.select >= 0 ? render(snapshot, view).items[opts.select]?.key ?? null : null;
  const { lines } = render(snapshot, { ...view, selected });
  process.stdout.write(`${lines.join("\n")}\n`);
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.once) return once(opts);
  if (!process.stdout.isTTY || !process.stdin.isTTY) {
    process.stderr.write("The board needs a terminal. For one frame on stdout: --demo --once --width 50\n");
    process.exit(2);
  }

  const out = process.stdout;
  const ui = { mode: opts.mode, scope: opts.scope ?? "all", selected: null, index: 0, scroll: 0, items: [], flash: null, flashUntil: 0, error: null };
  let snapshot = opts.demo ? demoSnapshot(Date.now()) : null;
  let engine = null;
  let records = null; // OSC 7501 records last written
  let lastFrame = "";
  let busy = false;
  let scopeSeen = false;
  const rex = opts.demo ? null : await rexBin();

  // --- The screen ---
  const enter = () => out.write("\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[H\x1b[2J");
  let restored = false;
  const restore = () => {
    if (restored) return;
    restored = true;
    // Records go with the board: blocked ones would go on exit anyway, done ones would stay.
    if (records) out.write(osc7501("state=clear"));
    out.write("\x1b[?2026l\x1b[0m\x1b[?7h\x1b[?25h\x1b[?1049l");
    try { process.stdin.setRawMode(false); } catch {}
  };
  const quit = (code = 0) => { restore(); process.exit(code); };

  function draw(force = false) {
    const now = Date.now();
    if (ui.flash && now > ui.flashUntil) ui.flash = null;
    const view = render(snapshot, {
      // One column short: Rex shows one column fewer than the pane reports, which cut the last character.
      width: Math.max(20, (out.columns || 50) - 1), height: out.rows || 24, mode: ui.mode, scope: ui.scope,
      selected: ui.selected, scroll: ui.scroll, now, flash: ui.flash, error: ui.error,
    });
    ui.items = view.items;
    ui.scroll = view.scroll;
    // Keep the selection on its item; if that went away, on the same place in the list.
    const at = ui.items.findIndex((i) => i.key === ui.selected);
    if (at >= 0) ui.index = at;
    else if (ui.items.length) {
      ui.index = Math.min(ui.index, ui.items.length - 1);
      ui.selected = ui.items[ui.index].key;
      return draw(force);
    } else ui.selected = null;
    const frame = view.lines.map((l) => `${l}\x1b[K`).join("\r\n");
    if (!force && frame === lastFrame) return;
    lastFrame = frame;
    out.write(`\x1b[?2026h\x1b[H${frame}\x1b[J\x1b[?2026l`);
  }

  const say = (text) => { ui.flash = text; ui.flashUntil = Date.now() + FLASH_MS; draw(); };

  // --- Data ---
  async function tick(force = false) {
    if (!engine || busy) return;
    busy = true;
    try {
      snapshot = (await engine.tick({ force })) ?? engine.snapshot() ?? snapshot;
      ui.error = snapshot?.error ?? null;
      // The scope is saved with the engine's state; --scope overrides it for this run.
      if (!scopeSeen && snapshot?.scope && !opts.scope) ui.scope = snapshot.scope;
      scopeSeen = true;
      const next = statusReports(records, snapshot);
      if (next.out.length) out.write(next.out.join(""));
      records = next.records;
    } catch (e) {
      ui.error = String(e?.message ?? e).split("\n")[0];
    } finally {
      busy = false;
    }
    draw();
  }

  // --- Actions: child processes that never block the board ---
  // Detached in its own process group, so it outlives the board; what it says on failure (cli.js's
  // { "error" } or rex's stderr) shows in the footer.
  function run(cmd, args, label, after) {
    if (opts.demo) return say(`demo: ${label}`);
    const child = spawn(cmd, args, { detached: true, stdio: ["ignore", "pipe", "pipe"] });
    let said = "";
    child.stdout.on("data", (d) => { said += d; });
    child.stderr.on("data", (d) => { said += d; });
    child.on("error", (e) => say(`${label}: ${e.code === "ENOENT" ? `${cmd} not found` : e.message}`));
    child.on("close", (code) => {
      if (code) {
        let why = said.trim().split("\n").pop() ?? "";
        try { why = JSON.parse(why).error ?? why; } catch {}
        say(`${label} failed${why ? `: ${why}` : ""}`);
      }
      after?.();
    });
  }
  const cli = (args, label, after) => run(process.execPath, [CLI, ...args], label, after);
  const rexDo = (action, args, label) => run(rex, ["--autostart=false", "do", action, ...args], label);

  const groups = () => (snapshot?.sessions ?? []).flatMap((s) => (s.groups ?? []).map((g) => ({ s, g })));
  const groupOf = (item) => groups().find(({ s, g }) => s.id === item.session && g.key === item.group)?.g;

  function answer(item) {
    const g = item && groupOf(item);
    if (g?.block && g.state === "blocked" && !g.ended) return rexDo("orchestrator_answer", [`block=${g.block}`], "Answer");
    // The agent that has waited longest, anywhere.
    const asking = groups().filter(({ g }) => g.state === "blocked" && !g.ended && g.block).sort((a, b) => (a.g.since ?? Infinity) - (b.g.since ?? Infinity));
    if (!asking.length) return say("No agent is asking you anything");
    rexDo("orchestrator_answer", [`block=${asking[0].g.block}`], "Answer");
  }

  // c and t: the selected PR, or the first of the selected agent's PRs it applies to.
  function round(item, kind) {
    const fits = (p) => (p.state ?? "OPEN") === "OPEN" && (kind === "ci" ? ["FAILURE", "ERROR"].includes(p.checks) : p.threads > 0);
    let url = null;
    if (item?.kind === "pr") url = fits(groupOf(item)?.prs?.find((p) => p.url === item.url) ?? item) ? item.url : null;
    else if (item?.kind === "group") url = groupOf(item)?.prs?.find(fits)?.url ?? null;
    if (!url) return say(kind === "ci" ? "Select a PR whose CI failed" : "Select a PR with open review threads");
    rexDo(kind === "ci" ? "orchestrator_ci" : "orchestrator_threads", [`url=${url}`], kind === "ci" ? "Send CI failure" : "Send threads");
  }

  function key(k) {
    const item = ui.items[ui.index] ?? null;
    const move = (d) => {
      if (!ui.items.length) return;
      ui.index = Math.max(0, Math.min(ui.items.length - 1, ui.index + d));
      ui.selected = ui.items[ui.index].key;
      draw();
    };
    switch (k) {
      case "\x1b[A": case "\x1bOA": case "k": return move(-1);
      case "\x1b[B": case "\x1bOB": case "j": return move(1);
      case "\x1b[5~": return move(-10);
      case "\x1b[6~": return move(10);
      case "g": case "\x1b[H": return move(-Infinity);
      case "G": case "\x1b[F": return move(Infinity);
      case "\r": case "\n":
        if (item?.kind === "pr") return run(process.platform === "darwin" ? "open" : "xdg-open", [item.url], "Open");
        if (item?.block) return cli(["focus", item.block], "Go to the agent");
        return;
      case "a": return answer(item);
      case "c": return round(item, "ci");
      case "t": return round(item, "threads");
      case "x":
        if (item?.kind !== "pr") return say("Select a PR to hide");
        return cli(["hide", item.session, item.url], "Hide", () => tick());
      case "u":
        if (!item) return;
        return cli(["unhide", item.session], "Show hidden", () => tick());
      case "K": ui.mode = ui.mode === "kanban" ? "list" : "kanban"; ui.scroll = 0; return draw();
      case "s":
        ui.scope = ui.scope === "session" ? "all" : "session";
        ui.scroll = 0;
        engine?.setScope?.(ui.scope).catch(() => {});
        return draw();
      case "r":
        if (opts.demo) return say("demo: nothing to refresh");
        say("Refreshing…");
        engine?.refresh?.();
        return tick(true);
      case "q": case "\x03": case "\x04": return quit(0);
    }
  }

  // Keys arrive raw; one read can hold several, escape sequences included.
  function keys(data) {
    const re = /\x1b\[[0-9;]*[~A-Za-z]|\x1bO[A-Za-z]|\x1b|[\s\S]/gu;
    for (const [k] of data.matchAll(re)) key(k);
  }

  process.on("SIGINT", () => quit(130));
  process.on("SIGTERM", () => quit(143));
  process.on("SIGHUP", () => quit(129));
  process.on("exit", restore);
  process.on("uncaughtException", (e) => { restore(); process.stderr.write(`${e?.stack ?? e}\n`); process.exit(1); });

  enter();
  process.stdin.setRawMode(true);
  process.stdin.setEncoding("utf8");
  process.stdin.on("data", keys);
  out.on("resize", () => draw(true));
  draw(true);

  if (!opts.demo) {
    try {
      const [{ createEngine }, { createRex }] = await Promise.all([import("./engine.js"), import("./rex.js")]);
      engine = createEngine({ rex: createRex({ bin: rex }) });
    } catch (e) {
      ui.error = `engine: ${String(e?.message ?? e).split("\n")[0]}`;
      draw();
    }
    tick();
    setInterval(() => tick(), TICK_MS);
  }
  setInterval(() => {
    if (opts.demo) snapshot.at = Date.now() - 20000;
    draw();
  }, FRAME_MS);
}

main();
