//! Full-screen IME session. Keys go to librime as X11 keysyms; whatever rime
//! commits (or doesn't handle) lands in a text buffer, printed to stdout on
//! exit so `x=$(sime tui)` works. UI is drawn on stderr.

use crate::pager::clip;
use crate::rime::Rime;
use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Attribute, Print, SetAttribute},
    terminal::{self, ClearType},
};
use std::io::{self, Write};
use std::process::ExitCode;
use unicode_width::UnicodeWidthChar;

const SHIFT: i32 = 1 << 0;
const CONTROL: i32 = 1 << 2;
const ALT: i32 = 1 << 3;

pub fn run(rime: &Rime) -> Result<ExitCode, String> {
    let mut err = io::stderr();
    terminal::enable_raw_mode().map_err(|e| format!("raw mode: {e} (is this a terminal?)"))?;
    execute!(err, terminal::EnterAlternateScreen, cursor::Hide).ok();
    let res = session(rime, &mut err);
    execute!(err, cursor::Show, terminal::LeaveAlternateScreen).ok();
    terminal::disable_raw_mode().ok();
    let buf = res.map_err(|e| e.to_string())?;
    if !buf.is_empty() {
        let mut out = io::stdout();
        let _ = out.write_all(buf.as_bytes());
        if !buf.ends_with('\n') {
            let _ = out.write_all(b"\n");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn session(rime: &Rime, err: &mut io::Stderr) -> io::Result<String> {
    let mut buf = String::new();
    let mut note = String::new();
    loop {
        draw(rime, err, &buf, &note)?;
        let ev = event::read()?;
        let k = match ev {
            Event::Key(k) if k.kind != KeyEventKind::Release => k,
            Event::Paste(s) => {
                buf.push_str(&s);
                continue;
            }
            _ => continue,
        };
        note.clear();
        let composing = rime.status().is_composing;
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Char('c') | KeyCode::Char('d') if ctrl => break,
            KeyCode::Esc if !composing => break,
            KeyCode::Char('t') if ctrl => {
                let v = !rime.get_option("ascii_mode");
                rime.set_option("ascii_mode", v);
                continue;
            }
            KeyCode::Char('u') if ctrl && !composing => {
                buf.clear();
                continue;
            }
            KeyCode::Char('w') if ctrl && !composing => {
                let t = buf.trim_end().len();
                let cut = buf[..t].rfind(char::is_whitespace).map(|i| i + 1).unwrap_or(0);
                buf.truncate(cut);
                continue;
            }
            _ => {}
        }
        let handled = match keysym(&k) {
            Some((sym, mask)) => rime.process_key(sym, mask),
            None => false,
        };
        if let Some(c) = rime.take_commit() {
            buf.push_str(&c);
        }
        if !handled && !composing && !ctrl {
            match k.code {
                KeyCode::Char(c) => buf.push(c),
                KeyCode::Enter => buf.push('\n'),
                KeyCode::Tab => buf.push('\t'),
                KeyCode::Backspace => {
                    buf.pop();
                }
                _ => {}
            }
        } else if !handled && composing && keysym(&k).is_none() {
            note = "(key not understood by rime)".into();
        }
    }
    Ok(buf)
}

/// crossterm key → (X11 keysym, rime modifier mask)
fn keysym(k: &KeyEvent) -> Option<(i32, i32)> {
    let mut mask = 0;
    if k.modifiers.contains(KeyModifiers::CONTROL) {
        mask |= CONTROL;
    }
    if k.modifiers.contains(KeyModifiers::ALT) {
        mask |= ALT;
    }
    let sym = match k.code {
        KeyCode::Char(c) if (' '..='~').contains(&c) => c as i32,
        KeyCode::Char(_) => return None,
        KeyCode::Backspace => 0xff08,
        KeyCode::Tab => 0xff09,
        KeyCode::BackTab => {
            mask |= SHIFT;
            0xff09
        }
        KeyCode::Enter => 0xff0d,
        KeyCode::Esc => 0xff1b,
        KeyCode::Home => 0xff50,
        KeyCode::Left => 0xff51,
        KeyCode::Up => 0xff52,
        KeyCode::Right => 0xff53,
        KeyCode::Down => 0xff54,
        KeyCode::PageUp => 0xff55,
        KeyCode::PageDown => 0xff56,
        KeyCode::End => 0xff57,
        KeyCode::Delete => 0xffff,
        KeyCode::F(n) if (1..=12).contains(&n) => 0xffbe + n as i32 - 1,
        _ => return None,
    };
    if k.modifiers.contains(KeyModifiers::SHIFT) && !matches!(k.code, KeyCode::Char(_)) {
        mask |= SHIFT;
    }
    Some((sym, mask))
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut col = 0;
    for c in text.chars() {
        if c == '\n' {
            lines.push(String::new());
            col = 0;
            continue;
        }
        let c = if c == '\t' { ' ' } else { c };
        let w = c.width().unwrap_or(0);
        if col + w > width {
            lines.push(String::new());
            col = 0;
        }
        lines.last_mut().unwrap().push(c);
        col += w;
    }
    lines
}

fn draw(rime: &Rime, err: &mut io::Stderr, buf: &str, note: &str) -> io::Result<()> {
    let (w, h) = terminal::size()?;
    let (wu, hu) = (w as usize, h as usize);
    let st = rime.status();
    let ctx = rime.context();

    queue!(err, cursor::MoveTo(0, 0), terminal::Clear(ClearType::All))?;
    let mode = if st.is_ascii_mode { "A" } else { "中" };
    let title = format!(
        " sime · {} [{}] · {mode} · ^T 中/A · F4 schema · ^U clear · Esc/^D done ",
        st.schema_name, st.schema_id
    );
    queue!(err, SetAttribute(Attribute::Reverse), Print(clip(&format!("{title:<wu$}"), w)), SetAttribute(Attribute::Reset))?;

    // composition panel at the bottom: preedit + one row per candidate
    let panel = if st.is_composing { 1 + ctx.candidates.len() + 1 } else { 1 };
    let text_rows = hu.saturating_sub(1 + panel).max(1);
    let mut lines = wrap(buf, wu.saturating_sub(1).max(1));
    lines.last_mut().unwrap().push('▏');
    let start = lines.len().saturating_sub(text_rows);
    for (i, l) in lines[start..].iter().enumerate() {
        queue!(err, cursor::MoveTo(0, 1 + i as u16), Print(l))?;
    }

    let mut row = hu.saturating_sub(panel) as u16;
    if st.is_composing {
        queue!(
            err,
            cursor::MoveTo(0, row),
            SetAttribute(Attribute::Underlined),
            Print(clip(&format!("› {}", ctx.preedit), w)),
            SetAttribute(Attribute::Reset)
        )?;
        row += 1;
        for (i, c) in ctx.candidates.iter().enumerate() {
            let label = ctx.labels.get(i).cloned().unwrap_or_default();
            let line = if c.comment.is_empty() {
                format!(" {label}. {}", c.text)
            } else {
                format!(" {label}. {}  {}", c.text, c.comment)
            };
            queue!(err, cursor::MoveTo(0, row))?;
            if i == ctx.highlighted {
                queue!(err, SetAttribute(Attribute::Reverse), Print(clip(&line, w)), SetAttribute(Attribute::Reset))?;
            } else {
                queue!(err, Print(clip(&line, w)))?;
            }
            row += 1;
        }
        let pg = format!(
            " page {}{}  · PgUp/PgDn page · ↑↓ move · Enter raw · Esc cancel",
            ctx.page_no + 1,
            if ctx.is_last_page { " · last" } else { "" }
        );
        queue!(err, cursor::MoveTo(0, row), SetAttribute(Attribute::Dim), Print(clip(&pg, w)), SetAttribute(Attribute::Reset))?;
    } else {
        let hint = if note.is_empty() { " type to compose · Enter newline · Backspace delete" } else { note };
        queue!(err, cursor::MoveTo(0, row), SetAttribute(Attribute::Dim), Print(clip(hint, w)), SetAttribute(Attribute::Reset))?;
    }
    err.flush()
}
