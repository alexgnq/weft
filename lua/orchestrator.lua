-- Orchestrator palette actions for Rex. See RECIPE.md ("Palette actions").
--
-- In ~/.config/rex/init.lua:
--   require("orchestrator").setup{ root = "~/code/rex-orchestrator" }
-- with ~/.config/rex/orchestrator.lua a symlink to this file.
--
-- Every action asks board/cli.js for data (JSON on stdout) and sends nothing to an agent until the
-- person picks something. A failure is raised as a plain message (error(msg, 0)), which Rex shows
-- to whoever ran the action; rex.log has no effect in the configuration file.

local M = {}

local SHELL = "com.superlogical.terminal.shell"
local LABEL = "orchestrator"
local NODE_MAJOR = 22

local DEFAULT_KEYS = {
  orchestrator_board = "cmd+shift+o",
  orchestrator_prs = "alt+cmd+k",
  orchestrator_answer = "cmd+shift+k",
}

-- Seconds per cli.js command. An action has 30 s in all, not counting time spent in a prompt.
local TIMEOUT = { snapshot = 15, question = 10, ci = 20, threads = 20 }
local DEFAULT_TIMEOUT = 10

local cfg = {}
local node_path -- found once, on first use

-- Helpers ------------------------------------------------------------------------------------

local function fail(msg)
  rex.log("warn", "orchestrator: " .. msg)
  error("Orchestrator: " .. msg, 0)
end

local function expand(path)
  if type(path) ~= "string" or path == "" then return nil end
  if path:sub(1, 1) == "~" then path = (os.getenv("HOME") or "") .. path:sub(2) end
  return (path:gsub("/+$", ""))
end

local function exists(path)
  local f = io.open(path, "r")
  if f then f:close() return true end
  return false
end

-- One line, at most n bytes, never cut inside a UTF-8 character.
local function clip(s, n)
  s = (tostring(s or ""):gsub("%s+", " "):gsub("^ ", ""):gsub(" $", ""))
  if #s <= n then return s end
  local cut = n
  while cut > 0 do
    local b = s:byte(cut + 1)
    if not b or b < 0x80 or b >= 0xC0 then break end
    cut = cut - 1
  end
  return s:sub(1, cut) .. "…"
end

