//! `sime keys`: turn text back into deterministic Rime key sequences.
//!
//! Text is NFC-normalised, ASCII runs are typed in ascii mode via a Shift tap,
//! and the rest is segmented against the active schema's dictionaries. Every
//! token's combo is replayed through the same key path `draft` uses and then
//! the concatenated combo is replayed once more before it is returned.

use crate::check;
use crate::dictindex;
use crate::keys;
use crate::rime::{Candidate, Context, Rime};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use unicode_segmentation::UnicodeSegmentation;

const MAX_TOKEN_GRAPHEMES: usize = 32;
const MAX_CANDIDATES: usize = 4096;
const PUNCT_TRIGGERS: &[&str] = &[
    ",", ".", "!", "?", ":", ";", "'", "\"", "(", ")", "[", "]", "{", "}", "<", ">", "\\", "|",
    "/", "*", "$", "%", "&", "@", "#", "^", "~", "-", "_", "+", "=", "`",
];

#[derive(Clone, Debug)]
pub struct GenToken {
    pub text: String,
    pub combo: String,
    pub kind: &'static str,
    pub dictionary: Option<String>,
    pub code: Option<String>,
    pub candidate: Option<usize>,
    pub page: Option<usize>,
}

pub struct Generated {
    pub text: String,
    pub keys: String,
    pub schema: String,
    pub tokens: Vec<GenToken>,
}

pub enum GenError {
    Fatal(String),
    Untypable { text: String, message: String, issues: Vec<check::Issue> },
}

impl GenError {
    fn fatal(msg: impl Into<String>) -> Self {
        GenError::Fatal(msg.into())
    }
}

impl Generated {
    pub fn json(&self, draft: Option<&str>) -> Value {
        let tokens: Vec<Value> = self
            .tokens
            .iter()
            .map(|t| {
                let mut o = json!({"text": t.text, "combo": t.combo, "kind": t.kind});
                if let Some(d) = &t.dictionary {
                    o["dictionary"] = json!(d);
                }
                if let Some(c) = &t.code {
                    o["code"] = json!(c);
                }
                if let Some(n) = t.candidate {
                    o["candidate"] = json!(n);
                }
                if let Some(p) = t.page {
                    o["page"] = json!(p);
                }
                o
            })
            .collect();
        json!({
            "ok": true,
            "schema": self.schema,
            "draft": draft,
            "text": self.text,
            "keys": self.keys,
            "verified": true,
            "tokens": tokens,
            "issues": [],
        })
    }
}

pub fn failure_json(text: &str, schema: Option<&str>, draft: Option<&str>, message: &str, issues: &[check::Issue]) -> Value {
    json!({
        "ok": false,
        "schema": schema,
        "draft": draft,
        "text": text,
        "keys": "",
        "verified": false,
        "tokens": [],
        "error": message,
        "issues": check::issues_json(issues),
    })
}

