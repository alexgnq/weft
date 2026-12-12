-- Opens Weft beside the focused pane, or goes to it when it's open.
--
-- `weft install` copies this file to ~/.config/rex/weft.lua and adds to init.lua:
--   require("weft").setup{ bin = "/path/to/weft" }
-- From a checkout, root = "~/code/weft" works too. Options:
--   bin  = path to weft (default: <root>/target/release/weft)
--   key  = shortcut (default "cmd+shift+o"; false for none)
--
-- Everything else happens inside weft. A failure is raised as a plain message (error(msg, 0)),
-- which Rex shows to whoever ran the action.

local M = {}

local SHELL = "com.superlogical.terminal.shell"
local LABEL = "Weft"
local cfg = {}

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

local function open(ctx)
  if cfg.problem then error("Weft: " .. cfg.problem, 0) end
  local list, err = rex.session.list_blocks{}
  if list == nil then error("Weft: couldn't list this session's blocks: " .. tostring(err), 0) end
  for _, b in ipairs(list.blocks or {}) do
    local label = tostring(b.label or ""):lower()
    if b.placement == "placed" and (label == LABEL:lower()) then
      local _, ferr = rex.session.focus_block{ block_id = b.block_id }
      if ferr ~= nil then error("Weft: couldn't go to it: " .. tostring(ferr), 0) end
      return { block_id = b.block_id, focused = true }
    end
  end
  local split, serr = rex.session.new_split{
    anchor_id = ctx.block_id,
    direction = "horizontal",
    side = "after",
    ratio = 0.6,
    focus = true,
    layout = rex.layout.block{ flavor = SHELL, label = LABEL, options = { cwd = cfg.root, command = { cfg.bin } } },
  }
  if split == nil then error("Weft: couldn't open it: " .. tostring(serr), 0) end
  return { block_id = split.block_ids and split.block_ids[1], opened = true }
end

function M.setup(opts)
  opts = opts or {}
  cfg = { root = expand(opts.root) or os.getenv("HOME") }
  cfg.bin = expand(opts.bin) or (opts.root and (expand(opts.root) .. "/target/release/weft"))
  if not cfg.bin then
    cfg.problem = "setup needs root = \"/path/to/weft\" or bin = \"/path/to/weft\""
  elseif not exists(cfg.bin) then
    cfg.problem = "no weft at " .. cfg.bin .. ": build it with cargo build --release"
  end
  rex.action{
    name = "weft", title = "Weft", category = "Agents",
    description = "Open Weft beside this pane, or go to it when it's open.",
    keywords = "agents changes issues pr review orchestrator weft",
    run = function(ctx) return open(ctx or {}) end,
  }
  local key = opts.key
  if key == nil then key = "cmd+shift+o" end
  if key then rex.bind(key, "weft") end
end

return M
