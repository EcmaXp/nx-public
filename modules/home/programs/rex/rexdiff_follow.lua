local CONFIG_DIR = os.getenv("HOME") .. "/.config/rex/"
local RESOLVER = CONFIG_DIR .. "rexdiff-repo"

local function patched_or_brew()
  local f = io.open(CONFIG_DIR .. "rexdiff-bin")
  if f == nil then return "/opt/homebrew/bin/rexdiff" end
  f:close()
  return CONFIG_DIR .. "rexdiff-bin"
end
local TERM = "com.superlogical.terminal"

local function must(res, err)
  if err ~= nil then error(err, 0) end
  return res
end

local function call(method, id)
  return must(rex.block.call(TERM, method, { block_id = id }))
end

local function runs_rexdiff(id)
  for _, r in ipairs(call("program_status", id).records or {}) do
    if r.app == "rexdiff" and r.owner then
      local fg = call("process", id).foreground
      return fg ~= nil and fg.pid == r.owner.pid
    end
  end
  return false
end

local function reviewers()
  local ids = {}
  for _, b in ipairs(must(rex.session.list_blocks{}).blocks or {}) do
    if b.creator_name == TERM and runs_rexdiff(b.block_id) then
      table.insert(ids, b.block_id)
    end
  end
  return ids
end

local function agent_repo(block_id)
  local r = rex.exec({ RESOLVER, block_id })
  local repo = r and r.ok and (r.stdout:gsub("%s+$", "")) or ""
  if repo ~= "" then return repo end
  local p = call("process", block_id)
  return (p.foreground or {}).cwd or (p.child or {}).cwd
end

rex.action{
  name = "rexdiff_follow",
  title = "Toggle rexdiff on the agent's worktree",
  description = "Open rexdiff on the repository the agent edited last",
  category = "rexdiff",
  keywords = "diff review git worktree agent",
  run = function(ctx)
    local open = reviewers()
    if #open > 0 then
      for _, id in ipairs(open) do
        must(rex.call("block.close", { session_id = ctx.session_id, block_id = id }))
      end
      return { closed = open }
    end
    local repo = agent_repo(ctx.block_id)
    return must(rex.session.new_split{
      anchor_id = ctx.block_id,
      direction = "horizontal",
      side = "after",
      ratio = 0.45,
      focus = true,
      layout = rex.layout.block{
        flavor = TERM .. ".shell",
        label = "rexdiff",
        options = {
          command = { patched_or_brew(), "--agent", ctx.block_id, "--config", "{}", repo },
          cwd = repo,
        },
      },
    })
  end,
}
