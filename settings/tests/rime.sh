#!/usr/bin/env bash
# Exercise real candidates and commits in a disposable Squirrel user directory.
set -eu
cd "$(dirname "$0")/../.."
app="/Library/Input Methods/Squirrel.app/Contents"
frameworks="$app/Frameworks"
dir=$(mktemp -d)
u="$dir/user"
echo "Isolated test data in $dir"
mkdir -p "$dir/home" "$u"
clang settings/tests/rime.c -I"${RIME_INCLUDE:-$HOME/.cache/rime-harness/inc}" \
  "$frameworks/librime.1.dylib" "$frameworks/rime-plugins/librime-lua.dylib" \
  -Wl,-rpath,"$frameworks" -Wl,-rpath,"$frameworks/rime-plugins" -o "$dir/run"
cp -R Rime/. "$u/"
# Reuse only compiled dictionaries, never personal user databases or settings.
if [ -d "$HOME/Library/Rime/build" ]; then
  mkdir -p "$u/build"
  find "$HOME/Library/Rime/build" -name '*.bin' -exec cp {} "$u/build/" \;
fi
sed 's/PREFIX/F/' settings/src-tauri/languages.patch.yaml > "$u/sno_jpn_wubi86_eng.custom.yaml"
# Isolate the unrelated Ollama filter so this test makes no model calls.
sed -i '' 's/^llm_filter = require("llm_filter")/llm_filter = function(input) for c in input:iter() do yield(c) end end/' "$u/rime.lua"
{
  printf 'sno1\tlearn\tF\tControl+Shift+l\n'
  bun -e 'import {compile,defaults,serialize} from "./settings/ui/model.js";process.stdout.write(serialize(compile(defaults())))'
} > "$u/sno_languages.tsv"
export HOME="$dir/home"
"$dir/run" "$app/SharedSupport" "$u" francais francasi ou owenhewase 'owenhewase{space}' Fhello xuekou \
  'francais{space}' '{Control+Shift+l}francais' francais Ffrancais 'francais{Control+Shift+L}' > "$dir/result"
cat "$dir/result"
grep -Fq $'francais{space}\tcommit=français' "$dir/result"
grep -Fq $'francasi\tfrançais|' "$dir/result"
grep -Fq $'ou\toù|哪里\tou|或者' "$dir/result"
grep -Fq $'owenhewase\tお問い合せ|otoiawase' "$dir/result"
grep -Fq $'owenhewase{space}\tcommit=お問い合せ' "$dir/result"
grep -Fq $'Fhello\tbonjour|你好' "$dir/result"
grep -Fq $'xuekou\técole|学校\t学校|gakkou' "$dir/result"
grep -Fq $'{Control+Shift+l}francais\tfrançais|\t' "$dir/result"
grep -Fq $'francais\tfrançais|\t' "$dir/result"
grep -Fq $'Ffrancais\tfrançais|法语' "$dir/result"
grep -Fq $'francais{Control+Shift+L}\tfrançais|法语' "$dir/result"
sed -i '' '1s/learn/lookup/' "$u/sno_languages.tsv"
SNO_PREBUILT=1 "$dir/run" "$app/SharedSupport" "$u" francais Ffrancais francais > "$dir/lookup"
cat "$dir/lookup"
grep -Fq $'Ffrancais\tfrançais|法语' "$dir/lookup"
if grep -q '^francais.*français' "$dir/lookup"; then exit 1; fi
echo 'Rime checks passed'
