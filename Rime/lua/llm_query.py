#!/usr/bin/env python3
"""Ask Ollama for the best text for a romanized preedit, and only accept
answers that are consistent with what was typed.

usage: llm_query.py <preedit> <out_path> [model]

Checks (a wrong answer is dropped, never shown):
  - hanzi answer  -> every typed letter must be consumed by the pinyin of the
                     answer's characters, one syllable per character
  - latin answer  -> must equal the input once accents/spaces/apostrophes are removed
  - kana/other    -> cannot be verified cheaply, accepted as is
On success writes the answer to <out_path>; on failure touches <out_path>.fail.
"""
import json
import os
import re
import sys
import unicodedata
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
DICT = os.path.join(os.path.dirname(HERE), "pinyin_simp.dict.yaml")
URL = "http://127.0.0.1:11434/api/chat"
TRIES = 3  # 1st try is fast (no thinking); retries think, which is slower but far more accurate

SYSTEM = (
    "You are a multilingual input method editor. The user types romanized text without spaces: "
    "Chinese pinyin, Japanese romaji, or French/English words missing accents. "
    "Detect the language and output only the best native-script text (Chinese hanzi; Japanese kanji/kana; "
    "French with accents). Do not translate. Output nothing else.\n"
    "Rules: every typed syllable must be represented, in order, with nothing added, dropped or reordered. "
    "For Chinese, each hanzi must be pronounced as the corresponding pinyin syllable."
)


BEST = {}  # char -> (weight, most common reading), for error messages only


def load_readings():
    """char -> set of toneless pinyin readings, from the schema's own dictionary."""
    readings = {}
    with open(DICT, encoding="utf-8") as f:
        for line in f:
            parts = line.rstrip("\n").split("\t")
            if len(parts) >= 2 and len(parts[0]) == 1 and re.fullmatch(r"[a-zv]+", parts[1]):
                readings.setdefault(parts[0], set()).add(parts[1])
                w = int(parts[2]) if len(parts) > 2 and parts[2].isdigit() else 0
                if w >= BEST.get(parts[0], (-1, ""))[0]:
                    BEST[parts[0]] = (w, parts[1])
    return readings


def is_hanzi(ch):
    return "一" <= ch <= "鿿" or "㐀" <= ch <= "䶿"


def pinyin_matches(text, inp, readings):
    """Can `text` be read as exactly `inp`? DP over positions in inp."""
    inp = inp.replace("ü", "v")
    states = {0}
    for ch in text:
        nxt = set()
        if is_hanzi(ch):
            rs = readings.get(ch, ())
            for pos in states:
                for r in rs:
                    if inp.startswith(r, pos):
                        nxt.add(pos + len(r))
        elif ch.isalpha() and ch.isascii():
            for pos in states:
                if inp.startswith(ch.lower(), pos):
                    nxt.add(pos + 1)
        else:  # punctuation, digits, spaces
            nxt = states
        states = nxt
        if not states:
            return False
    return len(inp) in states


def segment(inp, syllables):
    """One plausible pinyin segmentation (fewest syllables); None if impossible."""
    best = {0: []}
    for i in range(len(inp)):
        if i not in best:
            continue
        for j in range(i + 1, min(len(inp), i + 6) + 1):
            if inp[i:j] in syllables:
                cand = best[i] + [inp[i:j]]
                if j not in best or len(cand) < len(best[j]):
                    best[j] = cand
    return best.get(len(inp))


def strip_accents(s):
    s = unicodedata.normalize("NFKD", s.replace("œ", "oe").replace("æ", "ae"))
    return "".join(c for c in s if c.isalpha() and c.isascii()).lower()


def validate(text, inp, readings):
    """Returns (ok, reason)."""
    if not text:
        return False, "empty answer"
    if any(is_hanzi(c) for c in text) and not re.search(r"[぀-ヿ]", text):
        if pinyin_matches(text, inp, readings):
            return True, ""
        return False, "the pronunciation of the characters does not spell the typed letters"
    if re.fullmatch(r"[^\W\d_]+(?:[\s'’\-][^\W\d_]+)*[.!?]?", text) and not re.search(r"[぀-ヿ一-鿿]", text):
        if strip_accents(text) == inp.lower():
            return True, ""
        return False, "the letters of the answer (ignoring accents and spaces) differ from the typed letters"
    return True, ""  # kana / mixed: unverifiable


def reads_as(text):
    return " ".join(BEST[c][1] if c in BEST else c for c in text if is_hanzi(c) or c.isalpha())


def chat(model, messages, think):
    body = {
        "model": model, "stream": False, "think": think, "keep_alive": "30m",
        "options": {"num_predict": 700 if think else 80, "temperature": 0.3 if think else 0},
        "messages": messages,
    }
    req = urllib.request.Request(URL, json.dumps(body).encode(), {"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=120) as r:
        out = json.load(r)["message"]["content"].strip()
    return out.split("\n")[0].strip()


def main():
    inp, out_path = sys.argv[1].replace("'", "").lower(), sys.argv[2]
    model = sys.argv[3] if len(sys.argv) > 3 else "qwen3.8:27b"
    readings = load_readings()
    syllables = {r for rs in readings.values() for r in rs}
    seg = segment(inp, syllables)
    vowels = sum(c in "aeiou" for c in inp) / max(len(inp), 1)
    if not seg and vowels < 0.3:  # consonant-heavy and not pinyin: Wubi-like, Rime handles it better
        open(out_path + ".fail", "w").close()
        return 1
    user = f"Typed: {inp}"
    if seg:
        user += f"\nIf this is Chinese pinyin, one possible syllable split is: {' '.join(seg)}"
    messages = [{"role": "system", "content": SYSTEM}, {"role": "user", "content": user}]
    for attempt in range(TRIES):
        answer = chat(model, messages, attempt > 0)
        ok, reason = validate(answer, inp, readings)
        if ok:
            with open(out_path + ".tmp", "w", encoding="utf-8") as f:
                f.write(answer)
            os.replace(out_path + ".tmp", out_path)
            return 0
        if attempt == 0:
            continue  # retry from scratch with thinking: showing it the bad answer made it repeat it
        detail = ""
        if any(is_hanzi(c) for c in answer) and seg:
            detail = f" Your answer reads: {reads_as(answer)}. Required syllables: {' '.join(seg)}."
        messages += [
            {"role": "assistant", "content": answer},
            {"role": "user", "content": f"Wrong: {reason}.{detail} Typed: {inp}. Answer again, output only the text."},
        ]
    open(out_path + ".fail", "w").close()
    return 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception:  # Ollama down etc.: leave no marker so a later render retries
        sys.exit(1)
