//! `sime draft`: compose text step by step through the IME, with the state
//! kept in plain files so each call is a fresh, stateless process.
//!
//!   <drafts>/<name>/keys       one typed chunk per line (source of truth)
//!   <drafts>/<name>/schema     schema id the draft was started with
//!   <drafts>/<name>/view.json  what rime shows after replaying `keys`
//!   <drafts>/<name>/text       committed text so far
//!
//! Every call replays `keys` from scratch with learning off, so the same keys
//! always give the same text and editing the derived files changes nothing.

use crate::keys;
use crate::rime::Rime;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

pub struct Draft {
    pub name: String,
    pub dir: PathBuf,
}

pub struct View {
    pub text: String,
    pub preedit: String,
    pub composing: bool,
    pub page: usize,
    pub last_page: bool,
    pub candidates: Vec<(String, String, String)>, // label, text, comment
    pub combo: String,
}

fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.') && !n.starts_with('.')
}

impl Draft {
    pub fn at(root: &Path, name: &str) -> Result<Draft, String> {
        if !valid_name(name) {
            return Err(format!("bad draft name '{name}' (use letters, digits, - _ .)"));
        }
        Ok(Draft { name: name.to_string(), dir: root.join(name) })
    }

    pub fn exists(&self) -> bool {
        self.dir.join("keys").is_file()
    }

    pub fn open(root: &Path, name: &str) -> Result<Draft, String> {
        let d = Draft::at(root, name)?;
        if !d.exists() {
            return Err(format!("no draft '{name}' — start one with `sime draft new {name}`"));
        }
        Ok(d)
    }

    pub fn create(&self, schema: Option<&str>, force: bool) -> Result<(), String> {
        if self.exists() && !force {
            return Err(format!("draft '{}' exists (use --force to restart it)", self.name));
        }
        fs::create_dir_all(&self.dir).map_err(|e| format!("create {}: {e}", self.dir.display()))?;
        fs::write(self.dir.join("keys"), "").map_err(|e| e.to_string())?;
        match schema {
            Some(s) => fs::write(self.dir.join("schema"), s).map_err(|e| e.to_string())?,
            None => {
                fs::remove_file(self.dir.join("schema")).ok();
            }
        }
        fs::remove_file(self.dir.join("view.json")).ok();
        fs::write(self.dir.join("text"), "").ok();
        Ok(())
    }

    pub fn schema(&self) -> Option<String> {
        fs::read_to_string(self.dir.join("schema")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    pub fn chunks(&self) -> Vec<String> {
        fs::read_to_string(self.dir.join("keys"))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect()
    }

    fn save_chunks(&self, chunks: &[String]) -> Result<(), String> {
        let mut s = chunks.join("\n");
        if !s.is_empty() {
            s.push('\n');
        }
        let tmp = self.dir.join("keys.tmp");
        fs::write(&tmp, s).map_err(|e| e.to_string())?;
        fs::rename(tmp, self.dir.join("keys")).map_err(|e| e.to_string())
    }

    /// Append a chunk (validated first, so a typo never lands in the log).
    pub fn push(&self, chunk: &str) -> Result<(), String> {
        let chunk = chunk.replace('\n', "{Return}").replace('\t', "{Tab}");
        keys::parse(&chunk)?;
        let mut c = self.chunks();
        c.push(chunk);
        self.save_chunks(&c)
    }

    /// Replace all chunks (validated first, so a bad combo never lands in the log).
    pub fn set_chunks(&self, chunks: &[String]) -> Result<(), String> {
        let mut prepared = Vec::with_capacity(chunks.len());
        for (i, chunk) in chunks.iter().enumerate() {
            let c = chunk.replace('\n', "{Return}").replace('\t', "{Tab}");
            keys::parse(&c).map_err(|e| format!("chunk {}: {e}", i + 1))?;
            prepared.push(c);
        }
        self.save_chunks(&prepared)
    }

    pub fn undo(&self, n: usize) -> Result<usize, String> {
        let mut c = self.chunks();
        let k = n.min(c.len());
        c.truncate(c.len() - k);
        self.save_chunks(&c)?;
        Ok(k)
    }

    pub fn replay(&self, rime: &Rime) -> Result<View, String> {
        rime.clear();
        rime.take_commit();
        let chunks = self.chunks();
        let mut text = String::new();
        for (i, c) in chunks.iter().enumerate() {
            let k = keys::parse(c).map_err(|e| format!("keys line {}: {e}", i + 1))?;
            keys::type_keys(rime, &k, &mut text);
        }
        let st = rime.status();
        let ctx = rime.context();
        let candidates = ctx
            .candidates
            .iter()
            .enumerate()
            .map(|(i, c)| (ctx.labels.get(i).cloned().unwrap_or_default(), c.text.clone(), c.comment.clone()))
            .collect();
        let view = View {
            text,
            preedit: ctx.preedit.clone(),
            composing: st.is_composing,
            page: ctx.page_no + 1,
            last_page: ctx.is_last_page,
            candidates,
            combo: chunks.concat(),
        };
        fs::write(self.dir.join("text"), &view.text).ok();
        fs::write(self.dir.join("view.json"), self.json(&view).to_string() + "\n").ok();
        Ok(view)
    }

    pub fn json(&self, v: &View) -> Value {
        json!({
            "draft": self.name,
            "text": v.text,
            "composing": v.composing,
            "preedit": v.preedit,
            "page": v.page,
            "last_page": v.last_page,
            "candidates": v.candidates.iter().map(|(l, t, c)| json!({"label": l, "text": t, "comment": c})).collect::<Vec<_>>(),
            "combo": v.combo,
        })
    }
}

pub fn render(v: &View) -> String {
    let mut s = String::new();
    s.push_str(&format!("text:    {}\n", v.text.replace('\n', "⏎\n         ")));
    if v.composing {
        s.push_str(&format!("preedit: {}\n", v.preedit));
        for (l, t, c) in &v.candidates {
            if c.is_empty() {
                s.push_str(&format!("  {l} {t}\n"));
            } else {
                s.push_str(&format!("  {l} {t}  {c}\n"));
            }
        }
        let more = if v.last_page { "" } else { " · {Page_Down} for more" };
        let back = if v.page > 1 { " · {Page_Up} back" } else { "" };
        s.push_str(&format!("page {}{more}{back} · {{space}} takes 1st · {{Escape}} cancels\n", v.page));
    }
    s.push_str(&format!("combo:   {}\n", v.combo));
    s
}

pub fn list(root: &Path) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("keys").is_file())
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let text = fs::read_to_string(e.path().join("text")).unwrap_or_default();
            (name, text)
        })
        .collect();
    v.sort();
    v
}
