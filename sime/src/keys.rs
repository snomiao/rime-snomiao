//! Typing like a person at a text field: each key goes to rime first; what
//! rime commits lands in the text, and keys rime doesn't handle do what they
//! would do in an app (space inserts a space, BackSpace deletes, Return a
//! newline). Key syntax is rime's: plain ASCII characters plus `{Name}` /
//! `{Control+a}` for named keys.

use crate::rime::Rime;

const SHIFT: i32 = 1 << 0;
const CONTROL: i32 = 1 << 2;
const ALT: i32 = 1 << 3;
const SUPER: i32 = 1 << 26;
pub const RELEASE: i32 = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub sym: i32,
    pub mask: i32,
}

fn named(name: &str) -> Option<i32> {
    Some(match name {
        "space" => 0x20,
        "BackSpace" => 0xff08,
        "Tab" => 0xff09,
        "Return" | "Enter" => 0xff0d,
        "Escape" => 0xff1b,
        "Delete" => 0xffff,
        "Home" => 0xff50,
        "Left" => 0xff51,
        "Up" => 0xff52,
        "Right" => 0xff53,
        "Down" => 0xff54,
        "Page_Up" | "Prior" => 0xff55,
        "Page_Down" | "Next" => 0xff56,
        "End" => 0xff57,
        "Shift_L" => 0xffe1,
        "Shift_R" => 0xffe2,
        "Control_L" => 0xffe3,
        "Control_R" => 0xffe4,
        "braceleft" => '{' as i32,
        "braceright" => '}' as i32,
        "grave" => '`' as i32,
        "minus" => '-' as i32,
        "equal" => '=' as i32,
        "comma" => ',' as i32,
        "period" => '.' as i32,
        "slash" => '/' as i32,
        "semicolon" => ';' as i32,
        "apostrophe" => '\'' as i32,
        "bracketleft" => '[' as i32,
        "bracketright" => ']' as i32,
        "backslash" => '\\' as i32,
        _ => {
            if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<i32>().ok()).filter(|n| (1..=12).contains(n)) {
                return Some(0xffbe + n - 1);
            }
            let mut it = name.chars();
            match (it.next(), it.next()) {
                (Some(c), None) if c.is_ascii_graphic() => c as i32,
                _ => return None,
            }
        }
    })
}

/// Parse rime key-sequence syntax. Only ASCII is accepted: everything else
/// has to come out of the IME.
pub fn parse(seq: &str) -> Result<Vec<Key>, String> {
    let mut keys = vec![];
    let mut chars = seq.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '{' => {
                let rest = &seq[i + 1..];
                let Some(end) = rest.find('}') else {
                    return Err(format!("unclosed '{{' at {i}; write {{braceleft}} for a literal brace"));
                };
                let body = &rest[..end];
                if body == "ShiftTap" {
                    keys.push(Key { sym: 0xffe1, mask: 0 });
                    keys.push(Key { sym: 0xffe1, mask: RELEASE });
                    for _ in 0..=end {
                        chars.next();
                    }
                    continue;
                }
                let mut mask = 0;
                let mut parts: Vec<&str> = body.split('+').collect();
                let name = parts.pop().unwrap_or("");
                for m in parts {
                    mask |= match m {
                        "Shift" => SHIFT,
                        "Control" => CONTROL,
                        "Alt" => ALT,
                        "Super" => SUPER,
                        _ => return Err(format!("unknown modifier '{m}' in {{{body}}}")),
                    };
                }
                let sym = named(name).ok_or_else(|| format!("unknown key {{{body}}}"))?;
                keys.push(Key { sym, mask });
                for _ in 0..=end {
                    chars.next();
                }
            }
            '\n' => keys.push(Key { sym: 0xff0d, mask: 0 }),
            '\t' => keys.push(Key { sym: 0xff09, mask: 0 }),
            c if (' '..='~').contains(&c) => keys.push(Key { sym: c as i32, mask: 0 }),
            c => {
                return Err(format!(
                    "'{c}' (U+{:04X}) can't be typed directly — type its code and pick it from the candidates",
                    c as u32
                ))
            }
        }
    }
    Ok(keys)
}

/// Send keys to rime, applying commits and unhandled keys to `text`.
pub fn type_keys(rime: &Rime, keys: &[Key], text: &mut String) {
    // through the daemon: the same loop runs there, in one round trip
    #[cfg(unix)]
    if rime.is_remote() {
        let ks: Vec<(i32, i32)> = keys.iter().map(|k| (k.sym, k.mask)).collect();
        if let Some(t) = rime.remote_type(&ks, text) {
            *text = t;
        }
        return;
    }
    for k in keys {
        let composing = rime.status().is_composing;
        let handled = rime.process_key(k.sym, k.mask);
        if let Some(c) = rime.take_commit() {
            text.push_str(&c);
        }
        if handled || composing || k.mask & (CONTROL | ALT | SUPER) != 0 {
            continue;
        }
        match k.sym {
            0x20..=0x7e => text.push(char::from_u32(k.sym as u32).unwrap()),
            0xff0d => text.push('\n'),
            0xff09 => text.push('\t'),
            0xff08 => {
                text.pop();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_and_named_keys() {
        let k = parse("ab{space}{Control+a}{Page_Down}3").unwrap();
        assert_eq!(k.len(), 6);
        assert_eq!(k[2], Key { sym: 0x20, mask: 0 });
        assert_eq!(k[3], Key { sym: 'a' as i32, mask: CONTROL });
        assert_eq!(k[4].sym, 0xff56);
    }

    #[test]
    fn shift_tap_is_press_and_release() {
        let k = parse("{ShiftTap}a").unwrap();
        assert_eq!(k.len(), 3);
        assert_eq!(k[0], Key { sym: 0xffe1, mask: 0 });
        assert_eq!(k[1], Key { sym: 0xffe1, mask: RELEASE });
        assert_eq!(k[2], Key { sym: 'a' as i32, mask: 0 });
    }

    #[test]
    fn rejects_direct_non_ascii() {
        assert!(parse("你好").unwrap_err().contains("can't be typed directly"));
        assert!(parse("{nope}").is_err());
        assert!(parse("a{b").is_err());
    }
}
