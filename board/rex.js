// The only module that talks to Rex, through the `rex` CLI. Reading is one `rex do` call a tick: a Lua
// script that walks every session and returns its blocks, each terminal's foreground process, title
// and program status records. Writing (paste, keys, focus) happens only when the person asks.
//
// Every call passes --autostart=false: the board never starts a Rex server of its own.

import { execFile } from "node:child_process";
import { accessSync, constants } from "node:fs";
import { homedir } from "node:os";
import { join, delimiter } from "node:path";

export const TERMINAL = "com.superlogical.terminal";
const APP_BIN = "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex";

// REX_BIN, else `rex` on PATH, else the copy inside the Mac app.
export function findBin(env = process.env) {
  if (env.REX_BIN) return env.REX_BIN;
  for (const dir of String(env.PATH ?? "").split(delimiter).filter(Boolean)) {
    try { accessSync(join(dir, "rex"), constants.X_OK); return join(dir, "rex"); } catch {}
  }
  return join(env.HOME || homedir(), APP_BIN);
}

// A session's short id, as `rex ls` shows it: "session:01a2…-…a1b2c3" -> "a1b2c3".
export const shortId = (id) => String(id ?? "").replace(/^[a-z]+:/, "").replace(/-/g, "").slice(-6);
// Whether `id` (full, or a suffix as rex accepts) names `full`.
export const sameId = (id, full) => Boolean(id && full) && (id === full || String(full).endsWith(String(id)));

// Every session, block, process, title and status record, in one script. A table that is empty
// comes back from Lua as {} rather than [], so normalizeWorld treats both alike.
export const WORLD_LUA = `
local T = "${TERMINAL}"
local st = rex.call("server.status", {}) or {}
local out = { host = st.host_id, sessions = {} }
local list = rex.call("session.list", {}) or {}
for _, s in ipairs(list.sessions or {}) do
  local sess = { id = s.session_id, label = s.label, blocks = {} }
  -- A script sees a session's blocks only once it is attached to it.
  rex.session.attach{ session_id = s.session_id }
  local lb = rex.call("session.list_blocks", { session_id = s.session_id }) or {}
  for _, b in ipairs(lb.blocks or {}) do
    local blk = { id = b.block_id, label = b.label, creator = b.creator_name, flavor = b.flavor,
      host = b.host_id, window = b.window_id, records = {} }
    if b.creator_name == T and b.block_id then
      local function m(name) return rex.call("block.method", { session_id = s.session_id, block_id = b.block_id, method = name }) end
      local p = m("process")
      local fg = p and p.foreground
      if fg then blk.process = { pid = fg.pid, name = fg.name, argv0 = fg.argv0, cwd = fg.cwd, script = fg.script } end
      local t = m("title")
      blk.title = t and t.title
      local ps = m("program_status")
      for _, r in ipairs((ps and ps.records) or {}) do
        table.insert(blk.records, { id = r.id, app = r.app, effective_app = r.effective_app, state = r.state,
          kind = r.kind, msg = r.msg, title = r.title, updated_at = r.updated_at })
      end
    end
    table.insert(sess.blocks, blk)
  end
  table.insert(out.sessions, sess)
end
return out
`;

const list = (x) => (Array.isArray(x) ? x : []);

// The script's result -> { host, sessions: [{ id, short, label, blocks: [{ id, session, label, window,
// host, local, terminal, process, title, records }] }] }.
export function normalizeWorld(raw) {
  const host = raw?.host ?? null;
  return {
    host,
    sessions: list(raw?.sessions).map((s) => ({
      id: s.id,
      short: shortId(s.id),
      label: s.label ?? "",
      blocks: list(s.blocks).filter((b) => b?.id).map((b) => ({
        id: b.id,
        session: s.id,
        label: b.label ?? "",
        window: b.window ?? null,
        host: b.host ?? null,
        // A block on another machine sees other files: its folders mean nothing here.
        local: !host || !b.host || b.host === host,
        terminal: b.creator === TERMINAL,
        process: b.process ?? null,
        title: b.title ?? "",
        records: list(b.records),
      })),
    })),
  };
}

