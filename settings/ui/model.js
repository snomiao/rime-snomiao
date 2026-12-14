import { words, french } from './lexicon.js';

export const languages = [
  { id: 'zh', name: 'Chinese', native: '中文', reading: 'Pinyin' },
  { id: 'en', name: 'English', native: 'English', reading: 'English' },
  { id: 'ja', name: 'Japanese', native: '日本語', reading: 'Romaji' },
  { id: 'fr', name: 'French', native: 'Français', reading: 'French' },
];
const ids = languages.map(l => l.id);
export const prefixes = ['F', 'T', 'V', 'L']; // J and P already belong to the base schema.
export const shortcuts = ['Control+Shift+l', 'Control+Shift+u', 'Control+Shift+g', 'off'];
export const defaults = () => ({
  native: ['zh', 'en', 'ja'], learning: ['fr', 'ja'], disabled: [],
  mode: 'learn', prefix: 'F', shortcut: shortcuts[0], mixedInput: true,
});
export function normalize(value) {
  const list = key => [...new Set(Array.isArray(value?.[key]) ? value[key] : [])];
  return {
    native: list('native').filter(id => ids.includes(id)),
    learning: list('learning').filter(id => ids.includes(id)),
    disabled: list('disabled').filter(k => typeof k === 'string' && /^(zh|en|ja|fr):(zh|en|ja|fr)$/.test(k)),
    mode: ['write', 'lookup', 'learn'].includes(value?.mode) ? value.mode : 'learn',
    prefix: prefixes.includes(value?.prefix) ? value.prefix : 'F',
    shortcut: shortcuts.includes(value?.shortcut) ? value.shortcut : shortcuts[0],
    mixedInput: value?.mixedInput !== false,
  };
}
export function matrix(profile) {
  return profile.native.flatMap(from => profile.learning.map(to => {
    const key = from + ':' + to;
    return { from, to, key, direct: from === to, enabled: from === to || !profile.disabled.includes(key) };
  }));
}

const fold = s => s.toLowerCase().replaceAll('œ', 'oe').normalize('NFD').replace(/[^a-z]/g, '');
function combinations(parts) {
  return parts.reduce((keys, choices) => keys.flatMap(k => choices.map(c => k + c)), ['']);
}

// Compile once on Apply. Lua only reads data and probes a few keys per keystroke.
export function compile(profile) {
  const index = new Map();
  const active = new Set(matrix(profile).filter(c => c.enabled).map(c => c.key));
  function add(key, text, hint, fuzzy = false) {
    if (!index.has(key)) index.set(key, new Map());
    const rows = index.get(key);
    if (!rows.has(text) || (rows.get(text).fuzzy && !fuzzy)) rows.set(text, { text, hint, fuzzy });
  }
  function spelling(text, hint) {
    const key = fold(text);
    add(key, text, hint);
    if (key.length < 5) return;
    for (let i = 0; i <= key.length; i++) {
      const left = key.slice(0, i), right = key.slice(i);
      add(left + '?' + right, text, hint, true); // extra letter
      if (!right) continue;
      add(left + '?' + right.slice(1), text, hint, true);
      add(left + right.slice(1), text, hint, true);
      if (right.length > 1) add(left + right[1] + right[0] + right.slice(2), text, hint, true);
    }
  }
  // In お問い合せ, the two kanji may be read in Mandarin while the kana stay Japanese.
  const inquiry = words.find(w => w.text.en === 'inquiry');
  const inquiryKeys = combinations([['o'], ['toi', 'wen'], ['a', 'he'], ['wase']]);
  if (profile.learning.includes('ja')) {
    const keys = profile.mixedInput && active.has('zh:ja') ? inquiryKeys : ['otoiawase'];
    for (const key of keys) add(key, 'お問い合せ', 'otoiawase');
  }
  for (const to of profile.learning) {
    const accepts = from => from === to || active.has(from + ':' + to);
    const gloss = profile.native.find(from => from !== to && accepts(from));
    for (const { text, code } of words) {
      const hint = [to === 'ja' || to === 'zh' ? fold(code[to]) : '', gloss ? text[gloss] : ''].filter(Boolean).join(' · ');
      if (to === 'fr') spelling(text.fr, hint);
      for (const from of ids) {
        if (accepts(from)) add(fold(code[from]), text[to], hint);
      }
      if (profile.mixedInput && accepts('zh') && accepts('ja') && code.zh.includes(' ')) {
        const ja = code.ja.split(' ');
        const parts = code.zh.split(' ').map((syllable, i) => [syllable, ja[i]]);
        for (const key of combinations(parts)) add(key, text[to], hint);
      }
    }
    if (to !== 'ja' && profile.mixedInput && accepts('zh') && accepts('ja')) {
      for (const key of inquiryKeys) add(key, inquiry.text[to], 'otoiawase');
    }
    if (to === 'fr') {
      for (const text of french) spelling(text, 'FR');
      spelling('s’il vous plaît', 'FR');
      spelling('crème brûlée', 'FR');
      spelling('c’est', 'FR');
    }
  }
  return index;
}

export function lookup(index, profile, input) {
  const once = input.startsWith(profile.prefix);
  if (!once && profile.mode === 'lookup') return [];
  const key = fold(once ? input.slice(1) : input);
  if (!key || key.length > 64) return [];
  const hits = new Map();
  const collect = (k, fuzzy) => {
    for (const row of index.get(k)?.values() ?? []) {
      if (row.fuzzy === fuzzy && !hits.has(row.text)) hits.set(row.text, {
        ...row, hint: once || profile.mode === 'learn' ? row.hint : '',
      });
    }
  };
  collect(key, false);
  for (let i = 0; i < key.length; i++) collect(key.slice(0, i) + '?' + key.slice(i + 1), true);
  collect(key, true);
  return [...hits.values()].slice(0, 8);
}
export function serialize(index) {
  const lines = [];
  for (const [key, rows] of index) for (const { text, hint, fuzzy } of rows.values()) {
    lines.push([key, fuzzy ? '1' : '0', text, hint].join('\t'));
  }
  return lines.join('\n') + '\n';
}
