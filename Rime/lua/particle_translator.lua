-- Chinese word + sentence-final particle, typed as one joined pinyin code:
--   shidenie → 是的捏   haodene → 好的呢   keaida → 可爱哒   chilema → 吃了吗
-- The input is split into <word><particle>; the word is looked up with the
-- schema's pinyin translator and only whole dictionary words are used (no
-- sentence guesses), so the result is the same every time.
-- The word must be spelled in full syllables, one per character (so `agwa`
-- is not ai-guo + 哇), and codes that already belong to another table are
-- left alone: Japanese (shine 死ね), English (acne), emoji, wubi (agwa 七代).
--
-- Options (under the translator's namespace, default particle_translator):
--   pinyin:  translator to look words up with (default
--            script_translator@japanese_pinyin_lookup)
--   exclude: lookup namespaces whose exact codes are left alone
--   quality: candidate quality (default 2)

local PARTICLES = {
  { "nie", { "捏" } },
  { "ne", { "呢" } },
  { "da", { "哒" } },
  { "ya", { "呀" } },
  { "la", { "啦" } },
  { "ma", { "吗", "嘛" } },
  { "ba", { "吧" } },
  { "wa", { "哇" } },
  { "ye", { "耶" } },
}
-- no 哦 (o): too many syllables end in o (zhidao, hao, duo)
local WORDS_PER_PARTICLE = 2
local EXCLUDE = {
  "japanese_lookup", "translate_en2jp_lookup", "sno_emoji_lookup",
  "sno_kaomoji_exact_lookup", "sno_wubi_lookup", "sno_wubi_kanji_lookup",
}

local SYLLABLES = {}
for s in ([[
a ai an ang ao ba bai ban bang bao bei ben beng bi bian biao bie bin bing bo bu
ca cai can cang cao ce cen ceng cha chai chan chang chao che chen cheng chi
chong chou chu chua chuai chuan chuang chui chun chuo ci cong cou cu cuan cui
cun cuo da dai dan dang dao de dei den deng di dia dian diao die ding diu dong
dou du duan dui dun duo e ei en eng er fa fan fang fei fen feng fo fou fu ga
gai gan gang gao ge gei gen geng gong gou gu gua guai guan guang gui gun guo
ha hai han hang hao he hei hen heng hong hou hu hua huai huan huang hui hun
huo ji jia jian jiang jiao jie jin jing jiong jiu ju juan jue jun ka kai kan
kang kao ke kei ken keng kong kou ku kua kuai kuan kuang kui kun kuo la lai
lan lang lao le lei leng li lia lian liang liao lie lin ling liu lo long lou
lu luan lue lun luo lv lve ma mai man mang mao me mei men meng mi mian miao
mie min ming miu mo mou mu na nai nan nang nao ne nei nen neng ni nian niang
niao nie nin ning niu nong nou nu nuan nue nun nuo nv nve o ou pa pai pan
pang pao pei pen peng pi pian piao pie pin ping po pou pu qi qia qian qiang
qiao qie qin qing qiong qiu qu quan que qun ran rang rao re ren reng ri rong
rou ru rua ruan rui run ruo sa sai san sang sao se sen seng sha shai shan
shang shao she shei shen sheng shi shou shu shua shuai shuan shuang shui shun
shuo si song sou su suan sui sun suo ta tai tan tang tao te teng ti tian tiao
tie ting tong tou tu tuan tui tun tuo wa wai wan wang wei wen weng wo wu xi
xia xian xiang xiao xie xin xing xiong xiu xu xuan xue xun ya yan yang yao ye
yi yin ying yo yong you yu yuan yue yun za zai zan zang zao ze zei zen zeng
zha zhai zhan zhang zhao zhe zhei zhen zheng zhi zhong zhou zhu zhua zhuai
zhuan zhuang zhui zhun zhuo zi zong zou zu zuan zui zun zuo
]]):gmatch("%a+") do SYLLABLES[s] = true end

-- the syllable counts `code` can be split into, using whole syllables only
local function syllable_counts(code)
  local counts = { [0] = { [0] = true } }
  for i = 1, #code do
    for j = math.max(1, i - 5), i do
      if counts[j - 1] and SYLLABLES[code:sub(j, i)] then
        counts[i] = counts[i] or {}
        for n in pairs(counts[j - 1]) do counts[i][n + 1] = true end
      end
    end
  end
  return counts[#code] or {}
end
local MAX_INPUT = 24

local M = {}

function M.init(env)
  local config = env.engine.schema.config
  local ns = env.name_space
  env.quality = config:get_double(ns .. "/quality") or 2
  local pinyin = config:get_string(ns .. "/pinyin") or "script_translator@japanese_pinyin_lookup"
  env.tag = pinyin:match("@(.+)$") or pinyin
  env.pinyin = Component.Translator(env.engine, "", pinyin)
  env.exclude = {}
  local list = config:get_list(ns .. "/exclude")
  local names = EXCLUDE
  if list then
    names = {}
    for i = 0, list.size - 1 do names[#names + 1] = list:get_value_at(i).value end
  end
  for _, name in ipairs(names) do
    if config:get_string(name .. "/dictionary") then
      env.exclude[#env.exclude + 1] = Memory(env.engine, env.engine.schema, name)
    end
  end
end

function M.fini(env)
  env.pinyin = nil
  env.exclude = nil
  collectgarbage()
end

-- true when `code` is a whole code in one of the excluded tables
local function taken(env, code)
  for _, mem in ipairs(env.exclude) do
    if mem:dict_lookup(code, false, 1) then
      for entry in mem:iter_dict() do
        if entry.text ~= "" then return true end
      end
    end
  end
  return false
end

-- only Han characters: the pinyin dictionary also holds kana words (すごい)
local function is_han(text)
  for _, cp in utf8.codes(text) do
    if not ((cp >= 0x3400 and cp <= 0x9FFF) or (cp >= 0xF900 and cp <= 0xFAFF)
        or (cp >= 0x20000 and cp <= 0x3FFFF)) then
      return false
    end
  end
  return true
end

-- up to `limit` whole-word pinyin readings of `code`, one character per
-- full syllable
local function words(env, code, seg, limit)
  local counts = syllable_counts(code)
  if next(counts) == nil then return {} end
  local s = Segment(seg.start, seg.start + #code)
  s.tags = Set({ env.tag, "abc" })
  local t = env.pinyin:query(code, s)
  local out = {}
  if not t then return out end
  for cand in t:iter() do
    if cand._end - cand.start == #code and cand.type ~= "sentence" and counts[utf8.len(cand.text)]
        and is_han(cand.text) then
      out[#out + 1] = cand.text
      if #out >= limit then break end
    end
  end
  return out
end

function M.func(input, seg, env)
  if not env.pinyin or #input > MAX_INPUT or not input:match("^[a-z]+$") then return end
  -- only bare input: a prefixed lookup (Pzhidao) is the pinyin translator's job
  if env.engine.context.input:sub(seg.start + 1, seg._end) ~= input then return end
  if taken(env, input) then return end
  local seen = {}
  for _, p in ipairs(PARTICLES) do
    local suffix, chars = p[1], p[2]
    local stem = input:sub(1, #input - #suffix)
    if #stem >= 2 and input:sub(-#suffix) == suffix then
      for _, word in ipairs(words(env, stem, seg, WORDS_PER_PARTICLE)) do
        for _, ch in ipairs(chars) do
          local text = word .. ch
          if not seen[text] then
            seen[text] = true
            local c = Candidate("particle", seg.start, seg._end, text, "")
            c.quality = env.quality
            yield(c)
          end
        end
      end
    end
  end
end

return M