function run(bin, args, { input, timeout = 15000, maxBuffer = 256 * 1024 * 1024 } = {}) {
  return new Promise((resolve) => {
    const child = execFile(bin, args, { timeout, maxBuffer, encoding: "utf8" }, (err, stdout, stderr) => {
      resolve({ code: err ? (typeof err.code === "number" ? err.code : 1) : 0, stdout: stdout ?? "", stderr: stderr || (err && !stderr ? String(err.message) : "") });
    });
    if (input !== undefined) child.stdin.end(input);
  });
}

const firstLine = (s) => String(s ?? "").trim().split("\n")[0];

// stats: { processes } is counted per process started.
export function createRex({ bin = findBin(), exec = run, stats = { processes: 0 } } = {}) {
  const rex = async (args, opts) => {
    stats.processes++;
    const r = await exec(bin, ["--autostart=false", ...args], opts);
    if (r.code !== 0) throw new Error(firstLine(r.stderr) || `rex ${args[0]} failed`);
    return r.stdout;
  };
  const lua = async (code, { session, args } = {}) => {
    const out = await rex(["do", ...(session ? ["-s", session] : []), "-e", code, ...(args ? ["--args", "-"] : []), "--json"], { input: args ? JSON.stringify(args) : undefined });
    return out.trim() ? JSON.parse(out) : null;
  };
  // Presses keys with `rex send-key`, which encodes each for the terminal's current modes: one
  // process per key, 50 ms apart, as agents that read a whole chunk as one key see "down down enter"
  // in one write as nothing they know.
  const keys = async (session, block, list) => {
    for (const [i, key] of list.entries()) {
      if (i) await new Promise((r) => setTimeout(r, 50));
      await rex(["send-key", "-s", session, "-b", block, key]);
    }
  };
  return {
    stats,
    bin,
    // One call: everything the board needs to know about Rex.
    async world() {
      return normalizeWorld(JSON.parse(await rex(["do", "-", "--json"], { input: WORLD_LUA })));
    },
    // A terminal's whole scrollback, unwrapped, cut to its last `lines` lines.
    async capture(block, lines) {
      const text = await rex(["capture", "-b", block, "--format", "text", "--unwrap", "--trim"], { timeout: 30000 });
      const all = text.replace(/\n+$/, "").split("\n");
      return all.slice(-lines).join("\n");
    },
    // Pastes text as one paste (bracketed when the program asks for it, so newlines don't submit),
    // then presses Enter.
    async say(session, block, text) {
      await lua(`
        local _, err = rex.call("block.event", { session_id = rex.args.session, block_id = rex.args.block,
          event = { type = "paste", payload = { text = rex.args.text } } })
        if err ~= nil then error(err, 0) end
        return true`, { session, args: { session, block, text: String(text) } });
      await new Promise((r) => setTimeout(r, 50));
      await keys(session, block, ["enter"]);
    },
    keys,
    // Focuses the block (its window becomes the active one) and asks the Rex app to show its session.
    focus: (session, block, window, client = process.env.REX_CLIENT) => lua(`
      local a = rex.args
      -- A script can act on a session's blocks only once it is attached to it.
      rex.session.attach{ session_id = a.session }
      local ok, err = rex.call("session.focus_block", { session_id = a.session, block_id = a.block })
      if not ok then error(err, 0) end
      local ids = {}
      if a.client then table.insert(ids, a.client) else
        for _, c in ipairs((rex.call("client.list", {}) or {}).clients or {}) do
          if c.info and c.info.kind == "app" then table.insert(ids, c.client_id) end
        end
      end
      for _, id in ipairs(ids) do
        rex.call("client.perform", { client_id = id, action = "session.select",
          args = { session_id = a.session, window_id = a.window } })
      end
      return #ids`, { session, args: { session, block, window: window ?? undefined, client: client || undefined } }),
  };
}