pub fn generate(
    rime: &Rime,
    raw: &str,
    source: &Path,
    shared: &Path,
    cache_dir: &Path,
) -> Result<Generated, GenError> {
    let cs = check::Charset::load(source, cache_dir).map_err(GenError::fatal)?;
    crate::rime::trace("charset");
    let (text, precheck) = check::check(raw, &cs);
    if !precheck.is_empty() {
        return Err(GenError::Untypable {
            text,
            message: format!("{} character(s) cannot be typed with this IME", precheck.len()),
            issues: precheck,
        });
    }
    let schema = rime.status().schema_id;

    let graphemes: Vec<String> = text.graphemes(true).map(String::from).collect();
    let resolver = if graphemes.iter().all(|g| is_ascii_grapheme(g)) {
        None
    } else {
        let wanted = wanted_substrings(&graphemes);
        let info = load_schema_info(&schema, source, shared);
        crate::rime::trace("schema info");
        let files = collect_dict_files(&info.dictionaries, source, shared);
        crate::rime::trace("dict files");
        let map = build_reverse_index(&files, &wanted, cache_dir, &schema).map_err(GenError::fatal)?;
        crate::rime::trace("index lookup");
        Some(Resolver {
            map,
            prefixes: info.prefixes,
            suffixes: info.suffixes,
        })
    };

    struct RawToken {
        text: String,
        ascii: bool,
        start: usize,
    }
    let mixed = resolver.as_ref().map(|r| mixed_entries(&graphemes, rime, r)).unwrap_or_default();
    let mut mixed_at = mixed.iter().peekable();
    let mut raw_tokens: Vec<RawToken> = vec![];
    let mut pos = 0;
    while pos < graphemes.len() {
        let stop = mixed_at.peek().map(|m| m.0).unwrap_or(graphemes.len());
        if pos == stop {
            let &(start, end) = mixed_at.next().unwrap();
            raw_tokens.push(RawToken { text: graphemes[start..end].concat(), ascii: false, start });
            pos = end;
        } else if is_ascii_grapheme(&graphemes[pos]) {
            let start = pos;
            while pos < stop && is_ascii_grapheme(&graphemes[pos]) {
                pos += 1;
            }
            raw_tokens.push(RawToken { text: graphemes[start..pos].concat(), ascii: true, start });
        } else {
            let start = pos;
            while pos < stop && !is_ascii_grapheme(&graphemes[pos]) {
                pos += 1;
            }
            let span = &graphemes[start..pos];
            for (local, tok) in segment(span, rime, resolver.as_ref()) {
                raw_tokens.push(RawToken { text: tok, ascii: false, start: start + local });
            }
        }
    }

    crate::rime::trace("segment");
    rime.set_option("ascii_mode", false);
    rime.clear();
    rime.take_commit();

    let mut tokens: Vec<GenToken> = vec![];
    for rt in raw_tokens {
        if rt.ascii {
            let combo = ascii_combo(&rt.text);
            let k = keys::parse(&combo).map_err(GenError::fatal)?;
            let mut out = String::new();
            keys::type_keys(rime, &k, &mut out);
            let st = rime.status();
            let ctx = rime.context();
            if out != rt.text || st.is_composing || !ctx.preedit.is_empty() {
                let (line, col) = line_col(&graphemes, rt.start);
                return Err(GenError::Untypable {
                    text: text.clone(),
                    message: "ASCII passthrough could not be replayed".into(),
                    issues: vec![check::Issue {
                        line,
                        col,
                        grapheme: rt.text,
                        reason: "ASCII passthrough is not supported by this schema",
                    }],
                });
            }
            tokens.push(GenToken {
                text: rt.text,
                combo,
                kind: "ascii",
                dictionary: None,
                code: None,
                candidate: None,
                page: None,
            });
        } else {
            let r = resolver.as_ref().expect("resolver exists for non-ASCII token");
            match r.resolve_sequential(rime, &rt.text) {
                Some(resolved) => tokens.push(GenToken {
                    text: resolved.text,
                    combo: resolved.combo,
                    kind: resolved.kind,
                    dictionary: resolved.dictionary,
                    code: resolved.code,
                    candidate: resolved.candidate,
                    page: resolved.page,
                }),
                None => {
                    let (line, col) = line_col(&graphemes, rt.start);
                    return Err(GenError::Untypable {
                        text: text.clone(),
                        message: "1 grapheme(s)/token(s) cannot be typed with this IME".into(),
                        issues: vec![check::Issue {
                            line,
                            col,
                            grapheme: rt.text,
                            reason: "no Rime key combo produces this text",
                        }],
                    });
                }
            }
        }
    }

    let keys: String = tokens.iter().map(|t| t.combo.as_str()).collect();
    let joined: String = tokens.iter().map(|t| t.text.as_str()).collect();
    if joined != text {
        return Err(GenError::fatal("internal error: token text does not reconstruct input"));
    }
    Ok(Generated { text, keys, schema, tokens })
}

/// Replay a generated combo sequence on a fresh Rime session.
pub fn verify(rime: &Rime, keys: &str, expected: &str) -> bool {
    rime.set_option("ascii_mode", false);
    rime.clear();
    rime.take_commit();
    let Ok(k) = keys::parse(keys) else { return false };
    let mut text = String::new();
    keys::type_keys(rime, &k, &mut text);
    let st = rime.status();
    let ctx = rime.context();
    text == expected && !st.is_composing && ctx.preedit.is_empty()
}

fn is_ascii_grapheme(g: &str) -> bool {
    !g.is_empty()
        && g.chars()
            .all(|c| c.is_ascii() && ((' '..='~').contains(&c) || c == '\n' || c == '\t'))
}

