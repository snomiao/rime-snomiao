-- LLM 2nd-candidate filter (Ollama / Qwen).
-- Never blocks typing: on each new preedit it spawns a detached curl that
-- writes the answer into a cache dir; the cached answer is inserted as the
-- 2nd candidate the next time the same preedit is rendered (next keystroke).
local MODEL = os.getenv("RIME_LLM_MODEL") or "qwen3.8:27b"
local URL = "http://127.0.0.1:11434/api/chat"
local MIN_LEN = 4
local CACHE = (os.getenv("HOME") or "") .. "/Library/Caches/rime-snomiao-llm"
local PROMPT = "You are a multilingual input method editor. The user types romanized text without spaces: Chinese pinyin, Japanese romaji, or French/English words missing accents. Detect the language and output only the best native-script text (Chinese hanzi; Japanese kanji/kana; French with accents). Do not translate. Output nothing else."

os.execute("mkdir -p '" .. CACHE .. "'")

local function read(path)
  local f = io.open(path, "r")
  if not f then return nil end
  local s = f:read("*a"); f:close()
  return s
end

local DEBOUNCE = "0.5"

-- Debounced: only the most recent preedit actually reaches Ollama; superseded
-- ones exit after the sleep and drop their .pending marker so they can retry.
local function fire(input, path)
  local body = string.format(
    '{"model":"%s","stream":false,"think":false,"keep_alive":"30m","options":{"num_predict":48,"temperature":0},'
    .. '"messages":[{"role":"system","content":"%s"},{"role":"user","content":"%s"}]}',
    MODEL, PROMPT, input)
  local latest = CACHE .. "/.latest"
  -- input is restricted to [a-z' ] by the caller, so quoting is safe
  local cmd = string.format(
    "(echo '%s' > '%s'; sleep %s; "
    .. "if [ \"$(cat '%s')\" = '%s' ]; then "
    .. "curl -s -m 60 %s -d '%s' | /usr/bin/python3 -c \"import json,sys;print(json.load(sys.stdin)['message']['content'].strip().split(chr(10))[0],end='')\" > '%s.tmp' 2>/dev/null && [ -s '%s.tmp' ] && mv '%s.tmp' '%s'; fi; "
    .. "rm -f '%s.tmp' '%s.pending') >/dev/null 2>&1 &",
    path, latest, DEBOUNCE, latest, path, URL, body, path, path, path, path, path, path)
  os.execute(cmd)
end

local M = {}
function M.func(input, env)
  local preedit = env.engine.context.input or ""
  local key = preedit:match("^[a-z']+$") and #preedit >= MIN_LEN and preedit:gsub("'", "_") or nil
  local llm
  if key then
    local path = CACHE .. "/" .. key
    local s = read(path)
    if s and #s > 0 then
      llm = s
    elseif not read(path .. ".pending") then
      local p = io.open(path .. ".pending", "w"); if p then p:close() end
      fire(preedit:gsub("'", " "), path)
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
