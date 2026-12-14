import { test, expect } from 'bun:test';
import { compile, defaults, lookup, matrix, normalize, serialize } from './ui/model.js';
import { words } from './ui/lexicon.js';

const profile = defaults();
const index = compile(profile);
const query = (input, change = {}) => lookup(index, { ...profile, ...change }, input);

test('normalization drops unknown languages, malformed preferences and reserved prefixes', () => {
  const p = normalize({ native: ['zh', 'zh', 'unknown', 'en'], learning: ['ja'], prefix: 'J', shortcut: 'invalid', disabled: ['zh:ja', 'x'] });
  expect(p.native).toEqual(['zh', 'en']);
  expect(p.prefix).toBe('F');
  expect(p.shortcut).toBe(profile.shortcut);
  expect(p.disabled).toEqual(['zh:ja']);
  expect(matrix(p).map(c => c.enabled)).toEqual([false, true]);
});

test('every route has real data and reversible direction controls', () => {
  const sample = { en: 'hello', fr: 'bonjour', zh: 'nihao', ja: 'konnichiwa' };
  const text = { ...sample, zh: '你好', ja: 'こんにちは' };
  for (const [from, key] of Object.entries(sample)) {
    for (const to of Object.keys(sample)) {
      const p = normalize({ native: [from], learning: [to] });
      expect(compile(p).get(key)?.has(text[to])).toBe(true);
      p.disabled = [from + ':' + to];
      expect(compile(p).get(key)?.has(text[to]) ?? false).toBe(from === to);
    }
  }
});

test('exact accents precede fuzzy results and meaningful pairs survive', () => {
  for (const spelling of ['francais', 'francasi', 'francaiss', 'frncais', 'francxis']) {
    expect(query(spelling)[0].text).toBe('français');
  }
  expect(query('ou').map(r => r.text)).toEqual(['où', 'ou']);
  expect(query('coeur')[0].text).toBe('cœur');
  expect(query('francais')[0].fuzzy).toBe(false);
  expect(query('ecole')[0].text).toBe('école');
  expect(query('zzzzzz')).toEqual([]);
});

test('mixed readings use aligned components and honor both inputs', () => {
  expect(query('owenhewase')[0]).toMatchObject({ text: 'お問い合せ', hint: 'otoiawase' });
  const fr = { ...profile, learning: ['fr'] };
  expect(lookup(compile(fr), fr, 'owenhewase')[0].text).toBe('demande de renseignements');
  expect(query('xuekou').map(r => r.text)).toEqual(['école', '学校']);
  expect(query('denhua')[0].text).toBe('téléphone');
  for (const change of [{ mixedInput: false }, { disabled: ['zh:fr', 'zh:ja'] }]) {
    const p = { ...profile, ...change };
    const local = compile(p);
    expect(lookup(local, p, 'owenhewase')).toEqual([]);
    expect(lookup(local, p, 'xuekou')).toEqual([]);
    expect(lookup(local, p, 'otoiawase')[0].hint).toBe('otoiawase');
  }
});

test('prefix is one-shot and write mode hides hints', () => {
  const p = { mode: 'lookup', prefix: 'T' };
  expect(query('hello', p)).toEqual([]);
  expect(query('Thello', p)[0]).toMatchObject({ text: 'bonjour', hint: '你好' });
  expect(query('hello', p)).toEqual([]);
  expect(query('hello', { mode: 'write' })[0].hint).toBe('');
  expect(query('Fhello', { mode: 'write' })[0].hint).toBe('你好');
});

test('all readings align and exported data follows the Lua format', () => {
  for (const { code } of words) {
    expect(code.zh.split(' ').length).toBe(code.ja.split(' ').length);
  }
  const rows = serialize(index).trimEnd().split('\n');
  expect(rows.every(line => /^[a-z?]+\t[01]\t[^\t]+\t[^\t]*$/.test(line))).toBe(true);
  expect(rows).toContain('owenhewase\t0\tお問い合せ\totoiawase');
  expect(rows).toContain('francais\t0\tfrançais\t法语');
});
