# sime

rime-snomiao in the terminal. It loads the librime your IME already ships (Squirrel on macOS, the system librime on Linux, Weasel's `rime.dll` on Windows) and runs your Rime config in its own data dir, `~/.local/share/sime`. That way it never fights the running IME over userdb locks.

```sh
cargo install --path sime        # or: cargo build --release --manifest-path sime/Cargo.toml

sime hint wqvb                   # up to 256 candidates + the combo that types each; pager on a TTY
sime hint wqvb -n 20 --no-pager  # plain list
sime hint wqvb --json            # {"input","committed","preedit","candidates":[{n,text,comment,combo}]}
sime pick wqvb 3                 # → candidate #3 (1-based, same numbering as hint)
sime pick nihaoshijie 2 1        # extra numbers keep picking after a partial selection
sime check < msg.txt             # pass text only if every char is typable with this IME
sime keys "お問い合わせ"          # exact keys that commit the text (replay-verified)
sime keys Hello, world!          # ASCII passthrough (via ascii mode)
printf '你好\nこんにちは\n' | sime keys
sime keys 你好 --json            # {"ok":true,"text":"你好","keys":"wqvb1","verified":true,…}
sime keys お問い合わせ --draft m1 # also write key chunks into draft `m1`
sime schemas                     # list schemas; select one with -s/--schema
sime doctor                      # show librime / data dirs in use
sime tui                         # experimental
```

## Keys and combos

Input uses rime's key syntax: ASCII characters plus `{Name}` keys such as `{space}`, `{BackSpace}`, `{Return}`, `{Escape}`, `{Page_Down}`, `{Page_Up}` and `{Control+a}`. Digits pick from the **current page**, so typing and picking mix freely:

```
wqvb2                    → 🙂
otoiawase3hello2         → お問い合わせhello
wqvb{Page_Down}3         → picks 望去 (#13) and leaves b composing
wqvb1{space}2026         → 你好 2026   (digits are literal once nothing is composing)
```

`hint` prints each candidate's combo, e.g. `13  望去  ⟨wqvb{Page_Down}3⟩`.

Learning is **off** by default. Every run starts from a throwaway user dir with the user dictionaries disabled. Rime would otherwise re-rank candidates even *within* one run, so repeating `smiling9` could give 🙂 and then 😂. This way the same keys always give the same text and parallel runs don't clash. `--learn` turns it back on; `tui` always learns.

## Speed: the daemon

Starting librime takes ~0.4 s, so the first `sime` call starts a background
`sime daemon` that keeps one engine warm, and later calls use it over a unix
socket (`~/.local/share/sime/daemon/`, private to you). A warm `hint` takes
~20 ms. Every call still gets a brand-new session with learning off, so
results are the same as without the daemon.

- It exits after 5 minutes without calls (`SIME_DAEMON_IDLE=<seconds>`).
- Rebuilding sime, or editing/redeploying the Rime config, makes the next
  call start a fresh daemon; the old one finishes its sessions and exits.
- `sime daemon status` / `sime daemon stop`; `--no-daemon` (or
  `SIME_NO_DAEMON=1`) runs in-process. `--learn`, `--verbose`, `tui` and
  `doctor` always run in-process.
- `SIME_TRACE=1` prints where a call spends its time.
- Unix only; on Windows every call runs in-process.

## Generating keys: `sime keys`

> An automation companion for tools that need deterministic, IME-normalised
> output. To *write* through the IME, picking from candidates as you go, use
> `sime draft`.

`sime keys [TEXT]...` turns desired text back into a key sequence that this
schema commits exactly. With no `TEXT` arguments it reads all of stdin (so
multiline and mixed text work). Output is one single-line combo string (keys
such as `{Page_Down}`, `{space}`, `{BackSpace}`, `{ShiftTap}`), with no pager.

```sh
sime keys "你好"                  # wqvb1
sime keys "日本語とEnglish、テスト！"
sime keys "を" --json
printf '你好\nこんにちは\n🙂\n' | sime keys --draft m1
```

How it works:
- Input is NFC-normalised; text must pass the same character set as `sime check`.
- ASCII runs are typed in Rime's ascii mode using a Shift tap (`{ShiftTap}`,
  Shift_L press+release). Non-ASCII spans are segmented into dictionary entries
  from the active schema's dictionaries, then each entry's code is typed and
  selected with digits/space, paging (`{Page_Down}`) as needed. Punctuation not
  in a dictionary is produced from the punctuator/symbol keys. Entries that
  mix ASCII and other characters (kaomoji like `(´・ω・`)`, `Tシャツ`) are typed
  as one entry when they match, rather than split at the ASCII boundary.
- Dictionary lookups go through a sorted index of the schema's dictionaries,
  `~/.local/share/sime/keys-index/<schema>.idx` (about 65 MB for
  `sno_jpn_wubi86_eng`), searched in place. It is built on first use (a couple
  of seconds) and rebuilt automatically when any of those dictionaries changes;
  deleting it is always safe.
- Every generated sequence is replayed on a fresh Rime session before output;
  `--draft` replays the written draft too. `keys` always runs with learning off
  and mirrors the schema pinned by `-s/--schema`.
- Exit codes: `0` ok · `1` untypable graphemes (listed like `sime check`) ·
  `2` typable, but no key sequence replayed to the text · `3` any other error
  (draft exists, unknown schema, …). With `--json`, every outcome is one JSON
  object on stdout. Failures have `"ok": false`, `"kind"` (`untypable` |
  `unverified` | `error`), `"error"` and `"issues"`.

JSON contract:
```json
{
  "ok": true, "schema": "sno_jpn_wubi86_eng", "draft": null,
  "text": "你好", "keys": "wqvb1", "verified": true,
  "tokens": [{"text":"你好","combo":"wqvb1","kind":"dictionary",
              "dictionary":"sno_wubi","code":"wqvb","candidate":1,"page":1}],
  "issues": []
}
```
Failure keeps the same top-level keys with `"ok": false`, `"verified": false`,
`"keys": ""`, `"tokens": []`, an `"error"` message and `"issues"` objects
(`{"line","col","text","codepoints","reason"}`, identical to `check --json`).
Token `kind` is `dictionary`, `punctuation` or `ascii`; optional fields are
`dictionary`, `code`, `candidate`, `page`.

`--draft <name>` writes one key chunk per token in the existing draft layout and
pins the active schema. An existing draft is refused unless `--force` is given
(which restarts it).

## Drafts: composing step by step

```sh
sime draft new m1                         # -s <schema> pins a schema for this draft
sime draft type m1 otoiawase              # prints text, preedit and the candidate page
sime draft type m1 3                      # → お問い合わせ
sime draft type m1 'arigatou1{space}'     # remembered combos go in one call
sime draft undo m1                        # drop the last typed chunk
sime draft show m1 --json                 # {"text","composing","preedit","candidates":[{label,text,comment}],"combo",…}
sime draft text m1                        # committed text, for piping onwards (--strict: exit 2 while still composing)
sime draft ls / sime draft rm m1
```

Files live in `~/.local/share/sime/drafts/<name>/` (or `--drafts-dir` / `SIME_DRAFTS`):
- `keys` is one typed chunk per line, and the only thing that's read back.
- `view.json` and `text` are rewritten after every call, for anyone watching.

Each call replays `keys` with learning off, so the result is reproducible. Keys only: non-ASCII characters are refused, so all text has to come out of the IME. Keys rime doesn't handle act like in a text field: a space after a commit inserts a space, and `{BackSpace}` deletes committed text.

Pager keys: `j`/`k` or arrows to scroll, `space`/`b` to page, `g`/`G` for top/bottom, a number then Enter to pick it, `q` to quit.

Overrides: `--librime`, `--shared-dir`, `--rime-dir` (the config dir to mirror, default `~/Library/Rime`), and `-s/--schema`. Each has a matching env var: `SIME_LIBRIME`, `SIME_SHARED_DIR`, `SIME_RIME_DIR`, `SIME_SCHEMA`.

Notes
- Input goes through rime as key presses, so processors and lua see it exactly as if you typed it. Anything committed mid-input (space, auto-commit) is reported as `committed`.
- With `--learn`, picks teach sime's own userdb, which is separate from your IME's.
- Your schema's lua runs on every replay too. sime sets `RIME_LLM_OFF=1`, which turns rime-snomiao's LLM candidate filter into a pass-through (no background Ollama jobs, no 🤖 candidates, results that don't drift with its cache). `RIME_LLM_OFF=0 sime …` keeps it on.
- Compiled tables are reused from `<rime-dir>/build`. Nothing is written into your IME's dir.

Ideas and planned subcommands are tracked in [BACKLOG.md](BACKLOG.md).
