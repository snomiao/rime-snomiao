//! On-disk reverse index for `sime keys`: every `text → code` row of a
//! schema's dictionaries, sorted by text so a lookup is a binary search over
//! the file instead of a scan of every dictionary.
//!
//!   <data>/keys-index/<schema>.idx
//!     line 1  signature (format version + each dict's name, size, mtime)
//!     line 2  dictionary names, tab-separated
//!     rest    `text \t code \t dict-number`, sorted by text bytes, rows with
//!             the same text kept in dictionary order
//!
//! The index is rebuilt whenever the signature changes, i.e. when a
//! dictionary is edited, redeployed, added or removed.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const VERSION: &str = "sime-keys-index-1";

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub code: String,
    pub dictionary: String,
}

pub type ScanFn = fn(&Path, &mut dyn FnMut(&str, &str)) -> std::io::Result<()>;

fn signature(files: &[(String, PathBuf)]) -> String {
    let mut s = String::from(VERSION);
    for (name, path) in files {
        let m = fs::metadata(path).ok();
        let len = m.as_ref().map(|m| m.len()).unwrap_or(0);
        let mtime = m
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        s.push_str(&format!("|{name}:{len}:{mtime}"));
    }
    s
}

fn index_path(cache_dir: &Path, schema: &str) -> PathBuf {
    let safe: String = schema
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.' { c } else { '_' })
        .collect();
    cache_dir.join("keys-index").join(format!("{safe}.idx"))
}

/// Codes for every `wanted` text, from the cached index (built first if it is
/// missing or stale). If the cache can't be written the answer still comes
/// from the in-memory build.
pub fn lookup(
    files: &[(String, PathBuf)],
    wanted: &HashSet<String>,
    cache_dir: &Path,
    schema: &str,
    scan: ScanFn,
) -> Result<HashMap<String, Vec<Row>>, String> {
    let sig = signature(files);
    let path = index_path(cache_dir, schema);
    if let Some(mut idx) = Index::open(&path, &sig) {
        if let Ok(map) = idx.get_all(wanted) {
            return Ok(map);
        }
    }
    let built = Built::scan(files, scan)?;
    built.write(&path, &sig).ok();
    Ok(built.get_all(wanted))
}

/// Every row of every dictionary, held as ranges into one buffer.
struct Built {
    names: Vec<String>,
    buf: Vec<u8>,
    rows: Vec<(usize, usize, usize)>, // line start, text end, line end
}

impl Built {
    fn scan(files: &[(String, PathBuf)], scan: ScanFn) -> Result<Built, String> {
        let mut b = Built { names: vec![], buf: vec![], rows: vec![] };
        for (i, (name, path)) in files.iter().enumerate() {
            b.names.push(name.clone());
            let (buf, rows) = (&mut b.buf, &mut b.rows);
            scan(path, &mut |text, code| {
                let start = buf.len();
                buf.extend_from_slice(text.as_bytes());
                let text_end = buf.len();
                buf.push(b'\t');
                buf.extend_from_slice(code.as_bytes());
                buf.extend_from_slice(format!("\t{i}").as_bytes());
                rows.push((start, text_end, buf.len()));
            })
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        }
        let buf = &b.buf;
        b.rows.sort_by(|x, y| buf[x.0..x.1].cmp(&buf[y.0..y.1])); // stable
        Ok(b)
    }

    fn text(&self, r: &(usize, usize, usize)) -> &[u8] {
        &self.buf[r.0..r.1]
    }

    fn get_all(&self, wanted: &HashSet<String>) -> HashMap<String, Vec<Row>> {
        let mut map = HashMap::new();
        for w in wanted {
            let key = w.as_bytes();
            let first = self.rows.partition_point(|r| self.text(r) < key);
            let rows: Vec<Row> = self.rows[first..]
                .iter()
                .take_while(|r| self.text(r) == key)
                .filter_map(|r| parse_row(&self.buf[r.0..r.2], &self.names).map(|(_, row)| row))
                .collect();
            if !rows.is_empty() {
                map.insert(w.clone(), rows);
            }
        }
        map
    }

    fn write(&self, path: &Path, sig: &str) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        let res = (|| {
            let mut f = std::io::BufWriter::new(File::create(&tmp)?);
            writeln!(f, "{sig}")?;
            writeln!(f, "{}", self.names.join("\t"))?;
            for r in &self.rows {
                f.write_all(&self.buf[r.0..r.2])?;
                f.write_all(b"\n")?;
            }
            f.into_inner().map_err(|e| e.into_error())?.sync_all()
        })();
        match res {
            Ok(()) => fs::rename(&tmp, path),
            Err(e) => {
                fs::remove_file(&tmp).ok();
                Err(e)
            }
        }
    }
}

fn parse_row<'a>(line: &'a [u8], names: &[String]) -> Option<(&'a [u8], Row)> {
    let mut parts = line.splitn(3, |b| *b == b'\t');
    let text = parts.next()?;
    let code = std::str::from_utf8(parts.next()?).ok()?;
    let dict: usize = std::str::from_utf8(parts.next()?).ok()?.parse().ok()?;
    Some((text, Row { code: code.to_string(), dictionary: names.get(dict)?.clone() }))
}

