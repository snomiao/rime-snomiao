# sime backlog

## `sime prosody`: local Chinese prosody and speakability check

Checks how a Chinese text sounds (韵律 / 顺口度), fully offline. Pipeable like `sime check`:

```sh
sime draft text m1 | sime prosody          # or: sime prosody < msg.txt, --json
```

Exit 0 when nothing is flagged. Otherwise one line per finding (position, rule, suggestion), the same shape as `sime check`, so agents can fix and retry.

### Checks
1. **Tone contour.** Flag monotonous runs: ≥4 consecutive 4th tones, or ≥3 consecutive 3rd tones. Handle polyphones by word context: pick the reading of the word, not the character, and apply 3rd-tone sandhi and 一/不 changes before judging.
2. **Tongue-twister clashes.** Adjacent z/c/s ↔ zh/ch/sh, n/l, and hard repeated initials across neighbouring syllables.
3. **Breath and clause pacing.** Flag clauses over 15 characters without a pause (，、；), very uneven clause lengths, and report end-of-clause cadence and rhyme.
4. **Spoken vs telegraphic lint.** Flag clipped written forms where a spoken one reads better: 已上线 → 已经上线, 暂无 → 暂时没有, 如需 → 如果需要. This needs a small curated rule table of written → spoken pairs.
5. **Optional ear-check.** Hook to a local TTS that **writes an audio file** for the person to play. Never autoplay through speakers.

### Data: what Rime has and what's missing
- Rime's pinyin dictionaries (`pinyin_simp`, `luna_pinyin`, `japanese_pinyin`) store **toneless** syllables (`ba`). They give word segmentation and syllable splits (initials and finals for checks 2 and 3), but **no tones**.
- Tones (checks 1 and 2) need an added dataset with a compatible licence, e.g. a per-character pinyin table plus a phrase-level table for polyphones, such as the MIT-licensed pinyin-data / phrase-pinyin-data sets or CC-CEDICT (CC BY-SA). Build it into a cache next to `charset.cache`.
- Segmentation can reuse the IME itself: replay the text's pinyin through rime, or do a longest-match over the dictionaries.

### Open questions
- Should thresholds be per register (chat vs announcement)? Use a `--profile` flag, or read thresholds from a config file?
- Should `sime draft` show prosody findings inline after each `type`, or only on demand?

*Source: idea from Sno, 2026-12-24.*
