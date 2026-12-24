-- LLM 2nd-candidate filter (Ollama / Qwen).
-- Never blocks typing: on each new preedit it spawns a detached curl that
-- writes the answer into a cache dir; the cached answer is inserted as the
-- 2nd candidate the next time the same preedit is rendered (next keystroke).
local MODEL = os.getenv("RIME_LLM_MODEL") or "qwen3.8:27b"
local MIN_LEN = 4
local CACHE = (os.getenv("HOME") or "") .. "/Library/Caches/rime-snomiao-llm"
-- RIME_LLM_OFF=1 (anything but empty or "0") turns the filter into a
-- pass-through: no shell spawns, no 🤖 candidate. sime sets it by default.
local OFF_ENV = os.getenv("RIME_LLM_OFF")
local OFF = OFF_ENV ~= nil and OFF_ENV ~= "" and OFF_ENV ~= "0"

if not OFF then os.execute("mkdir -p '" .. CACHE .. "'") end

local function read(path)
  local f = io.open(path, "r")
  if not f then return nil end
  local s = f:read("*a"); f:close()
  return s
end

local DEBOUNCE = "0.5"
local USER_DIR = (rime_api and rime_api.get_user_data_dir and rime_api.get_user_data_dir())
  or ((os.getenv("HOME") or "") .. "/Library/Rime")
local QUERY = USER_DIR .. "/lua/llm_query.py"

-- Debounced: only the most recent preedit actually reaches Ollama; superseded
-- ones exit after the sleep and drop their .pending marker so they can retry.
-- llm_query.py asks the model and drops answers that don't match what was typed.
local function fire(input, path)
  local latest = CACHE .. "/.latest"
  -- input is restricted to [a-z] by the caller, so quoting is safe
  local cmd = string.format(
    "(echo '%s' > '%s'; sleep %s; "
    .. "if [ \"$(cat '%s')\" = '%s' ]; then /usr/bin/python3 -I '%s' '%s' '%s' '%s'; fi; "
    .. "rm -f '%s.pending') >/dev/null 2>&1 &",
    path, latest, DEBOUNCE, latest, path, QUERY, input, path, MODEL, path)
  os.execute(cmd)
end

local M = {}
function M.func(input, env)
  if OFF then
    for cand in input:iter() do yield(cand) end
    return
  end
  local preedit = env.engine.context.input or ""
  local key = preedit:match("^[a-z']+$") and #preedit >= MIN_LEN and preedit:gsub("'", "_") or nil
  local llm
  if key then
    local path = CACHE .. "/" .. key
    local s = read(path)
    if s and #s > 0 then
      llm = s
    elseif not read(path .. ".fail") and not read(path .. ".pending") then
      local p = io.open(path .. ".pending", "w"); if p then p:close() end
      fire((preedit:gsub("'", "")), path)
    end
  end
  local n = 0
  for cand in input:iter() do
    yield(cand)
    n = n + 1
    if n == 1 and llm then
      yield(Candidate("llm", cand.start, cand._end, llm, "🤖"))
    end
  end
  if n == 0 and llm then yield(Candidate("llm", 0, #preedit, llm, "🤖")) end
end
return M