fn line_col(graphemes: &[String], index: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col = 1;
    for g in graphemes.iter().take(index) {
        if g == "\n" {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

/// A literal ASCII run, wrapped in two Shift taps so it goes through ascii mode
/// and leaves the session back in IME mode.
pub fn ascii_combo(text: &str) -> String {
    let mut s = String::from("{ShiftTap}");
    for c in text.chars() {
        match c {
            '{' => s.push_str("{braceleft}"),
            '}' => s.push_str("{braceright}"),
            '\n' => s.push_str("{Return}"),
            '\t' => s.push_str("{Tab}"),
            c => s.push(c),
        }
    }
    s.push_str("{ShiftTap}");
    s
}

fn encode_plain(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '{' => out.push_str("{braceleft}"),
            '}' => out.push_str("{braceright}"),
            '\n' => out.push_str("{Return}"),
            '\t' => out.push_str("{Tab}"),
            c => out.push(c),
        }
    }
    out
}

fn cli_probe(rime: &Rime, seq: &str) -> Result<(String, bool, Context), String> {
    let k = keys::parse(seq)?;
    let mut out = String::new();
    keys::type_keys(rime, &k, &mut out);
    let composing = rime.status().is_composing;
    let ctx = rime.context();
    Ok((out, composing, ctx))
}

#[derive(Clone)]
struct CodeEntry {
    code: String,
    dictionary: String,
}

#[derive(Clone)]
struct Resolved {
    text: String,
    combo: String,
    kind: &'static str,
    dictionary: Option<String>,
    code: Option<String>,
    candidate: Option<usize>,
    page: Option<usize>,
}

fn prefer_punctuation(g: &str) -> bool {
    matches!(
        g,
        "，" | "。" | "！" | "？" | "：" | "；" | "“" | "”" | "‘" | "’" | "（" | "）" | "【"
            | "】" | "「" | "」" | "『" | "』" | "《" | "》" | "、" | "…" | "—" | "～" | "￥"
            | "·" | "×" | "÷" | "©" | "®" | "™" | "±"
    )
}

struct Resolver {
    map: HashMap<String, Vec<CodeEntry>>,
    prefixes: HashMap<String, Vec<String>>,
    suffixes: HashMap<String, Vec<String>>,
}

impl Resolver {
    /// Non-mutating check used only while choosing segmentation boundaries.
    fn can_resolve(&self, rime: &Rime, token: &str) -> bool {
        if token.graphemes(true).count() <= 1 {
            return true;
        }
        let entries = self.map.get(token).cloned().unwrap_or_default();
        if entries.is_empty() {
            return false;
        }
        let variants = code_variants(&entries, &self.prefixes, &self.suffixes);
        for v in variants.iter().take(64) {
            let Ok((out, composing, ctx)) = cli_probe(rime, &v.seq) else { continue };
            if out == token && !composing && ctx.preedit.is_empty() {
                rime.clear();
                return true;
            }
            if out.is_empty() && composing && find_candidate(rime, &ctx, token).is_some() {
                rime.clear();
                return true;
            }
            rime.clear();
        }
        false
    }

    /// Resolve a token against the session's current state, committing it and
    /// leaving the session ready for the next token.
    fn resolve_sequential(&self, rime: &Rime, token: &str) -> Option<Resolved> {
        if token.graphemes(true).count() == 1 && prefer_punctuation(token) {
            if let Some(r) = self.resolve_punctuation_sequential(rime, token) {
                return Some(r);
            }
        }
        let entries = self.map.get(token).cloned().unwrap_or_default();
        let variants = code_variants(&entries, &self.prefixes, &self.suffixes);
        let mut best: Option<(usize, Variant, usize)> = None;
        for v in variants.iter().take(64) {
            // a pick needs at least one more key, so once a variant's code is
            // as long as the best combo so far it can't produce a shorter one
            if best.as_ref().is_some_and(|(l, _, _)| v.seq.chars().count() >= *l) {
                continue;
            }
            let Ok((out, composing, ctx)) = cli_probe(rime, &v.seq) else {
                rime.clear();
                continue;
            };
            if out == token && !composing && ctx.preedit.is_empty() {
                return Some(Resolved {
                    text: token.to_string(),
                    combo: v.seq.clone(),
                    kind: "dictionary",
                    dictionary: Some(v.dictionary.clone()),
                    code: Some(v.code.clone()),
                    candidate: None,
                    page: None,
                });
            }
            if out.is_empty() && composing {
                if let Some((idx, _)) = find_candidate(rime, &ctx, token) {
                    let suffix = if v.used_affix {
                        nav_suffix(idx, &ctx)
                    } else {
                        digit_suffix(idx, &ctx)
                    };
                    let len = v.seq.chars().count() + suffix.chars().count();
                    if best.as_ref().map_or(true, |(l, _, _)| len < *l) {
                        best = Some((len, v.clone(), idx));
                    }
                }
            }
            rime.clear();
        }
        if let Some((_, v, expected_idx)) = best {
            rime.clear();
            let Ok(k) = keys::parse(&v.seq) else { return None };
            let mut out = String::new();
            keys::type_keys(rime, &k, &mut out);
            let composing = rime.status().is_composing;
            let ctx = rime.context();
            if out.is_empty() && composing {
                if let Some((idx, _)) = find_candidate(rime, &ctx, token) {
                    if idx == expected_idx {
                        let suffix = if v.used_affix {
                            nav_suffix(idx, &ctx)
                        } else {
                            digit_suffix(idx, &ctx)
                        };
                        let Ok(sk) = keys::parse(&suffix) else { return None };
                        let mut sel_out = String::new();
                        keys::type_keys(rime, &sk, &mut sel_out);
                        let st = rime.status();
                        let c2 = rime.context();
                        if sel_out == token && !st.is_composing && c2.preedit.is_empty() {
                            let page_size = ctx.page_size.max(1);
                            return Some(Resolved {
                                text: token.to_string(),
                                combo: format!("{}{suffix}", v.seq),
                                kind: "dictionary",
                                dictionary: Some(v.dictionary.clone()),
                                code: Some(v.code.clone()),
                                candidate: Some(idx + 1),
                                page: Some(idx / page_size + 1),
                            });
                        }
                    }
                }
            }
        }
        if token.graphemes(true).count() == 1 {
            return self.resolve_punctuation_sequential(rime, token);
        }
        None
    }

    fn resolve_punctuation_sequential(&self, rime: &Rime, g: &str) -> Option<Resolved> {
        for trigger in PUNCT_TRIGGERS {
            rime.clear();
            let base = encode_plain(trigger);
            let Ok((mut out, composing, ctx)) = cli_probe(rime, &base) else {
                rime.clear();
                continue;
            };
            if out == g && !composing && ctx.preedit.is_empty() {
                return Some(Resolved {
                    text: g.to_string(),
                    combo: base,
                    kind: "punctuation",
                    dictionary: None,
                    code: None,
                    candidate: None,
                    page: None,
                });
            }
            if !composing && out.starts_with(g) && out.len() > g.len() {
                let extra = out
                    .graphemes(true)
                    .count()
                    .saturating_sub(g.graphemes(true).count());
                if extra > 0 {
                    return Some(Resolved {
                        text: g.to_string(),
                        combo: format!("{base}{}", "{BackSpace}".repeat(extra)),
                        kind: "punctuation",
                        dictionary: None,
                        code: None,
                        candidate: None,
                        page: None,
                    });
                }
            }
            if !composing && !out.is_empty() {
                // Another trigger committed a different punctuation char. Clear
                // nothing (there is no composition); just try the next trigger.
                out.clear();
                continue;
            }
            if out.is_empty() && composing {
                let exact = find_candidate(rime, &ctx, g);
                let extra_match = if exact.is_none() {
                    find_candidate_extra(rime, &ctx, g)
                } else {
                    None
                };
                if let Some((idx, _)) = exact {
                    let suffix = if *trigger == "/" { nav_suffix(idx, &ctx) } else { digit_suffix(idx, &ctx) };
                    let Ok(sk) = keys::parse(&suffix) else { return None };
                    let mut sel_out = String::new();
                    keys::type_keys(rime, &sk, &mut sel_out);
                    let st = rime.status();
                    let c2 = rime.context();
                    if sel_out == g && !st.is_composing && c2.preedit.is_empty() {
                        let page_size = ctx.page_size.max(1);
                        return Some(Resolved {
                            text: g.to_string(),
                            combo: format!("{base}{suffix}"),
                            kind: "punctuation",
                            dictionary: None,
                            code: None,
                            candidate: Some(idx + 1),
                            page: Some(idx / page_size + 1),
                        });
                    }
                    rime.clear();
                } else if let Some((idx, target, extra)) = extra_match {
                    let suffix = if *trigger == "/" { nav_suffix(idx, &ctx) } else { digit_suffix(idx, &ctx) };
                    let Ok(sk) = keys::parse(&suffix) else { return None };
                    let mut sel_out = String::new();
                    keys::type_keys(rime, &sk, &mut sel_out);
                    let st = rime.status();
                    let c2 = rime.context();
                    if sel_out == target && !st.is_composing && c2.preedit.is_empty() {
                        let page_size = ctx.page_size.max(1);
                        return Some(Resolved {
                            text: g.to_string(),
                            combo: format!("{base}{suffix}{}", "{BackSpace}".repeat(extra)),
                            kind: "punctuation",
                            dictionary: None,
                            code: None,
                            candidate: Some(idx + 1),
                            page: Some(idx / page_size + 1),
                        });
                    }
                    rime.clear();
                } else {
                    rime.clear();
                }
            }
        }
        None
    }
}

fn find_candidate(rime: &Rime, ctx: &Context, token: &str) -> Option<(usize, String)> {
    if ctx.page_no == 0 {
        if let Some(j) = ctx.candidates.iter().position(|c| c.text == token) {
            return Some((j, token.to_string()));
        }
    }
    let all: Vec<Candidate> = rime.candidates(MAX_CANDIDATES);
    all.iter()
        .position(|c| c.text == token)
        .map(|i| (i, token.to_string()))
}

fn find_candidate_extra(rime: &Rime, ctx: &Context, g: &str) -> Option<(usize, String, usize)> {
    let gn = g.graphemes(true).count();
    let pick = |cands: &[Candidate]| -> Option<(usize, String, usize)> {
        cands.iter().enumerate().find_map(|(i, c)| {
            if c.text.starts_with(g) && c.text != g {
                let cn = c.text.graphemes(true).count();
                if cn > gn {
                    return Some((i, c.text.clone(), cn - gn));
                }
            }
            None
        })
    };
    if ctx.page_no == 0 {
        if let Some((j, text, extra)) = pick(&ctx.candidates) {
            return Some((j, text, extra));
        }
    }
    let all: Vec<Candidate> = rime.candidates(MAX_CANDIDATES);
    pick(&all)
}

fn digit_suffix(index: usize, ctx: &Context) -> String {
    let p = ctx.page_size.max(1);
    let labels: Vec<String> = if ctx.labels.len() == p {
        ctx.labels.clone()
    } else {
        (0..p).map(|i| ((i + 1) % 10).to_string()).collect()
    };
    crate::combo_suffix(index, p, ctx.page_no, &labels)
}

fn nav_suffix(index: usize, ctx: &Context) -> String {
    let p = ctx.page_size.max(1);
    let page = index / p;
    let idx = index % p;
    let mut s = String::new();
    if page >= ctx.page_no {
        s.push_str(&"{Page_Down}".repeat(page - ctx.page_no));
    } else {
        s.push_str(&"{Page_Up}".repeat(ctx.page_no - page));
    }
    if idx == 0 {
        s.push_str("{space}");
    } else {
        s.push_str(&"{Tab}".repeat(idx));
        s.push(' ');
    }
    s
}

/// DFS segmentation preferring the longest dictionary entry at each position.
fn segment(span: &[String], rime: &Rime, resolver: Option<&Resolver>) -> Vec<(usize, String)> {
    let mut memo: HashMap<usize, Option<Vec<(usize, String)>>> = HashMap::new();
    fn solve(
        i: usize,
        span: &[String],
        rime: &Rime,
        resolver: Option<&Resolver>,
        memo: &mut HashMap<usize, Option<Vec<(usize, String)>>>,
    ) -> Option<Vec<(usize, String)>> {
        if i == span.len() {
            return Some(vec![]);
        }
        if let Some(hit) = memo.get(&i) {
            return hit.clone();
        }
        let n = span.len();
        let result = (1..=MAX_TOKEN_GRAPHEMES.min(n - i))
            .rev()
            .find_map(|len| {
                let tok = span[i..i + len].concat();
                if len > 1 {
                    let r = resolver?;
                    if !r.map.contains_key(&tok) || !r.can_resolve(rime, &tok) {
                        return None;
                    }
                }
                let rest = solve(i + len, span, rime, resolver, memo)?;
                let mut v = vec![(i, tok)];
                v.extend(rest);
                Some(v)
            });
        memo.insert(i, result.clone());
        result
    }
    solve(0, span, rime, resolver, &mut memo).unwrap_or_else(|| {
        (0..span.len()).map(|i| (i, span[i].clone())).collect()
    })
}

#[derive(Clone)]
struct Variant {
    seq: String,
    dictionary: String,
    code: String,
    used_affix: bool,
}

fn code_variants(
    entries: &[CodeEntry],
    prefixes: &HashMap<String, Vec<String>>,
    suffixes: &HashMap<String, Vec<String>>,
) -> Vec<Variant> {
    let mut out: Vec<Variant> = vec![];
    let mut seen: HashSet<String> = HashSet::new();
    for e in entries {
        if e.code.is_empty() || !e.code.is_ascii() {
            continue;
        }
        let mut bases: Vec<String> = vec![];
        if e.code.chars().any(|c| c.is_whitespace()) {
            let stripped: String = e.code.chars().filter(|c| !c.is_whitespace()).collect();
            if !stripped.is_empty() {
                bases.push(stripped);
            }
            let apostrophe = e.code.split_whitespace().collect::<Vec<_>>().join("'");
            if !apostrophe.is_empty() && !bases.contains(&apostrophe) {
                bases.push(apostrophe);
            }
        } else {
            bases.push(e.code.clone());
        }
        let mut pref_start = vec![String::new()];
        if let Some(ps) = prefixes.get(&e.dictionary) {
            pref_start.extend(ps.iter().filter(|p| !p.is_empty()).cloned());
        }
        let mut suffs = vec![String::new()];
        if let Some(ss) = suffixes.get(&e.dictionary) {
            suffs.extend(ss.iter().filter(|s| !s.is_empty()).cloned());
        }
        for base in bases {
            for p in &pref_start {
                for s in &suffs {
                    let raw = format!("{p}{base}{s}");
                    let used_affix = !p.is_empty() || !s.is_empty();
                    let seq = encode_plain(&raw);
                    if keys::parse(&seq).is_err() {
                        continue;
                    }
                    if seen.insert(seq.clone()) {
                        out.push(Variant {
                            seq,
                            dictionary: e.dictionary.clone(),
                            code: raw,
                            used_affix,
                        });
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| {
        a.used_affix
            .cmp(&b.used_affix)
            .then_with(|| a.seq.chars().count().cmp(&b.seq.chars().count()))
            .then_with(|| a.seq.cmp(&b.seq))
            .then_with(|| a.dictionary.cmp(&b.dictionary))
    });
    out
}

#[derive(Default)]
struct SchemaInfo {
    dictionaries: Vec<String>,
    deps: Vec<String>,
    prefixes: HashMap<String, Vec<String>>,
    suffixes: HashMap<String, Vec<String>>,
}

struct SchemaSec {
    dictionary: Option<String>,
    prefix: Option<String>,
    suffix: Option<String>,
}

fn parse_schema_yaml(text: &str) -> SchemaInfo {
    let mut info = SchemaInfo::default();
    let mut current: Option<String> = None;
    let mut in_deps = false;
    let mut secs: HashMap<String, SchemaSec> = HashMap::new();
    let mut order: Vec<(String, String)> = vec![];
    for raw in text.lines() {
        let line = strip_comment(raw);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if indent == 0 {
            in_deps = trimmed.starts_with("dependencies:");
            if in_deps {
                if let Some((_, rest)) = trimmed.split_once(':') {
                    let r = rest.trim();
                    if r.starts_with('[') && r.ends_with(']') {
                        for item in r[1..r.len() - 1].split(',') {
                            let dep = unquote(item.trim());
                            if !dep.is_empty() {
                                info.deps.push(dep);
                            }
                        }
                    }
                }
            }
            if trimmed.ends_with(':') && !trimmed.starts_with('-') {
                current = Some(trimmed.trim_end_matches(':').trim().to_string());
            } else {
                current = None;
            }
            continue;
        }
        if in_deps {
            if let Some(item) = trimmed.strip_prefix('-') {
                let dep = unquote(item.trim());
                if !dep.is_empty() {
                    info.deps.push(dep);
                }
                continue;
            }
        }
        let Some(sec_name) = current.clone() else { continue };
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim();
            let val = unquote(v.trim());
            let sec = secs.entry(sec_name.clone()).or_insert_with(|| SchemaSec {
                dictionary: None,
                prefix: None,
                suffix: None,
            });
            match key {
                "dictionary" if !val.is_empty() => {
                    sec.dictionary = Some(val.clone());
                    order.push((sec_name, val));
                }
                "prefix" if !val.is_empty() => sec.prefix = Some(val),
                "suffix" if !val.is_empty() => sec.suffix = Some(val),
                _ => {}
            }
        }
    }
    let mut seen_dict = HashSet::new();
    for (sec_name, dict) in order {
        if seen_dict.insert(dict.clone()) {
            info.dictionaries.push(dict.clone());
        }
        if let Some(sec) = secs.get(&sec_name) {
            if let Some(p) = &sec.prefix {
                let v = info.prefixes.entry(dict.clone()).or_default();
                if !v.contains(p) {
                    v.push(p.clone());
                }
            }
            if let Some(s) = &sec.suffix {
                let v = info.suffixes.entry(dict).or_default();
                if !v.contains(s) {
                    v.push(s.clone());
                }
            }
        }
    }
    info
}

fn strip_comment(line: &str) -> String {
    let mut quote: Option<char> = None;
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (None, '\'' | '"') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '#') => return line[..i].to_string(),
            _ => {}
        }
    }
    line.to_string()
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 {
        let bytes = s.as_bytes();
        if (bytes[0] == b'"' && bytes[s.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[s.len() - 1] == b'\'')
        {
            return s[1..s.len() - 1].to_string();
        }
    }
    s.to_string()
}

fn find_schema_file(id: &str, source: &Path, shared: &Path) -> Option<PathBuf> {
    let name = format!("{id}.schema.yaml");
    for dir in [source, shared] {
        let p = dir.join(&name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn load_schema_info(schema_id: &str, source: &Path, shared: &Path) -> SchemaInfo {
    let mut info = SchemaInfo::default();
    let mut visited = HashSet::new();
    let mut queue = vec![schema_id.to_string()];
    while let Some(id) = queue.pop() {
        if !visited.insert(id.clone()) || visited.len() > 32 {
            continue;
        }
        let Some(path) = find_schema_file(&id, source, shared) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let parsed = parse_schema_yaml(&text);
        for dep in parsed.deps {
            if !visited.contains(&dep) {
                queue.push(dep);
            }
        }
        for (d, ps) in parsed.prefixes {
            let v = info.prefixes.entry(d).or_default();
            for p in ps {
                if !v.contains(&p) {
                    v.push(p);
                }
            }
        }
        for (d, ss) in parsed.suffixes {
            let v = info.suffixes.entry(d).or_default();
            for s in ss {
                if !v.contains(&s) {
                    v.push(s);
                }
            }
        }
        for d in parsed.dictionaries {
            if !info.dictionaries.contains(&d) {
                info.dictionaries.push(d);
            }
        }
    }
    if info.dictionaries.is_empty() {
        if let Ok(rd) = std::fs::read_dir(source) {
            let mut names: Vec<String> = rd
                .flatten()
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    n.strip_suffix(".dict.yaml").map(String::from)
                })
                .collect();
            names.sort();
            info.dictionaries = names;
        }
    }
    info
}

fn resolve_dict_path(name: &str, source: &Path, shared: &Path) -> Option<PathBuf> {
    let file = if name.ends_with(".dict.yaml") {
        name.to_string()
    } else {
        format!("{name}.dict.yaml")
    };
    for dir in [source, shared] {
        let p = dir.join(&file);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn collect_dict_files(names: &[String], source: &Path, shared: &Path) -> Vec<(String, PathBuf)> {
    let mut out = vec![];
    let mut seen = HashSet::new();
    let mut queue: Vec<String> = names.iter().rev().cloned().collect();
    while let Some(name) = queue.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(path) = resolve_dict_path(&name, source, shared) else { continue };
        let imports = read_import_tables(&path);
        out.push((name, path));
        for imp in imports.into_iter().rev() {
            if !seen.contains(&imp) {
                queue.push(imp);
            }
        }
    }
    out
}

fn header_sep(line: &str, doc_seps: &mut usize) -> Option<bool> {
    if line == "---" {
        *doc_seps += 1;
        return Some(*doc_seps >= 2);
    }
    if line == "..." {
        return Some(true);
    }
    None
}

fn read_import_tables(path: &Path) -> Vec<String> {
    let Ok(file) = File::open(path) else { return vec![] };
    let mut rdr = BufReader::new(file);
    let mut out = vec![];
    let mut buf = Vec::new();
    let mut doc_seps = 0usize;
    let mut in_imports = false;
    loop {
        buf.clear();
        let Ok(n) = rdr.read_until(b'\n', &mut buf) else { break };
        if n == 0 {
            break;
        }
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim_end_matches(|c| c == '\r' || c == '\n');
        if let Some(body) = header_sep(line, &mut doc_seps) {
            if body {
                break;
            }
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if indent == 0 {
            in_imports = trimmed.starts_with("import_tables:");
            if in_imports {
                if let Some((_, rest)) = trimmed.split_once(':') {
                    let r = rest.trim();
                    if r.starts_with('[') && r.ends_with(']') {
                        for it in r[1..r.len() - 1].split(',') {
                            let v = unquote(it.trim());
                            if !v.is_empty() {
                                out.push(v);
                            }
                        }
                        in_imports = false;
                    }
                }
            }
            continue;
        }
        if in_imports {
            if let Some(it) = trimmed.strip_prefix('-') {
                let v = unquote(it.trim());
                if !v.is_empty() {
                    out.push(v);
                }
            }
        }
    }
    out
}

/// Every substring (up to MAX_TOKEN_GRAPHEMES) with at least one non-ASCII
/// grapheme: the non-ASCII runs plus the mixed ones, e.g. kaomoji `(´・ω・`)`.
fn wanted_substrings(graphemes: &[String]) -> HashSet<String> {
    let mut wanted = HashSet::new();
    for i in 0..graphemes.len() {
        let mut s = String::new();
        let mut non_ascii = false;
        for g in graphemes.iter().skip(i).take(MAX_TOKEN_GRAPHEMES) {
            s.push_str(g);
            non_ascii |= !is_ascii_grapheme(g);
            if non_ascii {
                wanted.insert(s.clone());
            }
        }
    }
    wanted
}

/// Dictionary entries mixing ASCII and non-ASCII graphemes (kaomoji,
/// `Tシャツ`), leftmost-longest and only where they actually type. They are
/// typed as one token instead of being split at the ASCII boundary.
fn mixed_entries(graphemes: &[String], rime: &Rime, r: &Resolver) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut i = 0;
    while i < graphemes.len() {
        let n = MAX_TOKEN_GRAPHEMES.min(graphemes.len() - i);
        let hit = (2..=n).rev().find(|&len| {
            let span = &graphemes[i..i + len];
            let ascii = span.iter().filter(|g| is_ascii_grapheme(g)).count();
            if ascii == 0 || ascii == len {
                return false;
            }
            let tok = span.concat();
            r.map.contains_key(&tok) && r.can_resolve(rime, &tok)
        });
        match hit {
            Some(len) => {
                out.push((i, i + len));
                i += len;
            }
            None => i += 1,
        }
    }
    out
}

fn build_reverse_index(
    files: &[(String, PathBuf)],
    wanted: &HashSet<String>,
    cache_dir: &Path,
    schema: &str,
) -> Result<HashMap<String, Vec<CodeEntry>>, String> {
    let rows = dictindex::lookup(files, wanted, cache_dir, schema, scan_dict_rows)?;
    Ok(rows
        .into_iter()
        .map(|(text, rows)| {
            let entries = rows.into_iter().map(|r| CodeEntry { code: r.code, dictionary: r.dictionary }).collect();
            (text, entries)
        })
        .collect())
}

#[cfg(test)]
fn scan_dict_file(
    path: &Path,
    dict: &str,
    wanted: &HashSet<String>,
    map: &mut HashMap<String, Vec<CodeEntry>>,
) -> std::io::Result<()> {
    scan_dict_rows(path, &mut |text, code| {
        if wanted.contains(text) {
            map.entry(text.to_string()).or_default().push(CodeEntry {
                code: code.to_string(),
                dictionary: dict.to_string(),
            });
        }
    })
}

/// Call `row(text, code)` for every entry in a dictionary's body.
fn scan_dict_rows(path: &Path, row: &mut dyn FnMut(&str, &str)) -> std::io::Result<()> {
    let file = File::open(path)?;
    let mut rdr = BufReader::new(file);
    let mut buf = Vec::new();
    let mut doc_seps = 0usize;
    let mut in_body = false;
    loop {
        buf.clear();
        let n = rdr.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim_end_matches(|c| c == '\r' || c == '\n');
        if let Some(body) = header_sep(line, &mut doc_seps) {
            if body {
                in_body = true;
            }
            continue;
        }
        if !in_body || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(3, '\t');
        let Some(text) = parts.next() else { continue };
        let Some(code) = parts.next() else { continue };
        if text.is_empty() || code.is_empty() {
            continue;
        }
        row(text, code);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wanted_substrings_include_mixed_but_not_pure_ascii() {
        let g: Vec<String> = "a(ω)".graphemes(true).map(String::from).collect();
        let w = wanted_substrings(&g);
        for s in ["ω", "(ω", "ω)", "(ω)", "a(ω)"] {
            assert!(w.contains(s), "{s}");
        }
        assert!(!w.contains("a") && !w.contains("a(") && !w.contains(")"));
    }

    #[test]
    fn ascii_combo_round_trips_special_keys() {
        assert_eq!(
            ascii_combo("Hello, world!\n{a}\t"),
            "{ShiftTap}Hello, world!{Return}{braceleft}a{braceright}{Tab}{ShiftTap}"
        );
    }

    #[test]
    fn parses_schema_dictionaries_and_dependencies() {
        let yaml = r#"
schema:
  schema_id: demo
  name: Demo
dependencies:
  - japanese
  - "extra"
engine:
  translators:
    - table_translator@main_lookup
    - table_translator@emoji_lookup
main_lookup:
  dictionary: japanese
  prefix: ""
  suffix: "`"
emoji_lookup:
  tag: emoji_lookup
  prefix: "M"
  dictionary: sno_emoji
"#;
        let info = parse_schema_yaml(yaml);
        assert_eq!(info.dictionaries, vec!["japanese", "sno_emoji"]);
        assert_eq!(info.deps, vec!["japanese", "extra"]);
        assert_eq!(info.prefixes.get("sno_emoji").unwrap(), &vec!["M".to_string()]);
        assert_eq!(info.suffixes.get("japanese").unwrap(), &vec!["`".to_string()]);
    }

    #[test]
    fn parses_import_tables_inline_and_block() {
        let dir = std::env::temp_dir().join(format!("sime-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("demo.dict.yaml");
        std::fs::write(
            &p,
            "---\nname: demo\nimport_tables:\n  - \"a\"\n  - 'b'\n...\n",
        )
        .unwrap();
        assert_eq!(read_import_tables(&p), vec!["a", "b"]);
        std::fs::write(
            &p,
            "---\nname: demo\nimport_tables: [c, \"d\"]\n---\n",
        )
        .unwrap();
        assert_eq!(read_import_tables(&p), vec!["c", "d"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn scans_dict_body_with_both_separators() {
        let dir = std::env::temp_dir().join(format!("sime-test-dict-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("d.dict.yaml");
        std::fs::write(
            &p,
            "---\nname: d\n...\n你好\twqvb\t1\nお問い合わせ\totoiawase\n",
        )
        .unwrap();
        let wanted: HashSet<String> = ["你好".to_string(), "お問い合わせ".to_string()].into_iter().collect();
        let mut map = HashMap::new();
        scan_dict_file(&p, "d", &wanted, &mut map).unwrap();
        assert_eq!(map["你好"][0].code, "wqvb");
        assert_eq!(map["お問い合わせ"][0].code, "otoiawase");

        std::fs::write(&p, "---\nname: d\n---\n你好\twqvb\n").unwrap();
        let mut map2 = HashMap::new();
        scan_dict_file(&p, "d", &wanted, &mut map2).unwrap();
        assert_eq!(map2["你好"][0].code, "wqvb");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn dictionary_codes_prefer_shorter_and_handle_spaces() {
        let entries = vec![
            CodeEntry { code: "ni hao".into(), dictionary: "pinyin".into() },
            CodeEntry { code: "wqvb".into(), dictionary: "wubi".into() },
        ];
        let prefixes = HashMap::new();
        let suffixes = HashMap::new();
        let vs = code_variants(&entries, &prefixes, &suffixes);
        assert_eq!(vs[0].seq, "wqvb");
        assert!(vs.iter().any(|v| v.seq == "nihao"));
        assert!(vs.iter().any(|v| v.seq == "ni'hao"));
    }
}
