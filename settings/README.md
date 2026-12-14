# Rime Snomiao language settings

This Tauri 2 app adds an optional offline dictionary to the `sno_jpn_wubi86_eng` schema. It covers 114 words and phrases across Chinese, English, Japanese and French. All 12 translation directions are available. The matrix controls these extra suggestions. Existing Rime translators and filters continue to run independently.

## Try it

With Bun, Rust and the Tauri platform prerequisites installed, run these commands from `settings/`.

```sh
bun install --frozen-lockfile
bun run dev
```

On macOS, `bun run build --debug --bundles app` creates a local application in `src-tauri/target/debug/bundle/macos/`.

1. Choose familiar languages and target languages. Uncheck a direction to suppress its translations. Each target still accepts its own spelling.
2. Try the examples in the panel. Click a candidate or press Space to insert it into the practice box. Practice text is never written to the dictionary.
3. To use the profile in your IME, install the Snomiao schema with librime-lua support, select **Apply to Rime**, then redeploy through the Rime menu. Select the Snomiao Japanese/Wubi/English schema and leave ASCII mode.
4. **Disconnect** removes the managed schema patch. Redeploy again. The local draft, Lua module and generated table remain available for reuse.

| Type | Expected suggestion with the default profile |
| --- | --- |
| `francais` or `francasi` | français |
| `ou` | où and ou |
| `coeur` | cœur |
| `owenhewase` | お問い合せ with the reading otoiawase |
| `xuekou` | école and 学校 from pinyin *xue* and romaji *kou* |
| `hello`, `nihao` or `konnichiwa` | bonjour |
| `Fhello` | A single lookup with hints in any mode |

**Learn** adds readings or glosses. **Write** hides them. **Look up** waits for the selected uppercase prefix. Ctrl+Shift+L toggles Learn and Write for the current Rime input session. The app also offers Ctrl+Shift+U, Ctrl+Shift+G and Off. Applying a profile sets the mode for new sessions. The available prefixes are F, T, V and L. P and J stay available to the base schema.

## Coverage and storage

The dictionary uses lowercase ASCII keys without spaces. French spelling folds accents, punctuation and œ. For spellings of at least five letters, it also considers one missing, extra, substituted or transposed letter. Exact spellings rank first. Mixed input combines aligned pinyin and romaji components on supported entries. This is a starter phrasebook with finite coverage. Add entries in `ui/lexicon.js`, rebuild and apply again to extend it.

The app saves the draft in local storage. **Export profile** creates a JSON copy of the preferences. Applying writes the following files under the Rime user directory.

- `sno_jpn_wubi86_eng.custom.yaml` registers the processor, translator and prefix.
- `lua/sno_languages.lua` loads the table and handles mode changes and candidates.
- `sno_languages.tsv` contains the selected settings and precomputed lookup keys.

The app checks for the schema in `~/Library/Rime` on macOS, `%APPDATA%/Rime` on Windows, and the standard Fcitx5, IBus and Fcitx user directories on Linux, in that order. A conflicting custom patch stops Apply before writing. The dictionary has no network fallback. Any separately installed Ollama filter stays independent.

## Verification

```sh
bun test
cargo test --manifest-path src-tauri/Cargo.toml
bash tests/rime.sh
```

The macOS integration test uses the installed Squirrel libraries and a matching `rime_api.h` in `$RIME_INCLUDE` or `~/.cache/rime-harness/inc`. It builds a temporary profile, checks the candidate text, comments, Space commit, mixed readings, one-shot lookup and persistent shortcut, and replaces an optional Ollama filter with a pass-through in that profile if present. It prints the temporary directory for inspecting Rime logs.
