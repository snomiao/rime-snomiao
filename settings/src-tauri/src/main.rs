#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const PATCH: &str = include_str!("../languages.patch.yaml");
const MODULE: &str = include_str!("../../../Rime/lua/sno_languages.lua");
const CUSTOM: &str = "sno_jpn_wubi86_eng.custom.yaml";
const TABLE: &str = "sno_languages.tsv";
const PREFIXES: [&str; 4] = ["F", "T", "V", "L"];

fn rime_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    use tauri::Manager;
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    let paths = if cfg!(target_os = "macos") {
        vec![home.join("Library/Rime")]
    } else if cfg!(windows) {
        vec![app
            .path()
            .config_dir()
            .map_err(|e| e.to_string())?
            .join("Rime")]
    } else {
        vec![
            home.join(".local/share/fcitx5/rime"),
            home.join(".config/ibus/rime"),
            home.join(".config/fcitx/rime"),
        ]
    };
    paths
        .into_iter()
        .find(|dir| dir.join("sno_jpn_wubi86_eng.schema.yaml").is_file())
        .ok_or_else(|| "Install the Rime Snomiao schema first. No settings were written.".into())
}

fn check_owned(file: &Path, matches: impl Fn(&str) -> bool) -> Result<(), String> {
    if file.is_symlink() {
        return Err(format!("Refusing to replace a link at {}", file.display()));
    }
    match fs::read_to_string(file) {
        Ok(text) if matches(&text) => Ok(()),
        Ok(_) => Err(format!(
            "Custom file found at {}. Move or merge it before applying.",
            file.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

fn check_patch(file: &Path) -> Result<(), String> {
    check_owned(file, |s| {
        PREFIXES.iter().any(|p| s == PATCH.replace("PREFIX", p))
    })
}

fn write_file(path: &Path, content: &str) -> std::io::Result<()> {
    let mut tmp = NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(content.as_bytes())?;
    tmp.persist(path)?;
    Ok(())
}

fn install(
    dir: &Path,
    mode: &str,
    prefix: &str,
    shortcut: &str,
    entries: &str,
) -> Result<(), String> {
    if !PREFIXES.contains(&prefix) || !matches!(mode, "learn" | "write" | "lookup")
        || !matches!(shortcut, "Control+Shift+l" | "Control+Shift+g" | "Control+Shift+u" | "off")
        || entries.is_empty() || entries.len() > 2_000_000 || !entries.lines().all(|line| {
            let mut row = line.split('\t');
            matches!(row.next(),Some(k) if !k.is_empty() && k.len() <= 64 && k.bytes().all(|b| b.is_ascii_lowercase() || b == b'?'))
                && matches!(row.next(),Some("0"|"1"))
                && matches!(row.next(),Some(s) if !s.is_empty() && !s.contains(char::is_control))
                && matches!(row.next(),Some(s) if !s.contains(char::is_control)) && row.next().is_none()
        })
    { return Err("Invalid language preferences or dictionary.".into()); }

    let custom = dir.join(CUSTOM);
    let lua = dir.join("lua");
    let module = lua.join("sno_languages.lua");
    let table = dir.join(TABLE);
    if lua.is_symlink() {
        return Err("The Rime Lua folder is a link.".into());
    }
    check_patch(&custom)?;
    check_owned(&module, |s| s == MODULE)?;
    check_owned(&table, |s| s.starts_with("sno1\t"))?;
    fs::create_dir_all(lua).map_err(|e| e.to_string())?;
    let data = format!("sno1\t{mode}\t{prefix}\t{shortcut}\n{entries}");
    write_file(&module, MODULE)
        .and_then(|_| write_file(&table, &data))
        .and_then(|_| write_file(&custom, &PATCH.replace("PREFIX", prefix)))
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn apply_languages(
    app: tauri::AppHandle,
    mode: String,
    prefix: String,
    shortcut: String,
    entries: String,
) -> Result<String, String> {
    let dir = rime_dir(&app)?;
    install(&dir, &mode, &prefix, &shortcut, &entries)?;
    Ok(dir.display().to_string())
}

#[tauri::command]
fn detach_languages(app: tauri::AppHandle) -> Result<(), String> {
    let file = rime_dir(&app)?.join(CUSTOM);
    check_patch(&file)?;
    if file.exists() {
        fs::remove_file(file).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![apply_languages, detach_languages])
        .run(tauri::generate_context!())
        .expect("failed to run settings panel");
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROW: &str = "francais\t0\tfrançais\t法语\n";
    #[test]
    fn replace_managed_profile() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        install(dir, "learn", "F", "off", ROW).unwrap();
        install(dir, "lookup", "V", "Control+Shift+u", ROW).unwrap();
        assert!(fs::read_to_string(dir.join(CUSTOM)).unwrap().contains("^V"));
        assert_eq!(
            fs::read_to_string(dir.join(TABLE)).unwrap(),
            format!("sno1\tlookup\tV\tControl+Shift+u\n{ROW}")
        );
        assert_eq!(
            fs::read_to_string(dir.join("lua/sno_languages.lua")).unwrap(),
            MODULE
        );
    }
    #[test]
    fn reject_conflicts_before_writes() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        assert!(install(dir, "learn", "J", "off", ROW).is_err());
        assert!(install(dir, "learn", "F", "off", "malformed").is_err());
        fs::write(dir.join(CUSTOM), "personal patch").unwrap();
        assert!(install(dir, "learn", "F", "off", ROW).is_err());
        assert!(!dir.join(TABLE).exists());
        assert_eq!(
            fs::read_to_string(dir.join(CUSTOM)).unwrap(),
            "personal patch"
        );
    }
}
