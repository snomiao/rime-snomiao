//! Tiny scrollable list: j/k ↑/↓ scroll, Space/PgDn and b/PgUp page,
//! g/G top/bottom, type a number + Enter to pick it, q/Esc to quit.

use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Attribute, Print, SetAttribute},
    terminal::{self, ClearType},
};
use std::io::{self, Write};

pub fn run(header: &str, lines: &[String]) -> io::Result<Option<usize>> {
    let mut out = io::stdout();
    terminal::enable_raw_mode()?;
    execute!(out, terminal::EnterAlternateScreen, cursor::Hide)?;
    let res = run_inner(&mut out, header, lines);
    execute!(out, cursor::Show, terminal::LeaveAlternateScreen)?;
    terminal::disable_raw_mode()?;
    res
}

fn run_inner(out: &mut io::Stdout, header: &str, lines: &[String]) -> io::Result<Option<usize>> {
    let mut top = 0usize;
    let mut num = String::new();
    loop {
        let (w, h) = terminal::size()?;
        let body = (h as usize).saturating_sub(2).max(1);
        let max_top = lines.len().saturating_sub(body);
        top = top.min(max_top);

        queue!(out, cursor::MoveTo(0, 0), terminal::Clear(ClearType::All))?;
        queue!(out, SetAttribute(Attribute::Bold), Print(clip(header, w)), SetAttribute(Attribute::Reset))?;
        for (row, l) in lines.iter().skip(top).take(body).enumerate() {
            queue!(out, cursor::MoveTo(0, row as u16 + 1), Print(clip(l, w)))?;
        }
        let end = (top + body).min(lines.len());
        let status = if num.is_empty() {
            format!("{}-{}/{}  j/k ↑↓ · space/b page · g/G · <n>⏎ pick · q quit", top + 1, end, lines.len())
        } else {
            format!("pick #{num}⏎")
        };
        queue!(
            out,
            cursor::MoveTo(0, h.saturating_sub(1)),
            SetAttribute(Attribute::Reverse),
            Print(clip(&status, w)),
            SetAttribute(Attribute::Reset)
        )?;
        out.flush()?;

        let Event::Key(k) = event::read()? else { continue };
        if k.kind != KeyEventKind::Press {
            continue;
        }
        match k.code {
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => return Ok(None),
            KeyCode::Char('q') | KeyCode::Esc => {
                if num.is_empty() {
                    return Ok(None);
                }
                num.clear();
            }
            KeyCode::Char(c) if c.is_ascii_digit() => num.push(c),
            KeyCode::Backspace => {
                num.pop();
            }
            KeyCode::Enter if !num.is_empty() => {
                if let Ok(n) = num.parse::<usize>() {
                    if (1..=lines.len()).contains(&n) {
                        return Ok(Some(n - 1));
                    }
                }
                num.clear();
            }
            KeyCode::Char('j') | KeyCode::Down | KeyCode::Enter => top = (top + 1).min(max_top),
            KeyCode::Char('k') | KeyCode::Up => top = top.saturating_sub(1),
            KeyCode::Char(' ') | KeyCode::Char('f') | KeyCode::PageDown => top = (top + body).min(max_top),
            KeyCode::Char('b') | KeyCode::PageUp => top = top.saturating_sub(body),
            KeyCode::Char('d') => top = (top + body / 2).min(max_top),
            KeyCode::Char('u') => top = top.saturating_sub(body / 2),
            KeyCode::Char('g') | KeyCode::Home => top = 0,
            KeyCode::Char('G') | KeyCode::End => top = max_top,
            _ => {}
        }
    }
}

/// Truncate to terminal width, counting CJK as 2 columns.
pub fn clip(s: &str, w: u16) -> String {
    use unicode_width::UnicodeWidthChar;
    let mut used = 0usize;
    let mut out = String::new();
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if used + cw > w as usize {
            break;
        }
        used += cw;
        out.push(c);
    }
    out
}