local function lines(text)
  local out = {}
  for line in (tostring(text or "") .. "\n"):gmatch("(.-)\r?\n") do out[#out + 1] = line end
  return out
end

local function preview(text, count)
  local shown = {}
  for _, line in ipairs(lines(text)) do
    if line:match("%S") then shown[#shown + 1] = clip(line, 200) end
    if #shown == count then break end
  end
  return clip(table.concat(shown, " · "), 160)
end

-- Ask in the palette. Returns the answer, or nil when the person cancelled or nobody answered.
local function ask(kind, spec)
  local answer, why, detail = rex.ui[kind](spec)
  if answer ~= nil then return answer end
  if why == "cancelled" or why == "timeout" then return nil end
  local reasons = {
    busy = "the Rex app is already showing another prompt",
    no_client = "no Rex app is connected to show the prompt",
    unsupported = "the Rex app is too old to show prompts",
  }
  fail(reasons[why] or ("the prompt failed: " .. tostring(detail or why)))
end

-- Node -----------------------------------------------------------------------------------------

local function major(path)
  local r = rex.exec({ path, "--version" }, { timeout = 5 })
  if r and r.ok then return tonumber((r.stdout or ""):match("^v(%d+)")) end
end

local function shell_out(script)
  local r = rex.exec({ "/bin/sh", "-c", script }, { timeout = 5 })
  if r and r.ok then return r.stdout or "" end
  return ""
end

-- opts.node, else the first node 22+ of: PATH, Homebrew, /usr/local, the newest nvm install.
local function find_node()
  if node_path then return node_path end
  if cfg.node then
    local m = major(cfg.node)
    if not m then fail("node = " .. cfg.node .. " doesn't run") end
    if m < NODE_MAJOR then fail(cfg.node .. " is node " .. m .. "; the board needs " .. NODE_MAJOR .. "+") end
    node_path = cfg.node
    return node_path
  end
  local candidates = {}
  local on_path = shell_out("command -v node"):match("^%s*(/%S+)")
  if on_path then candidates[#candidates + 1] = on_path end
  candidates[#candidates + 1] = "/opt/homebrew/bin/node"
  candidates[#candidates + 1] = "/usr/local/bin/node"
  local nvm, best = nil, -1
  for path in shell_out('ls -1d "$HOME"/.nvm/versions/node/v*/bin/node 2>/dev/null'):gmatch("[^\n]+") do
    local a, b, c = path:match("/v(%d+)%.(%d+)%.(%d+)/bin/node$")
    if a then
      local v = tonumber(a) * 1e6 + tonumber(b) * 1e3 + tonumber(c)
      if v > best then nvm, best = path, v end
    end
  end
  if nvm then candidates[#candidates + 1] = nvm end
  for _, path in ipairs(candidates) do
    if exists(path) then
      local m = major(path)
      if m and m >= NODE_MAJOR then
        node_path = path
        return node_path
      end
    end
  end
  fail("no node " .. NODE_MAJOR .. "+ found; pass node = \"/abs/path/to/node\" to setup")
end

-- cli.js ---------------------------------------------------------------------------------------

local function cli(...)
  local args = { ... }
  local cmd = args[1]
  local node = find_node()
  local argv = { node, cfg.root .. "/board/cli.js" }
  for _, a in ipairs(args) do argv[#argv + 1] = tostring(a) end
  local dir = node:match("^(.*)/[^/]+$") or "/usr/bin"
  local path = dir .. ":/opt/homebrew/bin:/usr/local/bin:" .. (os.getenv("PATH") or "/usr/bin:/bin")
  local seconds = TIMEOUT[cmd] or DEFAULT_TIMEOUT
  local r, err = rex.exec(argv, { cwd = cfg.root, timeout = seconds, env = { PATH = path } })
  if r == nil then fail("couldn't run cli.js " .. cmd .. ": " .. tostring(err)) end
  if r.timed_out then fail("cli.js " .. cmd .. " took longer than " .. seconds .. " s") end
  local data
  if (r.stdout or ""):match("%S") then data = rex.json.decode(r.stdout) end
  if type(data) == "table" and data.error then fail(tostring(data.error)) end
  if not r.ok then
    local why = (r.stderr or ""):match("[^\n]*%S[^\n]*") or ("exit status " .. tostring(r.code))
    fail("cli.js " .. cmd .. " failed: " .. clip(why, 200))
  end
  if type(data) ~= "table" then fail("cli.js " .. cmd .. " printed no JSON") end
  return data
end

-- Snapshot -------------------------------------------------------------------------------------

local function same_session(a, b)
  if type(a) ~= "string" or type(b) ~= "string" then return false end
  if a == b then return true end
  if #a > #b then a, b = b, a end
  return #a >= 4 and b:sub(-#a) == a
end

-- Sessions with the action's own first, then in the snapshot's order.
local function sessions(snap, ctx)
  local first, rest = {}, {}
  for _, s in ipairs(snap.sessions or {}) do
    if same_session(s.id, ctx.session_id) then first[#first + 1] = s else rest[#rest + 1] = s end
  end
  for _, s in ipairs(rest) do first[#first + 1] = s end
  return first
end

local function group_name(g)
  if g.key == "other" or not g.block then return "Other PRs" end
  return g.name or g.app or "Agent"
end

local function is_open(pr)
  return pr.state ~= "MERGED" and pr.state ~= "CLOSED" and pr.column ~= "done"
end

local function ci_failed(pr)
  return is_open(pr) and (pr.checks == "FAILURE" or pr.checks == "ERROR")
end

local function has_threads(pr)
  return is_open(pr) and (tonumber(pr.threads) or 0) > 0
end

local COLUMN = { needs = "Needs you", review = "In review", ready = "Ready", done = "Done" }
local CHECKS = {
  SUCCESS = "CI ✓", FAILURE = "CI ✗", ERROR = "CI ✗", PENDING = "CI …", EXPECTED = "CI …",
}

local function pr_title(pr)
  return string.format("%s #%s %s", pr.repo or "?", tostring(pr.number or "?"), pr.title or "")
end

local function pr_detail(pr)
  local parts = {}
  if pr.state == "MERGED" then parts[1] = "Merged"
  elseif pr.state == "CLOSED" then parts[1] = "Closed"
  else parts[1] = COLUMN[pr.column] or pr.column end
  if pr.draft then parts[#parts + 1] = "draft" end
  if is_open(pr) and CHECKS[pr.checks or ""] then parts[#parts + 1] = CHECKS[pr.checks] end
  local n = tonumber(pr.threads) or 0
  if is_open(pr) and n > 0 then parts[#parts + 1] = n == 1 and "1 thread" or (n .. " threads") end
  return table.concat(parts, " · ")
end

-- Every PR on the board as { pr, group, session }: open ones first, each in the board's order.
local function all_prs(snap, ctx)
  local open, closed = {}, {}
  for _, s in ipairs(sessions(snap, ctx)) do
    for _, g in ipairs(s.groups or {}) do
      for _, pr in ipairs(g.prs or {}) do
        local entry = { pr = pr, group = g, session = s }
        if is_open(pr) then open[#open + 1] = entry else closed[#closed + 1] = entry end
      end
    end
  end
  for _, e in ipairs(closed) do open[#open + 1] = e end
  return open
end

-- Returns the picked { pr, group, session }, or nil and how many PRs there were to pick from.
local function pick_pr(snap, ctx, title, keep)
  local entries, items = {}, {}
  local several = #(snap.sessions or {}) > 1
  for _, e in ipairs(all_prs(snap, ctx)) do
    if not keep or keep(e.pr) then
      local id = tostring(#items + 1)
      entries[id] = e
      local who = group_name(e.group)
      if several then who = (e.session.label or e.session.id or "?") .. " · " .. who end
      items[#items + 1] = {
        id = id,
        title = clip(pr_title(e.pr), 120),
        subtitle = clip(e.pr.reason and (who .. " · " .. e.pr.reason) or who, 120),
        detail = pr_detail(e.pr),
        icon = "branch",
      }
    end
  end
  if #items == 0 then return nil, 0 end
  local id = ask("pick", { title = title, placeholder = "Filter pull requests", items = items })
  return id and entries[id], #items
end

-- Sending a message (CI failure, review threads) ---------------------------------------------

local KINDS = {
  ci = { what = "CI failure", none = "no open PR has failing CI", keep = ci_failed },
  threads = { what = "review threads", none = "no open PR has unresolved review threads", keep = has_threads },
}

local function short_ref(url)
  local repo, n = tostring(url):match("github%.com/[^/]+/([^/]+)/pull/(%d+)")
  return repo and (repo .. " #" .. n) or tostring(url)
end

local function outbox_file(text)
  local dir = (os.getenv("HOME") or "") .. "/.config/rex/orchestrator"
  rex.exec({ "/bin/mkdir", "-p", dir }, { timeout = 5 })
  local file = string.format("%s/outbox-%d-%d.txt", dir, os.time(), math.random(100000, 999999))
  local f, err = io.open(file, "w")
  if not f then fail("couldn't write " .. file .. ": " .. tostring(err)) end
  f:write(text)
  f:close()
  return file
end

-- The first item is what Return picks: the PR's own agent, or, when it isn't running, an item
-- that sends nothing, so a quick Return never reaches another agent.
local function recipient_items(to)
  local items = {}
  if not (to[1] and to[1].owner) then
    items[1] = { id = "none", title = "Nobody yet", subtitle = "The PR's agent isn't running: pick one below", icon = "person" }
  end
  for i, t in ipairs(to) do
    local sub = t.app or ""
    if t.owner then sub = sub == "" and "the PR's agent" or (sub .. " · the PR's agent") end
    items[#items + 1] = { id = "to:" .. i, title = t.name or t.block, subtitle = sub, icon = "person" }
  end
  return items
end

-- A floating layer runs the editor on the message, then asks in the terminal before sending.
local EDIT_SCRIPT = [[
f=$1; node=$2; cli=$3; block=$4; name=$5; ed=${6:-${VISUAL:-${EDITOR:-vi}}}
$ed "$f" || { echo "The editor failed; nothing was sent. The text is in $f"; sleep 4; exit 1; }
printf 'Send this to %s? [y/N] ' "$name"
read -r a
case "$a" in
  y|Y|yes|Yes)
    if out=$("$node" "$cli" send "$block" "$f"); then rm -f "$f"; exit 0; fi
    echo "$out"; echo "Not sent. The text is in $f"; sleep 6; exit 1 ;;
  *) echo "Not sent. The text is in $f"; sleep 2 ;;
esac
]]

local function edit_then_send(ctx, file, target)
  local _, err = rex.session.new_layer{
    bounds = { 0.1, 0.1, 0.8, 0.8 },
    focus = true,
    layout = rex.layout.block{
      flavor = SHELL,
      options = {
        cwd = cfg.root,
        command = {
          "/bin/sh", "-c", EDIT_SCRIPT, "sh", file, find_node(), cfg.root .. "/board/cli.js",
          target.block, target.name or target.block, cfg.editor or "",
        },
      },
    },
  }
  if err ~= nil then fail("couldn't open the editor: " .. tostring(err) .. ". The text is in " .. file) end
  return { editing = file, to = target.block, name = target.name }
end

local function send_flow(ctx, kind, url)
  local k = KINDS[kind]
  if not url or url == "" then
    local e, count = pick_pr(cli("snapshot"), ctx, "Send " .. k.what .. " for…", k.keep)
    if count == 0 then fail(k.none) end
    if not e then return nil end
    url = e.pr.url
  end
  local msg = cli(kind, url)
  local text, to = msg.text, msg.to or {}
  if type(text) ~= "string" or not text:match("%S") then fail("cli.js " .. kind .. " returned no message") end
  if #to == 0 then fail("no agent in this session to send it to") end

  local items = recipient_items(to)
  items[#items + 1] = {
    id = "edit", title = "Edit first…", subtitle = preview(text, 2),
    detail = #lines(text) .. " lines", icon = "document",
  }
  local choice = ask("pick", {
    title = "Send " .. k.what .. ": " .. short_ref(url),
    placeholder = "Who gets it? " .. preview(text, 1),
    confirm = "Send",
    items = items,
  })
  if not choice then return nil end

  if choice == "edit" then
    local again = ask("pick", {
      title = "After editing, send " .. short_ref(url) .. " to…",
      placeholder = "Who gets it?",
      confirm = "Edit",
      items = recipient_items(to),
    })
    if not again or again == "none" then return nil end
    local target = to[tonumber(again:match("^to:(%d+)$"))]
    return edit_then_send(ctx, outbox_file(text), target)
  end

  if choice == "none" then return nil end
  local target = to[tonumber(choice:match("^to:(%d+)$"))]
  local file = outbox_file(text)
  local ok, err = pcall(cli, "send", target.block, file) -- no prompt inside, so pcall is fine
  os.remove(file)
  if not ok then error(err, 0) end
  return { sent = kind, url = url, to = target.block, name = target.name }
end

-- Answer -------------------------------------------------------------------------------------

local function first_asking(snap, ctx)
  for _, s in ipairs(sessions(snap, ctx)) do
    for _, g in ipairs(s.groups or {}) do
      if g.block and g.state == "blocked" then return g end
    end
  end
end

local function answer_flow(ctx, block)
  if not block or block == "" then
    local g = first_asking(cli("snapshot"), ctx)
    if not g then fail("no agent is asking right now") end
    block = g.block
  end
  for _ = 1, 5 do
    local q = cli("question", block)
    local name = q.name or q.app or "the agent"
    local items = {}
    for _, o in ipairs(q.options or {}) do
      items[#items + 1] = {
        id = "opt:" .. tostring(o.n), title = tostring(o.n) .. ". " .. tostring(o.label or ""),
        detail = o.selected and "selected" or nil,
      }
    end
    items[#items + 1] = { id = "type", title = "Type an answer…", icon = "plus" }
    items[#items + 1] = { id = "goto", title = "Go to the agent", icon = "terminal" }
    items[#items + 1] = { id = "again", title = "Read the screen again", icon = "clock" }

    local question = q.msg
    if not question or not question:match("%S") then
      local screen = lines(q.screen)
      for i = #screen, 1, -1 do
        if screen[i]:match("%S") then question = screen[i] break end
      end
    end
    local choice = ask("pick", {
      title = clip(question or (name .. " asks"), 200),
      placeholder = "Answer " .. name .. (q.app and (" (" .. q.app .. ")") or ""),
      items = items,
    })
    if not choice then return nil end

    local n = choice:match("^opt:(.+)$")
    if n then
      cli("answer", block, n)
      return { answered = block, option = tonumber(n) or n }
    elseif choice == "type" then
      local text = ask("input", {
        title = "Answer " .. name, placeholder = clip(question or "", 120), confirm = "Send",
      })
      if not text or not text:match("%S") then return nil end
      cli("say", block, text)
      return { answered = block, text = text }
    elseif choice == "goto" then
      cli("focus", block)
      return { focused = block }
    end
    -- "again": read the screen once more.
  end
  return nil
end

-- PRs ----------------------------------------------------------------------------------------

local function prs_flow(ctx)
  local snap = cli("snapshot")
  local e, count = pick_pr(snap, ctx, "Pull requests")
  if count == 0 then fail("no pull requests on the board yet") end
  if not e then return nil end
  local pr, g = e.pr, e.group
  local items = { { id = "open", title = "Open in browser", subtitle = pr.url, icon = "globe" } }
  if g.block then
    items[#items + 1] = { id = "goto", title = "Go to " .. group_name(g), subtitle = g.app, icon = "terminal" }
  end
  if ci_failed(pr) then
    items[#items + 1] = { id = "ci", title = "Send CI failure…", icon = "code" }
  end
  if has_threads(pr) then
    items[#items + 1] = { id = "threads", title = "Send review threads…", subtitle = pr_detail(pr), icon = "code" }
  end
  items[#items + 1] = {
    id = "hide", title = "Hide from " .. (e.session.label or "this session"), icon = "tag",
  }
  local choice = ask("pick", { title = clip(pr_title(pr), 200), placeholder = pr_detail(pr), items = items })
  if not choice then return nil end

  if choice == "open" then
    local r, err = rex.exec({ "/usr/bin/open", pr.url }, { timeout = 5 })
    if not r or not r.ok then fail("couldn't open " .. pr.url .. ": " .. tostring(err or (r and r.stderr))) end
    return { opened = pr.url }
  elseif choice == "goto" then
    cli("focus", g.block)
    return { focused = g.block }
  elseif choice == "hide" then
    cli("hide", e.session.id, pr.url)
    return { hidden = pr.url, session = e.session.id }
  end
  return send_flow(ctx, choice, pr.url)
end

-- Board pane ---------------------------------------------------------------------------------

local function board_flow(ctx)
  local list, err = rex.session.list_blocks{}
  if list == nil then fail("couldn't list this session's blocks: " .. tostring(err)) end
  for _, b in ipairs(list.blocks or {}) do
    if b.placement == "placed" and tostring(b.label or ""):lower() == LABEL then
      local _, ferr = rex.session.focus_block{ block_id = b.block_id }
      if ferr ~= nil then fail("couldn't focus the board: " .. tostring(ferr)) end
      return { block_id = b.block_id, focused = true }
    end
  end
  local split, serr = rex.session.new_split{
    anchor_id = ctx.block_id,
    direction = "horizontal",
    side = "after",
    ratio = 0.7,
    focus = true,
    layout = rex.layout.block{
      flavor = SHELL,
      label = LABEL,
      options = { cwd = cfg.root, command = { find_node(), cfg.root .. "/board/board.js" } },
    },
  }
  if split == nil then fail("couldn't open the board: " .. tostring(serr)) end
  return { block_id = split.block_ids and split.block_ids[1], opened = true }
end

-- Setup --------------------------------------------------------------------------------------

local function guarded(flow)
  return function(ctx, args)
    if cfg.problem then fail(cfg.problem) end
    return flow(ctx or {}, args or {})
  end
end

function M.setup(opts)
  opts = opts or {}
  cfg = { root = expand(opts.root), node = expand(opts.node), editor = opts.editor }
  node_path = nil
  math.randomseed(os.time())
  if not cfg.root then
    cfg.problem = "setup needs root = \"/path/to/rex-orchestrator\""
  elseif not exists(cfg.root .. "/board/cli.js") then
    cfg.problem = "no board/cli.js under root = " .. cfg.root
  end

  rex.action{
    name = "orchestrator_board", title = "Orchestrator: Open Board", category = "Orchestrator",
    description = "Open the PR board beside this pane, or go to it when it's open.",
    keywords = "pr pull request agents board kanban",
    run = guarded(board_flow),
  }
  rex.action{
    name = "orchestrator_prs", title = "Orchestrator: Pull Requests…", category = "Orchestrator",
    description = "Pick a PR on the board: open it, go to its agent, send it CI failures or threads, hide it.",
    keywords = "pr pull request github open hide",
    run = guarded(prs_flow),
  }
  rex.action{
    name = "orchestrator_answer", title = "Orchestrator: Answer Agent…", category = "Orchestrator",
    description = "Answer an agent that asks: pick one of its choices or type a reply.",
    keywords = "agent ask question reply blocked permission",
    args = { block = "string?" },
    run = guarded(function(ctx, args) return answer_flow(ctx, args.block) end),
  }
  rex.action{
    name = "orchestrator_ci", title = "Orchestrator: Send CI Failure…", category = "Orchestrator",
    description = "Send a PR's failing checks and log excerpts to an agent.",
    keywords = "ci checks failed actions log fix",
    args = { url = "string?" },
    run = guarded(function(ctx, args) return send_flow(ctx, "ci", args.url) end),
  }
  rex.action{
    name = "orchestrator_threads", title = "Orchestrator: Send Review Threads…", category = "Orchestrator",
    description = "Send a PR's unresolved review threads to an agent.",
    keywords = "review comments threads unresolved fix",
    args = { url = "string?" },
    run = guarded(function(ctx, args) return send_flow(ctx, "threads", args.url) end),
  }

  if opts.keys ~= false then
    local keys = {}
    for name, key in pairs(DEFAULT_KEYS) do keys[name] = key end
    if type(opts.keys) == "table" then
      for name, key in pairs(opts.keys) do keys[name] = key end
    end
    for name, key in pairs(keys) do
      if key then rex.bind(key, name) end
    end
  end
end

return M
