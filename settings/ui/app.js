import { languages, defaults, normalize, matrix, compile, lookup, serialize, prefixes, shortcuts } from './model.js';
import { words } from './lexicon.js';

const $ = id => document.getElementById(id);
const invoke = window.__TAURI__?.core.invoke;
const storageKey = 'rime-snomiao-language-profile-v1';
const name = id => languages.find(l => l.id === id).name;
let profile = defaults(), storageError = false, index, hits;
try {
  const saved = localStorage.getItem(storageKey);
  if (saved) profile = normalize(JSON.parse(saved));
} catch { storageError = true; }

function save() {
  try {
    localStorage.setItem(storageKey, JSON.stringify(profile));
    storageError = false;
  } catch { storageError = true; }
  $('feedback').textContent = '';
  render();
}

for (const key of ['native', 'learning']) {
  for (const language of languages) {
    const label = document.createElement('label');
    const input = document.createElement('input');
    input.type = 'checkbox';
    input.value = language.id;
    input.setAttribute('aria-label', language.name);
    input.addEventListener('change', () => {
      profile[key] = input.checked ? [...profile[key], language.id] : profile[key].filter(id => id !== language.id);
      save();
    });
    label.append(input, language.native);
    $(key).append(label);
  }
}
for (const input of document.querySelectorAll('[name=mode]')) {
  input.addEventListener('change', () => { profile.mode = input.value; save(); });
}
for (const [key, values] of [['prefix', prefixes], ['shortcut', shortcuts]]) {
  for (const value of values) {
    $(key).add(new Option(value === 'off' ? 'Off' : value.replace('Control+', 'Ctrl + ').replace('Shift+', 'Shift + ').replace(/.$/, c => c.toUpperCase()), value));
  }
  $(key).onchange = () => { profile[key] = $(key).value; save(); };
}
$('mixed').onchange = () => { profile.mixedInput = $('mixed').checked; save(); };
$('export').onclick = () => {
  const blob = new Blob([JSON.stringify({ version: 1, offlineFirst: true, onlineFallback: false, ...profile }, null, 2)], { type: 'application/json' });
  const link = document.createElement('a');
  link.href = URL.createObjectURL(blob);
  link.download = 'rime-language-preferences.json';
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 1000);
};

function renderMatrix() {
  const table = $('matrix');
  table.replaceChildren();
  const cells = matrix(profile);
  if (!cells.length) {
    table.createCaption().textContent = 'Choose at least one language in each row.';
    return;
  }
  const row = table.createTHead().insertRow();
  for (const title of ['From → To', ...profile.learning.map(name)]) {
    const th = document.createElement('th');
    th.textContent = title;
    th.scope = 'col';
    row.append(th);
  }
  const body = table.createTBody();
  for (const source of profile.native) {
    const row = body.insertRow();
    const th = document.createElement('th');
    th.scope = 'row';
    th.textContent = languages.find(l => l.id === source).reading;
    row.append(th);
    for (const cell of cells.filter(c => c.from === source)) {
      const td = row.insertCell();
      if (cell.direct) { td.textContent = 'Direct'; continue; }
      const input = document.createElement('input');
      input.type = 'checkbox';
      input.checked = cell.enabled;
      input.setAttribute('aria-label', name(source) + ' to ' + name(cell.to));
      input.onchange = () => {
        profile.disabled = input.checked ? profile.disabled.filter(k => k !== cell.key) : [...profile.disabled, cell.key];
        save();
        $(input.id).focus();
      };
      input.id = cell.key;
      td.append(input);
    }
  }
}

function insert(text) {
  const output = $('output');
  output.setRangeText(text, output.selectionStart, output.selectionEnd, 'end');
  $('query').value = '';
  $('query').focus();
  preview();
}
function preview() {
  const input = $('query').value;
  hits = lookup(index, profile, input);
  const container = $('candidates');
  container.replaceChildren();
  if (!hits.length) {
    container.textContent = !input ? 'Ready for another word.' :
      profile.mode === 'lookup' && !input.startsWith(profile.prefix) ? 'Start with ' + profile.prefix + ' for a lookup.' :
      'No match in the selected dictionary.';
  }
  for (const hit of hits) {
    const button = document.createElement('button');
    const hint = document.createElement('small');
    hint.textContent = hit.hint;
    button.append(hit.text, hint);
    button.onclick = () => insert(hit.text);
    container.append(button);
  }
}
$('query').oninput = preview;
$('query').onkeydown = e => {
  if (e.isComposing) return;
  if (e.ctrlKey && e.shiftKey && !e.altKey && !e.metaKey && profile.shortcut === 'Control+Shift+' + e.key.toLowerCase()) {
    e.preventDefault();
    profile.mode = profile.mode === 'learn' ? 'write' : 'learn';
    save();
  } else if (hits.length && (e.key === ' ' || e.key === 'Enter')) {
    e.preventDefault();
    insert(hits[0].text);
  }
};

async function integrate(apply) {
  $('apply').disabled = $('detach').disabled = true;
  try {
    if (apply) {
      const { mode, prefix, shortcut } = profile;
      const path = await invoke('apply_languages', { mode, prefix, shortcut, entries: serialize(index) });
      $('feedback').textContent = 'Saved to ' + path + '. Redeploy Rime to load this profile.';
    } else {
      await invoke('detach_languages');
      $('feedback').textContent = 'Patch removed. Redeploy Rime to disconnect the dictionary.';
    }
  } catch (error) { $('feedback').textContent = String(error); }
  finally { $('apply').disabled = !index.size; $('detach').disabled = false; }
}
$('apply').onclick = () => integrate(true);
$('detach').onclick = () => integrate(false);
$('apply').hidden = $('detach').hidden = !invoke;

function render() {
  for (const key of ['native', 'learning']) {
    for (const input of $(key).querySelectorAll('input')) input.checked = profile[key].includes(input.value);
  }
  for (const input of document.querySelectorAll('[name=mode]')) input.checked = input.value === profile.mode;
  $('prefix').value = profile.prefix;
  $('shortcut').value = profile.shortcut;
  $('mixed').checked = profile.mixedInput;
  $('coverage').textContent = words.length + ' everyday words and phrases per direction. Direct spelling stays on for each target.';
  $('summary').textContent = profile.learning.map(name).join(' + ') || 'Choose a learning language';
  $('example').textContent = 'Try ' + profile.prefix + 'hello for hints in any mode. The shortcut lasts until the input session ends.';
  $('status').textContent = storageError ? 'Local storage is unavailable. Export your profile to keep it.' :
    invoke ? 'Draft saved locally. Apply, then redeploy Rime to activate changes.' : 'Saved in this browser. Use the desktop app to apply changes to Rime.';
  renderMatrix();
  index = compile(profile);
  $('apply').disabled = !index.size;
  $('examples').replaceChildren();
  for (const word of ['francais', 'owenhewase', 'hello', 'xuekou', 'ou', 'nihao', 'arigatou', 'bonjour', 'gakkou']) {
    const query = (profile.mode === 'lookup' ? profile.prefix : '') + word;
    if (!lookup(index, profile, query).length) continue;
    const item = document.createElement('button');
    item.textContent = query;
    item.onclick = () => { $('query').value = query; $('query').focus(); preview(); };
    $('examples').append(item);
    if ($('examples').children.length === 4) break;
  }
  preview();
}
render();
