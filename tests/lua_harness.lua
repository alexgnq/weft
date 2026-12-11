-- Runs lua/orchestrator.lua against a stubbed `rex` global: luajit tests/lua_harness.lua
-- Each case scripts the palette answers and the JSON cli.js prints, then checks what was sent.

local here = arg[0]:match("^(.*)/tests/[^/]+$") or "."
package.path = here .. "/lua/?.lua;" .. package.path

-- A scratch root and HOME, so nothing touches the real ~/.config/rex.
local tmp = os.tmpname()
os.remove(tmp)
local root, home = tmp .. "/root", tmp .. "/home"
os.execute("mkdir -p '" .. root .. "/board' '" .. home .. "' '" .. tmp .. "/bin'")
local function touch(p) local f = assert(io.open(p, "w")) f:write("") f:close() end
touch(root .. "/board/cli.js")
local NODE20, NODE22 = tmp .. "/bin/node20", tmp .. "/bin/node22"
touch(NODE20)
touch(NODE22)

local real_getenv = os.getenv
os.getenv = function(k)
  if k == "HOME" then return home end
  return real_getenv(k)
end

-- Tiny JSON decoder (objects, arrays, strings with escapes, numbers, true/false/null).
local function decode(s)
  local i = 1
  local function ws() i = s:find("[^ \t\r\n]", i) or #s + 1 end
  local value
  local function str()
    local out = {}
    i = i + 1
    while true do
      local c = s:sub(i, i)
      if c == '"' then i = i + 1 return table.concat(out) end
      if c == "\\" then
        local e = s:sub(i + 1, i + 1)
        local map = { n = "\n", t = "\t", r = "\r", b = "\b", f = "\f" }
        if e == "u" then
          local cp = tonumber(s:sub(i + 2, i + 5), 16)
          if cp < 0x80 then out[#out + 1] = string.char(cp)
          elseif cp < 0x800 then out[#out + 1] = string.char(0xC0 + math.floor(cp / 64), 0x80 + cp % 64)
          else out[#out + 1] = string.char(0xE0 + math.floor(cp / 4096), 0x80 + math.floor(cp / 64) % 64, 0x80 + cp % 64) end
          i = i + 6
        else
          out[#out + 1] = map[e] or e
          i = i + 2
        end
      elseif c == "" then error("unterminated string")
      else out[#out + 1] = c i = i + 1 end
    end
  end
  function value()
    ws()
    local c = s:sub(i, i)
    if c == "{" then
      local t = {}
      i = i + 1 ws()
      if s:sub(i, i) == "}" then i = i + 1 return t end
      while true do
        ws()
        local k = str()
        ws() assert(s:sub(i, i) == ":") i = i + 1
        t[k] = value()
        ws()
        local d = s:sub(i, i) i = i + 1
        if d == "}" then return t end
        assert(d == ",", "bad object at " .. i)
      end
    elseif c == "[" then
      local t = {}
      i = i + 1 ws()
      if s:sub(i, i) == "]" then i = i + 1 return t end
      while true do
        local v = value()
        if v ~= nil then t[#t + 1] = v end
        ws()
        local d = s:sub(i, i) i = i + 1
        if d == "]" then return t end
        assert(d == ",", "bad array at " .. i)
      end
    elseif c == '"' then return str()
    elseif s:sub(i, i + 3) == "true" then i = i + 4 return true
    elseif s:sub(i, i + 4) == "false" then i = i + 5 return false
    elseif s:sub(i, i + 3) == "null" then i = i + 4 return nil
    else
      local num = s:match("^-?%d+%.?%d*[eE]?[-+]?%d*", i)
      if not num or num == "" then error("bad JSON at " .. i) end
      i = i + #num
      return tonumber(num)
    end
  end
  local ok, v = pcall(value)
  if not ok then return nil, v end
  return v
end

-- Canned cli.js output --------------------------------------------------------------------------

local SNAPSHOT = [[{
  "at": 1765400000000, "needs": 1, "asks": 1,
  "sessions": [
    { "id": "aaaa11", "label": "docs", "local": true, "notes": {},
      "groups": [
        { "key": "block:docs-1", "block": "block:docs-1", "name": "Write the guide", "app": "codex",
          "state": "blocked", "msg": "Run npm test?", "since": 1765399500000, "ended": false,
          "prs": [
            { "url": "https://github.com/octo/handbook/pull/12", "repo": "handbook", "owner": "octo",
              "number": 12, "title": "Add the guide", "column": "review", "reason": "Review required",
              "checks": "PENDING", "threads": 0, "state": "OPEN", "draft": true }
          ] } ] },
    { "id": "a1b2c3", "label": "billing", "local": true, "notes": { "hidden": 1 },
      "groups": [
        { "key": "block:01a2", "block": "block:01a2", "name": "Fix the billing export", "app": "claude-code",
          "state": "blocked", "msg": "Allow edit to api.ts?", "since": 1765399000000, "ended": false,
          "cwd": "/src/billing-api", "branch": "fix/export",
          "prs": [
            { "url": "https://github.com/acme/billing-api/pull/467", "repo": "billing-api", "owner": "acme",
              "number": 467, "title": "Fix export rounding", "branch": "fix/export", "column": "needs",
              "reason": "CI failed", "checks": "FAILURE", "threads": 2, "review": "REVIEW_REQUIRED",
              "draft": false, "state": "OPEN", "fixer": null },
            { "url": "https://github.com/acme/billing-api/pull/460", "repo": "billing-api", "owner": "acme",
              "number": 460, "title": "Old cleanup", "column": "done", "checks": "SUCCESS", "threads": 0,
              "state": "MERGED" }
          ] },
        { "key": "other", "block": null, "name": "Other PRs",
          "prs": [
            { "url": "https://github.com/acme/web/pull/9", "repo": "web", "owner": "acme", "number": 9,
              "title": "Bump deps", "column": "ready", "checks": "SUCCESS", "threads": 0, "state": "OPEN" }
          ] } ] } ]
}]]

local QUESTION = [[{ "name": "Fix the billing export", "app": "claude-code", "msg": "Allow edit to api.ts?",
  "screen": "Edit file api.ts\n│ 1. Yes\n│ 2. Yes, and don't ask again\n│ 3. No",
  "options": [ { "n": 1, "label": "Yes", "selected": true },
               { "n": 2, "label": "Yes, and don't ask again", "selected": false },
               { "n": 3, "label": "No", "selected": false } ] }]]

local CI = [[{ "text": "PR acme/billing-api#467 at 3f2c1a0\nFailed: test (ubuntu)\n\nexpected 1.25, got 1.2\n\nFind the cause, fix it, and push.",
  "to": [ { "block": "block:01a2", "name": "Fix the billing export", "app": "claude-code", "owner": true },
          { "block": "block:01b3", "name": "Review billing", "app": "codex" } ] }]]

local THREADS = [[{ "text": "PR acme/billing-api#467: 2 unresolved threads\napi.ts:42 octo: rounding?",
  "to": [ { "block": "block:01a2", "name": "Fix the billing export", "app": "claude-code", "owner": true } ] }]]

-- The stubbed rex --------------------------------------------------------------------------------

local S -- per-case state

local function reset(over)
  S = {
    actions = {}, binds = {}, logs = {}, execs = {}, cli = {}, prompts = {}, answers = {},
    versions = { [NODE20] = "v20.19.5\n", [NODE22] = "v22.21.1\n" },
    path_node = NODE20, nvm = "",
    blocks = { { block_id = "block:me", label = "zsh", placement = "placed" } },
    calls = {},
    out = {
      snapshot = { 0, SNAPSHOT }, question = { 0, QUESTION }, ci = { 0, CI }, threads = { 0, THREADS },
      answer = { 0, '{"ok":true}' }, say = { 0, '{"ok":true}' }, send = { 0, '{"ok":true}' },
      focus = { 0, '{"ok":true}' }, hide = { 0, '{"ok":true}' },
    },
  }
  for k, v in pairs(over or {}) do S[k] = v end
end

local function result(code, stdout, stderr)
  return { code = code, ok = code == 0, stdout = stdout or "", stderr = stderr or "", timed_out = false }
end

rex = {
  action = function(def) S.actions[def.name] = def end,
  bind = function(key, name) S.binds[#S.binds + 1] = { key = key, action = name } end,
  log = function(level, msg) S.logs[#S.logs + 1] = level .. ": " .. msg end,
  json = { decode = decode },
  layout = { block = function(t) return { block = t } end },
  ui = {
    pick = function(spec) S.prompts[#S.prompts + 1] = { kind = "pick", spec = spec }
      local a = table.remove(S.answers, 1)
      if type(a) == "table" and a.why then return nil, a.why, a.detail end
      if type(a) == "function" then return a(spec) end
      return a, a == nil and "cancelled" or nil
    end,
    input = function(spec) S.prompts[#S.prompts + 1] = { kind = "input", spec = spec }
      local a = table.remove(S.answers, 1)
      return a, a == nil and "cancelled" or nil
    end,
  },
  exec = function(argv, opts)
    S.execs[#S.execs + 1] = { argv = argv, opts = opts }
    if argv[2] == "--version" then
      local v = S.versions[argv[1]]
      if not v then return nil, "no such file: " .. argv[1] end
      return result(0, v)
    end
    if argv[1] == "/bin/sh" then
      if argv[3]:find("command %-v node") then return result(S.path_node and 0 or 1, (S.path_node or "") .. "\n") end
      if argv[3]:find("nvm") then return result(0, S.nvm) end
    end
    if argv[1] == "/bin/mkdir" then os.execute("mkdir -p '" .. argv[3] .. "'") return result(0) end
    if argv[1] == "/usr/bin/open" then return result(0) end
    if argv[2] and argv[2]:find("/board/cli%.js$") then
      local cmd = argv[3]
      local call = { unpack(argv, 3) }
      if cmd == "send" then -- read the file now: the module removes it afterwards
        local f = io.open(argv[5], "r")
        call.text = f and f:read("*a")
        if f then f:close() end
      end
      S.cli[#S.cli + 1] = call
      local o = S.out[cmd]
      if o.timeout then return { code = -1, ok = false, stdout = "", stderr = "", timed_out = true } end
      return result(o[1], o[2], o[3])
    end
    return nil, "unexpected exec " .. table.concat(argv, " ")
  end,
  session = {
    list_blocks = function() S.calls[#S.calls + 1] = { "list_blocks" } return { blocks = S.blocks } end,
    focus_block = function(a) S.calls[#S.calls + 1] = { "focus_block", a } return {} end,
    new_split = function(a) S.calls[#S.calls + 1] = { "new_split", a } return { block_ids = { "block:board" } } end,
    new_layer = function(a) S.calls[#S.calls + 1] = { "new_layer", a } return { layer_id = "layer:1" } end,
  },
}

-- Runner -----------------------------------------------------------------------------------------

local orchestrator = require("orchestrator")
local passed, failed = 0, 0

local function eq(a, b, what)
  if a ~= b then error((what or "value") .. ": expected " .. tostring(b) .. ", got " .. tostring(a), 2) end
end

local function setup(opts)
  opts = opts or {}
  if opts.root == nil then opts.root = root end
  if opts.node == nil and not opts.find then opts.node = NODE22 end
  opts.find = nil
  orchestrator.setup(opts)
end

local function run(name, args, ctx)
  local def = S.actions[name]
  return pcall(def.run, ctx or { session_id = "session:01a1-0000-a1b2c3", block_id = "block:me", origin = "palette" }, args or {})
end

local function case(title, fn)
  reset()
  local ok, err = pcall(fn)
  if ok then passed = passed + 1 print("ok   " .. title)
  else failed = failed + 1 print("FAIL " .. title .. "\n     " .. tostring(err)) end
end

local function item_ids(prompt)
  local ids = {}
  for _, it in ipairs(prompt.spec.items) do ids[#ids + 1] = type(it) == "table" and it.id or it end
  return table.concat(ids, ",")
end

-- Cases ------------------------------------------------------------------------------------------

case("setup defines five actions and binds the default keys", function()
  setup()
  for _, n in ipairs({ "orchestrator_board", "orchestrator_prs", "orchestrator_answer", "orchestrator_ci", "orchestrator_threads" }) do
    assert(S.actions[n], n .. " missing")
    assert(S.actions[n].title:find("^Orchestrator: "), n .. " title")
  end
  eq(S.actions.orchestrator_prs.title, "Orchestrator: Pull Requests…")
  eq(S.actions.orchestrator_answer.args.block, "string?")
  eq(S.actions.orchestrator_ci.args.url, "string?")
  eq(#S.binds, 3, "binds")
  local keys = {}
  for _, b in ipairs(S.binds) do keys[b.action] = b.key end
  eq(keys.orchestrator_board, "cmd+shift+o")
  eq(keys.orchestrator_prs, "alt+cmd+k")
  eq(keys.orchestrator_answer, "cmd+shift+k")
end)

case("keys: a table overrides and skips, false binds nothing", function()
  setup{ keys = { orchestrator_prs = false, orchestrator_ci = "cmd+shift+c" } }
  local keys = {}
  for _, b in ipairs(S.binds) do keys[b.action] = b.key end
  eq(keys.orchestrator_prs, nil)
  eq(keys.orchestrator_ci, "cmd+shift+c")
  eq(keys.orchestrator_answer, "cmd+shift+k")
  reset()
  setup{ keys = false }
  eq(#S.binds, 0, "binds")
end)

case("a missing root is a clear error, not a traceback", function()
  setup{ root = "/nowhere/rex-orchestrator" }
  local ok, err = run("orchestrator_prs")
  eq(ok, false)
  eq(err, "Orchestrator: no board/cli.js under root = /nowhere/rex-orchestrator")
  reset()
  orchestrator.setup{}
  ok, err = run("orchestrator_board")
  assert(not ok and err:find("setup needs root"), err)
end)

case("node: skips a too-old node on PATH and takes the newest nvm one", function()
  S.path_node = NODE20
  S.nvm = tmp .. "/bin/v20.1.0/bin/node\n" .. tmp .. "/bin/v22.3.0/bin/node\n"
  local nvm22 = tmp .. "/bin/v22.3.0/bin/node"
  os.execute("mkdir -p '" .. tmp .. "/bin/v22.3.0/bin'")
  touch(nvm22)
  S.versions[nvm22] = "v22.3.0\n"
  setup{ find = true }
  S.answers = { nil }
  local ok, err = run("orchestrator_prs")
  assert(ok, err)
  eq(S.execs[#S.execs].argv[1], nvm22, "node used for cli.js")
  local lead = tmp .. "/bin/v22.3.0/bin:"
  eq(S.execs[#S.execs].opts.env.PATH:sub(1, #lead), lead, "node's dir leads PATH")
end)

case("node: none found says how to fix it", function()
  S.path_node = nil
  S.versions = {}
  setup{ find = true }
  local ok, err = run("orchestrator_prs")
  eq(ok, false)
  assert(err:find("pass node = "), err)
end)

case("board: opens a labelled split to the right at 30%", function()
  setup()
  local ok, res = run("orchestrator_board")
  assert(ok, res)
  local split = S.calls[2]
  eq(split[1], "new_split")
  eq(split[2].anchor_id, "block:me")
  eq(split[2].direction, "horizontal")
  eq(split[2].side, "after")
  eq(split[2].ratio, 0.7)
  eq(split[2].layout.block.flavor, "com.superlogical.terminal.shell")
  eq(split[2].layout.block.label, "orchestrator")
  eq(split[2].layout.block.options.command[1], NODE22)
  eq(split[2].layout.block.options.command[2], root .. "/board/board.js")
  eq(#S.calls, 2, "list and split only")
  eq(res.block_id, "block:board")
end)

case("board: focuses the open one instead", function()
  setup()
  S.blocks[#S.blocks + 1] = { block_id = "block:b0", label = "Orchestrator", placement = "placed" }
  local ok, res = run("orchestrator_board")
  assert(ok, res)
  eq(S.calls[2][1], "focus_block")
  eq(S.calls[2][2].block_id, "block:b0")
  eq(#S.calls, 2, "no split")
end)

case("prs: lists open PRs (this session first), merged last, with marks", function()
  setup()
  S.answers = { nil }
  local ok, res = run("orchestrator_prs")
  assert(ok, res)
  eq(res, nil)
  local items = S.prompts[1].spec.items
  eq(#items, 4, "items")
  eq(items[1].title, "billing-api #467 Fix export rounding")
  eq(items[1].subtitle, "billing · Fix the billing export · CI failed")
  eq(items[1].detail, "Needs you · CI ✗ · 2 threads")
  eq(items[1].icon, "branch")
  eq(items[2].title, "web #9 Bump deps")
  eq(items[2].subtitle, "billing · Other PRs")
  eq(items[3].title, "handbook #12 Add the guide")
  eq(items[3].detail, "In review · draft · CI …")
  eq(items[4].title, "billing-api #460 Old cleanup")
  eq(items[4].detail, "Merged")
end)

case("prs: open in browser", function()
  setup()
  S.answers = { "1", "open" }
  local ok, res = run("orchestrator_prs")
  assert(ok, res)
  eq(item_ids(S.prompts[2]), "open,goto,ci,threads,hide")
  eq(S.execs[#S.execs].argv[1], "/usr/bin/open")
  eq(S.execs[#S.execs].argv[2], "https://github.com/acme/billing-api/pull/467")
  eq(res.opened, "https://github.com/acme/billing-api/pull/467")
end)

case("prs: a PR without failures offers no sends; Other PRs has no agent", function()
  setup()
  S.answers = { "2", nil }
  run("orchestrator_prs")
  eq(item_ids(S.prompts[2]), "open,hide")
end)

case("prs: go to agent, hide", function()
  setup()
  S.answers = { "1", "goto" }
  local ok = run("orchestrator_prs")
  assert(ok)
  eq(table.concat(S.cli[2], " "), "focus block:01a2")
  reset()
  setup()
  S.answers = { "3", "hide" }
  ok = run("orchestrator_prs")
  assert(ok)
  eq(table.concat(S.cli[2], " "), "hide aaaa11 https://github.com/octo/handbook/pull/12")
end)

case("prs: Send CI failure goes on to the send prompt", function()
  setup()
  S.answers = { "1", "ci", "to:1" }
  local ok, res = run("orchestrator_prs")
  assert(ok, res)
  eq(table.concat(S.cli[2], " "), "ci https://github.com/acme/billing-api/pull/467")
  eq(S.cli[3][1], "send")
  eq(S.cli[3][2], "block:01a2")
  eq(res.sent, "ci")
end)

case("answer: first asking agent of this session, option picked", function()
  setup()
  S.answers = { function(spec)
    eq(spec.title, "Allow edit to api.ts?")
    eq(spec.placeholder, "Answer Fix the billing export (claude-code)")
    eq(spec.items[1].title, "1. Yes")
    eq(spec.items[1].detail, "selected")
    eq(spec.items[2].detail, nil)
    return "opt:2"
  end }
  local ok, res = run("orchestrator_answer")
  assert(ok, res)
  eq(table.concat(S.cli[2], " "), "question block:01a2")
  eq(table.concat(S.cli[3], " "), "answer block:01a2 2")
  eq(item_ids(S.prompts[1]), "opt:1,opt:2,opt:3,type,goto,again")
  eq(res.option, 2)
end)

case("answer: block arg skips the snapshot; typed answer; read again; go to", function()
  setup()
  S.answers = { "again", "type", "Use the helper instead" }
  local ok, res = run("orchestrator_answer", { block = "block:docs-1" })
  assert(ok, res)
  eq(S.cli[1][1], "question")
  eq(S.cli[2][1], "question")
  eq(S.prompts[3].kind, "input")
  eq(S.prompts[3].spec.confirm, "Send")
  eq(table.concat(S.cli[3], " "), "say block:docs-1 Use the helper instead")
  reset()
  setup()
  S.answers = { "goto" }
  ok = run("orchestrator_answer", { block = "block:01a2" })
  assert(ok)
  eq(table.concat(S.cli[2], " "), "focus block:01a2")
end)

case("answer: a blank typed answer sends nothing", function()
  setup()
  S.answers = { "type", "   " }
  local ok, res = run("orchestrator_answer", { block = "block:01a2" })
  assert(ok and res == nil)
  eq(#S.cli, 1)
end)

case("answer: without msg, the last screen line is the title", function()
  setup()
  S.out.question = { 0, '{"name":"Review billing","app":"codex","screen":"Running tests\\nProceed? (y/n)\\n\\n","options":[]}' }
  S.answers = { nil }
  run("orchestrator_answer", { block = "block:01b3" })
  eq(S.prompts[1].spec.title, "Proceed? (y/n)")
  eq(item_ids(S.prompts[1]), "type,goto,again")
end)

case("answer: nobody asking is said plainly", function()
  setup()
  S.out.snapshot = { 0, '{"at":1,"sessions":[{"id":"a1b2c3","groups":[{"key":"block:x","block":"block:x","state":"working","prs":[]}]}]}' }
  local ok, err = run("orchestrator_answer")
  eq(ok, false)
  eq(err, "Orchestrator: no agent is asking right now")
end)

case("ci: no url picks among failing PRs, then sends the file to the PR's agent", function()
  setup()
  S.answers = { "1", function(spec)
    eq(spec.title, "Send CI failure: billing-api #467")
    eq(spec.confirm, "Send")
    eq(spec.items[1].subtitle, "claude-code · the PR's agent")
    eq(spec.items[3].id, "edit")
    eq(spec.items[3].subtitle, "PR acme/billing-api#467 at 3f2c1a0 · Failed: test (ubuntu)")
    return "to:2"
  end }
  local ok, res = run("orchestrator_ci")
  assert(ok, res)
  eq(#S.prompts[1].spec.items, 1, "only the failing PR")
  eq(S.cli[3][1], "send")
  eq(S.cli[3][2], "block:01b3")
  assert(S.cli[3].text:find("expected 1.25, got 1.2", 1, true), "file holds the message")
  local outbox = home .. "/.config/rex/orchestrator/outbox-"
  eq(S.cli[3][3]:sub(1, #outbox), outbox, "file in the orchestrator folder")
  eq(io.open(S.cli[3][3], "r"), nil, "file removed")
  eq(res.name, "Review billing")
end)

case("ci: when the PR's agent isn't running, Return picks nobody and nothing is sent", function()
  setup()
  S.out.ci = { 0, [[{ "text": "CI failed on acme/billing-api#467", "to": [ { "block": "block:01b3", "name": "Review billing", "app": "codex" } ] }]] }
  S.answers = { function(spec)
    eq(spec.items[1].id, "none")
    eq(spec.items[2].subtitle, "codex")
    return "none"
  end }
  local ok, res = run("orchestrator_ci", { url = "https://github.com/acme/billing-api/pull/467" })
  assert(ok, res)
  eq(res, nil)
  for _, c in ipairs(S.cli) do assert(c[1] ~= "send", "nothing sent") end
end)

case("threads: url arg, Edit first opens the editor layer", function()
  setup{ editor = "nano" }
  S.answers = { "edit", "to:1" }
  local ok, res = run("orchestrator_threads", { url = "https://github.com/acme/billing-api/pull/467" })
  assert(ok, res)
  eq(S.cli[1][1], "threads")
  eq(#S.cli, 1, "nothing sent from the action")
  local layer = S.calls[1]
  eq(layer[1], "new_layer")
  eq(layer[2].focus, true)
  local cmd = layer[2].layout.block.options.command
  eq(cmd[1], "/bin/sh")
  eq(cmd[5], res.editing)
  eq(cmd[6], NODE22)
  eq(cmd[8], "block:01a2")
  eq(cmd[10], "nano")
  local f = assert(io.open(res.editing, "r"))
  assert(f:read("*a"):find("api.ts:42", 1, true))
  f:close()
end)

case("ci: nothing failing is said plainly", function()
  setup()
  S.out.snapshot = { 0, '{"at":1,"sessions":[]}' }
  local ok, err = run("orchestrator_ci")
  eq(ok, false)
  eq(err, "Orchestrator: no open PR has failing CI")
end)

case("cli.js errors, timeouts and prompt failures come out as plain messages", function()
  setup()
  S.out.ci = { 1, '{"error":"GitHub said 401"}' }
  local ok, err = run("orchestrator_ci", { url = "https://github.com/acme/billing-api/pull/467" })
  eq(ok, false)
  eq(err, "Orchestrator: GitHub said 401")
  assert(S.logs[1]:find("^warn: orchestrator: GitHub said 401"), S.logs[1])

  S.out.snapshot = { timeout = true }
  ok, err = run("orchestrator_prs")
  eq(err, "Orchestrator: cli.js snapshot took longer than 15 s")

  S.out.snapshot = { 1, "", "node:internal/modules/cjs/loader:1228\n  throw err;\n" }
  ok, err = run("orchestrator_prs")
  eq(err, "Orchestrator: cli.js snapshot failed: node:internal/modules/cjs/loader:1228")

  S.out.snapshot = { 0, "not json" }
  ok, err = run("orchestrator_prs")
  eq(err, "Orchestrator: cli.js snapshot printed no JSON")

  S.out.snapshot = { 0, SNAPSHOT }
  S.answers = { { why = "busy" } }
  ok, err = run("orchestrator_prs")
  eq(err, "Orchestrator: the Rex app is already showing another prompt")

  S.answers = { { why = "failed", detail = "The palette is closed." } }
  ok, err = run("orchestrator_prs")
  eq(err, "Orchestrator: the prompt failed: The palette is closed.")
end)

os.execute("rm -rf '" .. tmp .. "'")
print(string.format("\n%d passed, %d failed", passed, failed))
os.exit(failed == 0 and 0 or 1)
