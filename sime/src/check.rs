//! `sime check`: accept text only if every character could have been typed
//! with this IME — i.e. it appears in one of the Rime dictionaries, or is
//! plain ASCII / common punctuation. Invisible and bidi-control characters
//! are always rejected. On success the NFC-normalised text goes to stdout,
//! so it works as a filter: `producer | sime check | consumer`.

use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

const CACHE_VERSION: &str = "sime-charset-v1";

pub struct Charset {
    /// single-codepoint graphemes
    chars: HashSet<char>,
    /// multi-codepoint graphemes (emoji ZWJ sequences, skin tones, VS16, combining marks …)
    clusters: HashSet<String>,
}

#[derive(Debug)]
pub struct Issue {
    pub line: usize,
    pub col: usize,
    pub grapheme: String,
    pub reason: &'static str,
}

fn codepoints(s: &str) -> String {
    s.chars().map(|c| format!("U+{:04X}", c as u32)).collect::<Vec<_>>().join(" ")
}

/// Never allowed, even if some dictionary happens to contain them.
fn forbidden(c: char) -> Option<&'static str> {
    match c {
        '\n' | '\t' => None,
        '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => {
            Some("bidi control")
        }
        '\u{200B}' | '\u{200C}' | '\u{2060}'..='\u{2064}' | '\u{FEFF}' | '\u{00AD}' | '\u{180E}' => {
            Some("invisible character")
        }
        '\u{2028}' | '\u{2029}' => Some("line/paragraph separator"),
        '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{10FFFF}' => Some("private-use character"),
        '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}' => Some("invisible tag/annotation character"),
        c if c.is_control() => Some("control character"),
        _ => None,
    }
}

/// Characters you can always type regardless of dictionaries: ASCII mode and
/// the punctuation rime's punctuator emits.
fn always_typable(c: char) -> bool {
    matches!(c,
        ' '..='~' | '\n' | '\t'
        | '\u{00A0}'..='\u{00FF}'   // Latin-1 (accents, « », ·, ×, ÷)
        | '\u{2010}'..='\u{2027}'   // dashes, quotes, …, •
        | '\u{2030}'..='\u{205E}'   // ‰ ′ ″ ※ ‼ …
        | '\u{3000}'..='\u{303F}'   // CJK punctuation 、。「」『』【】〜
        | '\u{30FB}' | '\u{30FC}'   // ・ ー
        | '\u{FF01}'..='\u{FF5E}'   // full-width ASCII
        | '\u{FF5F}'..='\u{FF65}'
        | '\u{FFE0}'..='\u{FFEE}')
}

impl Charset {
    pub fn allows(&self, g: &str) -> bool {
        let mut it = g.chars();
        match (it.next(), it.next()) {
            (Some(c), None) => always_typable(c) || self.chars.contains(&c),
            // "\r\n" is one grapheme
            _ if g == "\r\n" => false,
            _ => self.clusters.contains(g),
        }
    }

    /// Build from every `*.dict.yaml` in `rime_dir`, cached under `cache_dir`.
    pub fn load(rime_dir: &Path, cache_dir: &Path) -> Result<Charset, String> {
        let dicts = dict_files(rime_dir)?;
        if dicts.is_empty() {
            return Err(format!("no *.dict.yaml in {}", rime_dir.display()));
        }
        let sig = signature(&dicts);
        let cache = cache_dir.join("charset.cache");
        if let Some(cs) = read_cache(&cache, &sig) {
            return Ok(cs);
        }
        let mut cs = Charset { chars: HashSet::new(), clusters: HashSet::new() };
        for d in &dicts {
            scan_dict(d, &mut cs).map_err(|e| format!("read {}: {e}", d.display()))?;
        }
        write_cache(&cache, &sig, &cs).ok();
        Ok(cs)
    }
}

fn dict_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".dict.yaml")))
        .collect();
    v.sort();
    Ok(v)
}

fn signature(files: &[PathBuf]) -> String {
    let mut s = String::from(CACHE_VERSION);
    for f in files {
        let m = fs::metadata(f).ok();
        let len = m.as_ref().map(|m| m.len()).unwrap_or(0);
        let mtime = m
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        s.push_str(&format!("|{}:{len}:{mtime}", f.file_name().unwrap().to_string_lossy()));
    }
    s
}

fn scan_dict(path: &Path, cs: &mut Charset) -> std::io::Result<()> {
    let r = BufReader::new(fs::File::open(path)?);
    let mut in_body = false;
    for line in r.lines() {
        let line = line?;
        if !in_body {
            in_body = line.trim_end() == "...";
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let text = line.split('\t').next().unwrap_or("");
        for g in text.nfc().collect::<String>().graphemes(true) {
            let mut it = g.chars();
            match (it.next(), it.next()) {
                (Some(c), None) => {
                    cs.chars.insert(c);
                }
                (Some(_), Some(_)) => {
                    cs.clusters.insert(g.to_string());
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn read_cache(path: &Path, sig: &str) -> Option<Charset> {
    let data = fs::read_to_string(path).ok()?;
    let mut lines = data.split('\n');
    if lines.next()? != sig {
        return None;
    }
    let chars = lines.next()?.chars().collect();
    let clusters = lines.filter(|l| !l.is_empty()).map(String::from).collect();
    Some(Charset { chars, clusters })
}

fn write_cache(path: &Path, sig: &str, cs: &Charset) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    let mut f = fs::File::create(&tmp)?;
    writeln!(f, "{sig}")?;
    // '\n' is always typable, so it never needs to be stored in the char line
    let line: String = cs.chars.iter().filter(|c| **c != '\n').collect();
    writeln!(f, "{line}")?;
    for c in &cs.clusters {
        if !c.contains('\n') {
            writeln!(f, "{c}")?;
        }
    }
    drop(f);
    fs::rename(tmp, path)
}

/// Returns the NFC text and every offending grapheme.
pub fn check(text: &str, cs: &Charset) -> (String, Vec<Issue>) {
    let nfc: String = text.nfc().collect();
    let mut issues = vec![];
    for (ln, line) in nfc.split('\n').enumerate() {
        let mut col = 1;
        for g in line.graphemes(true) {
            let reason = g.chars().find_map(forbidden).or(if cs.allows(g) { None } else { Some("not typable with this IME") });
            if let Some(reason) = reason {
                issues.push(Issue { line: ln + 1, col, grapheme: g.to_string(), reason });
            }
            col += 1;
        }
    }
    (nfc, issues)
}

pub fn report(issues: &[Issue]) -> String {
    let mut s = String::new();
    for i in issues.iter().take(50) {
        let shown: String = i.grapheme.chars().map(|c| if forbidden(c).is_some() { '�' } else { c }).collect();
        s.push_str(&format!("✗ {}:{}  '{}' ({})  {}\n", i.line, i.col, shown, codepoints(&i.grapheme), i.reason));
    }
    if issues.len() > 50 {
        s.push_str(&format!("… and {} more\n", issues.len() - 50));
    }
    s
}

pub fn issues_json(issues: &[Issue]) -> serde_json::Value {
    serde_json::Value::Array(
        issues
            .iter()
            .map(|i| {
                serde_json::json!({
                    "line": i.line, "col": i.col, "text": i.grapheme,
                    "codepoints": codepoints(&i.grapheme), "reason": i.reason,
                })
            })
            .collect(),
    )
}