/// The cached file, searched in place.
struct Index {
    rdr: BufReader<File>,
    names: Vec<String>,
    body: u64,
    len: u64,
}

impl Index {
    fn open(path: &Path, sig: &str) -> Option<Index> {
        let f = File::open(path).ok()?;
        let len = f.metadata().ok()?.len();
        let mut rdr = BufReader::with_capacity(4096, f);
        let mut line = String::new();
        rdr.read_line(&mut line).ok()?;
        if line.trim_end_matches('\n') != sig {
            return None;
        }
        let mut names = String::new();
        rdr.read_line(&mut names).ok()?;
        let body = (line.len() + names.len()) as u64;
        let names = names.trim_end_matches('\n').split('\t').map(String::from).collect();
        Some(Index { rdr, names, body, len })
    }

    /// The first line starting at or after `pos`: (start, line without '\n').
    fn line_from(&mut self, pos: u64) -> std::io::Result<Option<(u64, Vec<u8>)>> {
        let mut start = pos;
        let mut line = vec![];
        if pos > self.body {
            self.rdr.seek(SeekFrom::Start(pos - 1))?;
            let skipped = self.rdr.read_until(b'\n', &mut line)?;
            start = pos - 1 + skipped as u64;
            line.clear();
        } else {
            self.rdr.seek(SeekFrom::Start(pos))?;
        }
        if start >= self.len {
            return Ok(None);
        }
        let n = self.rdr.read_until(b'\n', &mut line)?;
        if n == 0 {
            return Ok(None);
        }
        if line.last() == Some(&b'\n') {
            line.pop();
        } else {
            // a truncated last line means a damaged file: rebuild
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "truncated index"));
        }
        Ok(Some((start, line)))
    }

    fn get(&mut self, key: &[u8]) -> std::io::Result<Vec<Row>> {
        // invariant: lines starting before `lo` sort below `key`; the first
        // line starting at or after `hi` doesn't.
        let (mut lo, mut hi) = (self.body, self.len);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.line_from(mid)? {
                Some((start, line)) if text_of(&line).cmp(key) == Ordering::Less => {
                    lo = start + line.len() as u64 + 1;
                }
                _ => hi = mid,
            }
        }
        let mut rows = vec![];
        let mut pos = lo;
        while let Some((start, line)) = self.line_from(pos)? {
            if text_of(&line) != key {
                break;
            }
            let (_, row) = parse_row(&line, &self.names)
                .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad index row"))?;
            rows.push(row);
            pos = start + line.len() as u64 + 1;
        }
        Ok(rows)
    }

    fn get_all(&mut self, wanted: &HashSet<String>) -> std::io::Result<HashMap<String, Vec<Row>>> {
        let mut map = HashMap::new();
        for w in wanted {
            let rows = self.get(w.as_bytes())?;
            if !rows.is_empty() {
                map.insert(w.clone(), rows);
            }
        }
        Ok(map)
    }
}

fn text_of(line: &[u8]) -> &[u8] {
    line.split(|b| *b == b'\t').next().unwrap_or(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan_test(path: &Path, f: &mut dyn FnMut(&str, &str)) -> std::io::Result<()> {
        for l in fs::read_to_string(path)?.lines() {
            if let Some((t, c)) = l.split_once('\t') {
                f(t, c);
            }
        }
        Ok(())
    }

    #[test]
    fn cached_lookup_matches_fresh_build() {
        let dir = std::env::temp_dir().join(format!("sime-test-index-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.dict.yaml");
        let b = dir.join("b.dict.yaml");
        let mut rows = String::new();
        for i in 0..500 {
            rows.push_str(&format!("w{i:03}\tc{i}\n"));
        }
        rows.push_str("你好\twqvb\n你\twq\n你好\tnihao\n");
        fs::write(&a, rows).unwrap();
        fs::write(&b, "你好\tnh\n🙂\tsmiling\n").unwrap();
        let files = vec![("a".to_string(), a.clone()), ("b".to_string(), b)];
        let wanted: HashSet<String> =
            ["你好", "你", "🙂", "w000", "w250", "w499", "nope", "w"].iter().map(|s| s.to_string()).collect();

        let fresh = lookup(&files, &wanted, &dir, "s", scan_test).unwrap(); // builds + writes
        assert!(index_path(&dir, "s").is_file());
        let cached = lookup(&files, &wanted, &dir, "s", scan_test).unwrap(); // reads the file
        assert_eq!(fresh, cached);
        let codes: Vec<(&str, &str)> =
            cached["你好"].iter().map(|r| (r.code.as_str(), r.dictionary.as_str())).collect();
        assert_eq!(codes, [("wqvb", "a"), ("nihao", "a"), ("nh", "b")]);
        assert_eq!(cached["w499"][0].code, "c499");
        assert!(!cached.contains_key("nope") && !cached.contains_key("w"));

        // editing a dictionary invalidates the cache
        std::thread::sleep(std::time::Duration::from_millis(10));
        fs::write(&a, "你好\tnew\n").unwrap();
        let after = lookup(&files, &wanted, &dir, "s", scan_test).unwrap();
        assert_eq!(after["你好"][0].code, "new");
        assert!(!after.contains_key("w000"));
        fs::remove_dir_all(&dir).ok();
    }
}
