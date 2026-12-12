-- Runs lua/weft.lua against a stand-in `rex`: luajit tests/lua_harness.lua
package.path = "lua/?.lua;" .. package.path

local calls, blocks, actions, binds = {}, {}, {}, {}
rex = {
  action = function(a) actions[a.name] = a end,
  bind = function(k, name) binds[k] = name end,
  layout = { block = function(b) return b end },
  session = {
    list_blocks = function() return { blocks = blocks } end,
    focus_block = function(a) calls[#calls + 1] = "focus " .. a.block_id return {} end,
    new_split = function(a)
      calls[#calls + 1] = "split " .. a.layout.label .. " " .. a.layout.options.command[1]
      return { block_ids = { "block:new" } }
    end,
  },
}

local passed, failed = 0, 0
local function test(name, f)
  calls, blocks, actions, binds = {}, {}, {}, {}
  package.loaded.weft = nil
  local ok, err = pcall(f, require("weft"))
  if ok then passed = passed + 1 else failed = failed + 1 print("FAIL " .. name .. ": " .. tostring(err)) end
end
local function eq(a, b) if a ~= b then error(("%s ~= %s"):format(tostring(a), tostring(b)), 2) end end

test("opens weft beside the pane, bound to cmd+shift+o", function(M)
  M.setup{ bin = "/bin/sh" }
  eq(binds["cmd+shift+o"], "weft")
  local r = actions.weft.run{ block_id = "block:here" }
  eq(r.opened, true)
  eq(actions.weft.title, "Weft")
  eq(calls[1], "split Weft /bin/sh")
end)

test("goes to Weft when it's open", function(M)
  M.setup{ bin = "/bin/sh", key = false }
  eq(next(binds), nil)
  blocks = { { block_id = "block:weft", label = "Weft", placement = "placed" } }
  eq(actions.weft.run{}.focused, true)
  eq(calls[1], "focus block:weft")
end)

test("says what's missing instead of opening a broken pane", function(M)
  M.setup{ root = "/nowhere" }
  local ok, err = pcall(actions.weft.run, {})
  eq(ok, false)
  assert(tostring(err):find("cargo build %-%-release"), err)
  eq(#calls, 0)
end)

print(("%d passed, %d failed"):format(passed, failed))
os.exit(failed == 0 and 0 or 1)
