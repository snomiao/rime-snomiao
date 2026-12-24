mod check;
#[cfg(unix)]
mod daemon;
mod dictindex;
mod draft;
mod keys;
mod keysgen;
mod pager;
mod rime;
mod tui;

use clap::{Parser, Subcommand};
use rime::{Candidate, Paths, Rime};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// sime — rime-snomiao in the terminal.
#[derive(Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    /// Schema id to use (default: first in schema_list, e.g. sno_jpn_wubi86_eng)
    #[arg(short, long, global = true, env = "SIME_SCHEMA")]
    schema: Option<String>,
    /// Rime config dir to mirror (default: your IME's user dir, e.g. ~/Library/Rime)
    #[arg(long, global = true, env = "SIME_RIME_DIR")]
    rime_dir: Option<PathBuf>,
    /// Path to librime (default: auto-detect Squirrel / system / Weasel)
    #[arg(long, global = true, env = "SIME_LIBRIME")]
    librime: Option<PathBuf>,
    /// Shared data dir (default: next to librime, or /usr/share/rime-data)
    #[arg(long, global = true, env = "SIME_SHARED_DIR")]
    shared_dir: Option<PathBuf>,
    /// Let librime log at INFO level (logs go to sime's data dir)
    #[arg(short, long, global = true)]
    verbose: bool,
    /// Where drafts live (default: <sime data dir>/drafts)
    #[arg(long, global = true, env = "SIME_DRAFTS")]
    drafts_dir: Option<PathBuf>,
    /// Let picks update rankings (default: off, so the same keys always give
    /// the same result; `tui` always learns)
    #[arg(long, global = true)]
    learn: bool,
    /// Don't use (or start) the background `sime daemon`
    #[arg(long, global = true, env = "SIME_NO_DAEMON")]
    no_daemon: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// [experimental] Interactive IME in the terminal; prints what you typed on exit
    Tui,
    /// List candidates for <input> (scrollable when stdout is a terminal)
    Hint {
        input: String,
        /// Max candidates
        #[arg(short = 'n', long, default_value_t = 256)]
        limit: usize,
        /// Print JSON instead of a numbered list
        #[arg(long)]
        json: bool,
        /// Never open the interactive pager
        #[arg(long)]
        no_pager: bool,
    },
    /// Commit candidate <n> (1-based, as numbered by `hint`) for <input>.
    /// Extra numbers keep picking from what's left of a partial selection.
    Pick {
        input: String,
        #[arg(required = true, num_args = 1..)]
        n: Vec<usize>,
    },
    /// Pass text through only if every character is typable with this IME
    /// (in its dictionaries, ASCII or punctuation; no invisible/bidi chars).
    /// Reads stdin when no TEXT is given. Exit 0 + NFC text on stdout, or exit 1
    /// + one line per offending character on stderr.
    Check {
        text: Vec<String>,
        /// Print a JSON verdict on stdout instead of the text
        #[arg(long)]
        json: bool,
    },
    /// Turn text back into deterministic Rime key combos (reads stdin when no
    /// TEXT is given); replays and verifies the combos before printing them
    Keys {
        text: Vec<String>,
        /// Print a JSON result instead of the key sequence
        #[arg(long)]
        json: bool,
        /// Also write the key chunks into this draft
        #[arg(long, value_name = "NAME")]
        draft: Option<String>,
        /// Restart the draft if it already exists (only with --draft)
        #[arg(long, requires = "draft")]
        force: bool,
    },
    /// Compose text step by step through the IME (state kept in files)
    #[command(subcommand)]
    Draft(DraftCmd),
    /// List available schemas
    Schemas,
    /// Show which librime / dirs sime uses, and (re)deploy if needed
    Doctor,
    /// The background engine that makes calls fast (started on demand,
    /// exits after SIME_DAEMON_IDLE seconds idle, default 300)
    #[command(subcommand)]
    Daemon(DaemonCmd),
}

#[derive(Subcommand)]
enum DaemonCmd {
    /// Is it running?
    Status,
    /// Stop it (the next call starts a fresh one)
    Stop,
    /// Run in the foreground (what on-demand start runs)
    #[command(hide = true)]
    Run,
}

#[derive(Subcommand)]
enum DraftCmd {
    /// Start a draft (prints its name); -s pins the schema for the draft
    New {
        name: Option<String>,
        /// Restart the draft if it already exists
        #[arg(long)]
        force: bool,
    },
    /// Type keys: letters/codes, digits to pick, {space} {BackSpace}
    /// {Page_Down} {Return} {Escape} …; then show what rime shows
    Type {
        name: String,
        keys: String,
        #[arg(long)]
        json: bool,
    },
    /// Show the current text, preedit and candidate page
    Show {
        name: String,
        #[arg(long)]
        json: bool,
    },
    /// Drop the last N typed chunks
    Undo {
        name: String,
        #[arg(default_value_t = 1)]
        n: usize,
        #[arg(long)]
        json: bool,
    },
    /// Print the committed text (for piping onwards)
    Text {
        name: String,
        /// Fail if something is still being composed
        #[arg(long)]
        strict: bool,
    },
    /// List drafts
    Ls,
    /// Delete a draft
    Rm { name: String },
}

fn main() -> ExitCode {
    rime::trace("main");
    // The schema's LLM filter spawns a shell per preedit and makes candidates
    // depend on a cache that changes over time; keep it off unless asked
    // (RIME_LLM_OFF=0). Set before any thread starts or librime loads.
    if std::env::var_os("RIME_LLM_OFF").is_none() {
        std::env::set_var("RIME_LLM_OFF", "1");
    }
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("sime: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode, String> {
    if let Cmd::Daemon(dc) = &cli.cmd {
        return run_daemon(&cli, dc);
    }
    if let Cmd::Check { text, json } = &cli.cmd {
        return run_check(&cli, text, *json);
    }
    if let Cmd::Keys { text, json, draft, force } = &cli.cmd {
        return run_keys(&cli, text, *json, draft.as_deref(), *force);
    }
    let drafts = cli.drafts_dir.clone().unwrap_or_else(|| data_dir().join("drafts"));
    let mut schema = cli.schema.clone();
    let mut draft_ref = None;
    if let Cmd::Draft(dc) = &cli.cmd {
        match dc {
            DraftCmd::Ls => {
                for (name, text) in draft::list(&drafts) {
                    println!("{name}\t{}", text.replace('\n', "⏎"));
                }
                return Ok(ExitCode::SUCCESS);
            }
            DraftCmd::Rm { name } => {
                let d = draft::Draft::open(&drafts, name)?;
                std::fs::remove_dir_all(&d.dir).map_err(|e| e.to_string())?;
                return Ok(ExitCode::SUCCESS);
            }
            DraftCmd::New { name, force } => {
                let name = name.clone().unwrap_or_else(|| {
                    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                    format!("d{t}")
                });
                let d = draft::Draft::at(&drafts, &name)?;
                d.create(cli.schema.as_deref(), *force)?;
                println!("{name}");
                return Ok(ExitCode::SUCCESS);
            }
            DraftCmd::Type { name, .. } | DraftCmd::Show { name, .. } | DraftCmd::Undo { name, .. } | DraftCmd::Text { name, .. } => {
                let d = draft::Draft::open(&drafts, name)?;
                if schema.is_none() {
                    schema = d.schema();
                }
                draft_ref = Some(d);
            }
        }
    }
    let paths = resolve_paths(&cli)?;
    let learn = cli.learn || matches!(cli.cmd, Cmd::Tui);
    let local = learn || matches!(cli.cmd, Cmd::Doctor);
    let rime = open_rime(&cli, &paths, local)?;
    if let Some(s) = &schema {
        if !rime.select_schema(s) {
            return Err(format!("unknown schema '{s}' (see `sime schemas`)"));
        }
    }
    match cli.cmd {
        Cmd::Tui => tui::run(&rime),
        Cmd::Hint { input, limit, json, no_pager } => hint(&rime, &input, limit, json, no_pager),
        Cmd::Pick { input, n } => pick(&rime, &input, &n),
        Cmd::Check { .. } => unreachable!(),
        Cmd::Draft(dc) => run_draft(&rime, draft_ref.expect("draft opened above"), dc),
        Cmd::Keys { .. } | Cmd::Daemon(_) => unreachable!(),
        Cmd::Schemas => {
            let cur = rime.status().schema_id;
            for (id, name) in rime.schemas() {
                println!("{} {id}\t{name}", if id == cur { "*" } else { " " });
            }
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Doctor => {
            let st = rime.status();
            println!("librime   {} ({})", rime.version, paths.lib.display());
            println!("shared    {}", paths.shared.display());
            println!("source    {}", paths.source.display());
            println!("user      {}", paths.user.display());
            println!("logs      {}", paths.log.display());
            println!("schema    {} ({})", st.schema_id, st.schema_name);
            #[cfg(unix)]
            match daemon::status(&paths) {
                Some(h) => println!("daemon    running (pid {}, exits after {}s idle)", h["pid"], h["idle_secs"]),
                None => println!("daemon    not running (starts on the next call)"),
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// Feed <input> as key presses so processors (incl. lua) see it like typing.
/// Returns the text typed so far: rime's commits plus keys rime passed on.
fn feed(rime: &Rime, input: &str) -> Result<String, String> {
    rime.clear();
    rime.take_commit();
    let k = keys::parse(input)?;
    let mut text = String::new();
    keys::type_keys(rime, &k, &mut text);
    Ok(text)
}

/// The keys that pick absolute candidate `i` (0-based) from the current
/// page: page moves, then the page's select label.
pub(crate) fn combo_suffix(i: usize, page_size: usize, cur_page: usize, labels: &[String]) -> String {
    let p = page_size.max(1);
    let (page, idx) = (i / p, i % p);
    let mut s = String::new();
    if page >= cur_page {
        s.push_str(&"{Page_Down}".repeat(page - cur_page));
    } else {
        s.push_str(&"{Page_Up}".repeat(cur_page - page));
    }
    let label = labels.get(idx).cloned().unwrap_or_else(|| ((idx + 1) % 10).to_string());
    s.push_str(&label);
    s
}

fn hint(rime: &Rime, input: &str, limit: usize, json: bool, no_pager: bool) -> Result<ExitCode, String> {
    let committed = feed(rime, input)?;
    let cands = rime.candidates(limit);
    let ctx = rime.context();
    let preedit = ctx.preedit.clone();
    // labels of a full page ("1234567890" unless the schema says otherwise)
    let labels: Vec<String> = if ctx.labels.len() == ctx.page_size {
        ctx.labels.clone()
    } else {
        (0..ctx.page_size.max(1)).map(|i| ((i + 1) % 10).to_string()).collect()
    };
    let combos: Vec<String> =
        (0..cands.len()).map(|i| format!("{input}{}", combo_suffix(i, ctx.page_size, ctx.page_no, &labels))).collect();
    if json {
        let arr: Vec<_> = cands
            .iter()
            .enumerate()
            .map(|(i, c)| serde_json::json!({"n": i + 1, "text": c.text, "comment": c.comment, "combo": combos[i]}))
            .collect();
        println!("{}", serde_json::json!({"input": input, "committed": committed, "preedit": preedit, "candidates": arr}));
        return Ok(ExitCode::SUCCESS);
    }
    if !committed.is_empty() {
        eprintln!("sime: committed while typing: '{committed}' — candidates below are for '{}'", rime.input());
    }
    if cands.is_empty() {
        eprintln!("sime: no candidates for '{input}'");
        return Ok(ExitCode::from(1));
    }
    let lines: Vec<String> = format_candidates(&cands, &combos);
    let tty = std::io::stdout().is_terminal();
    let rows = crossterm::terminal::size().map(|(_, h)| h as usize).unwrap_or(24);
    if tty && !no_pager && lines.len() + 1 > rows {
        let header = format!("{input} → {preedit}   ({} candidates, {})", cands.len(), rime.status().schema_id);
        if let Some(i) = pager::run(&header, &lines).map_err(|e| e.to_string())? {
            // number + Enter inside the pager: print that candidate like `pick`
            println!("{}", cands[i].text);
        }
    } else {
        let mut out = std::io::stdout().lock();
        for l in &lines {
            if writeln!(out, "{l}").is_err() {
                break; // e.g. piped into `head`
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn format_candidates(cands: &[Candidate], combos: &[String]) -> Vec<String> {
    use unicode_width::UnicodeWidthStr;
    let w = cands.len().to_string().len();
    let cells: Vec<String> = cands
        .iter()
        .map(|c| if c.comment.is_empty() { c.text.clone() } else { format!("{}  {}", c.text, c.comment) })
        .collect();
    // align the combo column, but don't let one long comment push it far right
    let col = cells.iter().map(|c| c.width()).filter(|&x| x <= 40).max().unwrap_or(0);
    cells
        .iter()
        .enumerate()
        .map(|(i, cell)| {
            let pad = col.saturating_sub(cell.width());
            format!("{:>w$}  {cell}{}  ⟨{}⟩", i + 1, " ".repeat(pad), combos[i])
        })
        .collect()
}

fn pick(rime: &Rime, input: &str, picks: &[usize]) -> Result<ExitCode, String> {
    let mut out = feed(rime, input)?;
    for &n in picks {
        if n == 0 {
            return Err("candidate numbers start at 1".into());
        }
        if !rime.status().is_composing {
            return Err(format!("nothing left to pick for #{n} (already committed: '{out}')"));
        }
        // make sure the list is long enough so we can give a useful error
        let avail = rime.candidates(n).len();
        if n > avail {
            return Err(format!("only {avail} candidate(s) for '{}'", rime.input()));
        }
        if !rime.select(n - 1) {
            return Err(format!("failed to select #{n}"));
        }
        if let Some(c) = rime.take_commit() {
            out.push_str(&c);
        }
    }
    let rest = rime.status().is_composing;
    if rest {
        // partial selection: show what's committed so far + what remains
        let ctx = rime.context();
        eprintln!("sime: remaining input '{}' (preedit '{}'); add another number to keep picking", rime.input(), ctx.preedit);
        out.push_str(&selected_prefix(&ctx.preedit));
    }
    println!("{out}");
    Ok(ExitCode::SUCCESS)
}

/// With a partial selection, rime's preedit is "<selected text><remaining code>".
/// Keep only the already-converted part (non-ASCII prefix).
fn selected_prefix(preedit: &str) -> String {
    preedit.chars().take_while(|c| !c.is_ascii()).collect()
}

// ─── path discovery ────────────────────────────────────────────────────────

fn home() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default()
}

fn first_existing(cands: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    cands.into_iter().find(|p| p.exists())
}

/// A session on the daemon when possible (fast), else on a local engine.
/// Learning, --verbose and doctor always run locally.
fn open_rime(cli: &Cli, paths: &Paths, local: bool) -> Result<Rime, String> {
    #[cfg(unix)]
    if !local && !cli.learn && !cli.verbose && !cli.no_daemon {
        if let Some(r) = daemon::connect(paths) {
            rime::trace("daemon session");
            return Ok(r);
        }
    }
    Rime::open(paths, cli.verbose, cli.learn || matches!(cli.cmd, Cmd::Tui))
}

#[cfg(unix)]
fn run_daemon(cli: &Cli, dc: &DaemonCmd) -> Result<ExitCode, String> {
    let paths = resolve_paths(cli)?;
    match dc {
        DaemonCmd::Run => daemon::run(&paths),
        DaemonCmd::Status => match daemon::status(&paths) {
            Some(h) => {
                let up = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0)
                    .saturating_sub(h["started"].as_u64().unwrap_or(0));
                println!(
                    "running  pid {}, up {up}s, exits after {}s idle\nsocket   {}",
                    h["pid"], h["idle_secs"], h["socket"].as_str().unwrap_or("")
                );
                Ok(ExitCode::SUCCESS)
            }
            None => {
                println!("not running (the next sime call starts it)");
                Ok(ExitCode::from(1))
            }
        },
        DaemonCmd::Stop => {
            println!("{}", if daemon::stop(&paths) { "stopped" } else { "not running" });
            Ok(ExitCode::SUCCESS)
        }
    }
}

#[cfg(not(unix))]
fn run_daemon(_cli: &Cli, _dc: &DaemonCmd) -> Result<ExitCode, String> {
    Err("sime daemon is unix-only for now".into())
}

fn resolve_paths(cli: &Cli) -> Result<Paths, String> {
    let h = home();
    let lib = match &cli.librime {
        Some(p) => p.clone(),
        None => find_librime(&h).ok_or("librime not found — install Squirrel/Weasel/librime or pass --librime")?,
    };
    let shared = match &cli.shared_dir {
        Some(p) => p.clone(),
        None => find_shared(&lib).ok_or("rime shared data dir not found — pass --shared-dir")?,
    };
    let source = source_dir(cli)?;
    let data = data_dir();
    Ok(Paths { lib, shared, source, user: data.join("rime"), log: data.join("log") })
}

fn source_dir(cli: &Cli) -> Result<PathBuf, String> {
    match &cli.rime_dir {
        Some(p) => Ok(p.clone()),
        None => find_source(&home()).ok_or_else(|| "no Rime user dir found — run `npx rime-snomiao` or pass --rime-dir".into()),
    }
}

fn data_dir() -> PathBuf {
    let h = home();
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| h.join("AppData/Local")).join("sime")
    } else {
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| h.join(".local/share")).join("sime")
    }
}

fn run_check(cli: &Cli, args: &[String], json: bool) -> Result<ExitCode, String> {
    use std::io::Read;
    let text = if args.is_empty() {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map_err(|e| format!("read stdin: {e}"))?;
        s
    } else {
        args.join(" ")
    };
    let cs = check::Charset::load(&source_dir(cli)?, &data_dir())?;
    let (nfc, issues) = check::check(&text, &cs);
    let ok = issues.is_empty();
    if json {
        println!("{}", serde_json::json!({"ok": ok, "text": nfc, "issues": check::issues_json(&issues)}));
    } else if ok {
        print!("{nfc}");
        let _ = std::io::stdout().flush();
    } else {
        eprint!("sime check: {} character(s) not typable with this IME\n{}", issues.len(), check::report(&issues));
    }
    Ok(if ok { ExitCode::SUCCESS } else { ExitCode::from(1) })
}

fn find_librime(h: &Path) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        let squirrel = "Input Methods/Squirrel.app/Contents/Frameworks/librime.1.dylib";
        first_existing([
            PathBuf::from("/Library").join(squirrel),
            h.join("Library").join(squirrel),
            "/opt/homebrew/lib/librime.1.dylib".into(),
            "/usr/local/lib/librime.1.dylib".into(),
        ])
    } else if cfg!(windows) {
        let mut v = vec![];
        for base in ["C:/Program Files/Rime", "C:/Program Files (x86)/Rime"] {
            if let Ok(rd) = std::fs::read_dir(base) {
                let mut dirs: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.join("rime.dll").exists()).collect();
                dirs.sort();
                v.extend(dirs.into_iter().rev().map(|d| d.join("rime.dll")));
            }
        }
        v.into_iter().next()
    } else {
        first_existing(
            ["/usr/lib", "/usr/local/lib", "/usr/lib64", "/usr/lib/x86_64-linux-gnu", "/usr/lib/aarch64-linux-gnu"]
                .iter()
                .map(|d| PathBuf::from(d).join("librime.so.1")),
        )
    }
}

fn find_shared(lib: &Path) -> Option<PathBuf> {
    let dir = lib.parent()?;
    first_existing([
        dir.join("../SharedSupport"), // Squirrel.app
        dir.join("data"),             // Weasel
        dir.join("../share/rime-data"),
        "/usr/share/rime-data".into(),
        "/usr/local/share/rime-data".into(),
        "/opt/homebrew/share/rime-data".into(),
    ])
    .map(|p| p.canonicalize().unwrap_or(p))
}

fn find_source(h: &Path) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        first_existing([h.join("Library/Rime")])
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Rime")).filter(|p| p.exists())
    } else {
        first_existing([
            h.join(".local/share/fcitx5/rime"),
            h.join(".config/ibus/rime"),
            h.join(".config/fcitx/rime"),
        ])
    }
}

/// `sime keys` exit codes: 0 ok · 1 untypable graphemes · 2 typable, but no
/// key sequence replayed to the text · 3 any other error (bad draft, schema…).
/// With --json every outcome is one JSON object on stdout.
fn run_keys(
    cli: &Cli,
    args: &[String],
    json: bool,
    draft_name: Option<&str>,
    force: bool,
) -> Result<ExitCode, String> {
    match run_keys_inner(cli, args, json, draft_name, force) {
        Ok(code) => Ok(code),
        Err((code, msg)) => {
            if json {
                let kind = if code == 2 { "unverified" } else { "error" };
                let mut v = keysgen::failure_json("", cli.schema.as_deref(), draft_name, &msg, &[]);
                v["kind"] = serde_json::json!(kind);
                println!("{v}");
            } else {
                eprintln!("sime keys: {msg}");
            }
            Ok(ExitCode::from(code))
        }
    }
}

fn run_keys_inner(
    cli: &Cli,
    args: &[String],
    json: bool,
    draft_name: Option<&str>,
    force: bool,
) -> Result<ExitCode, (u8, String)> {
    use std::io::Read;
    let e3 = |e: String| (3u8, e);
    let raw = if args.is_empty() {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map_err(|e| (3u8, format!("read stdin: {e}")))?;
        s
    } else {
        args.join(" ")
    };
    let drafts = cli.drafts_dir.clone().unwrap_or_else(|| data_dir().join("drafts"));
    if let Some(name) = draft_name {
        let d = draft::Draft::at(&drafts, name).map_err(e3)?;
        if d.exists() && !force {
            return Err((3, format!("draft '{}' exists (use --force to restart it)", name)));
        }
    }
    let paths = resolve_paths(cli).map_err(e3)?;
    let select = |rime: &Rime, schema: Option<&str>| -> Result<(), String> {
        match schema {
            Some(s) if !rime.select_schema(s) => Err(format!("unknown schema '{s}' (see `sime schemas`)")),
            _ => Ok(()),
        }
    };
    // One librime instance; each check below gets a brand-new session on it,
    // which behaves like a fresh process because learning is off.
    let mut rime = open_rime(cli, &paths, false).map_err(e3)?;
    select(&rime, cli.schema.as_deref()).map_err(e3)?;
    let schema = rime.status().schema_id;
    let gen = match keysgen::generate(&rime, &raw, &paths.source, &paths.shared, &data_dir()) {
        Ok(g) => g,
        Err(keysgen::GenError::Fatal(e)) => return Err((3, e)),
        Err(keysgen::GenError::Untypable { text, message, issues }) => {
            if json {
                let mut v = keysgen::failure_json(&text, Some(&schema), draft_name, &message, &issues);
                v["kind"] = serde_json::json!("untypable");
                println!("{v}");
            } else {
                eprint!("sime keys: {message}\n{}", check::report(&issues));
            }
            return Ok(ExitCode::from(1));
        }
    };

    rime.new_session().map_err(e3)?;
    select(&rime, Some(&gen.schema)).map_err(e3)?;
    rime::trace("generate");
    if !keysgen::verify(&rime, &gen.keys, &gen.text) {
        return Err((2, format!("keys '{}' did not replay to the requested text", gen.keys)));
    }
    rime::trace("verify");

    if let Some(name) = draft_name {
        let d = draft::Draft::at(&drafts, name).map_err(e3)?;
        d.create(Some(&gen.schema), force).map_err(e3)?;
        let chunks: Vec<String> = gen.tokens.iter().map(|t| t.combo.clone()).collect();
        d.set_chunks(&chunks).map_err(e3)?;
        rime.new_session().map_err(e3)?;
        select(&rime, Some(&gen.schema)).map_err(e3)?;
        let v = d.replay(&rime).map_err(e3)?;
        if v.text != gen.text || v.composing {
            return Err((2, format!("draft '{name}' did not replay to the requested text")));
        }
    }
    if json {
        println!("{}", gen.json(draft_name));
    } else {
        println!("{}", gen.keys);
    }
    Ok(ExitCode::SUCCESS)
}

fn run_draft(rime: &Rime, d: draft::Draft, cmd: DraftCmd) -> Result<ExitCode, String> {
    let show = |v: &draft::View, json: bool| {
        if json {
            println!("{}", d.json(v));
        } else {
            print!("{}", draft::render(v));
        }
    };
    match cmd {
        DraftCmd::Type { keys, json, .. } => {
            d.push(&keys)?;
            show(&d.replay(rime)?, json);
        }
        DraftCmd::Show { json, .. } => show(&d.replay(rime)?, json),
        DraftCmd::Undo { n, json, .. } => {
            let k = d.undo(n)?;
            if k < n {
                eprintln!("sime: only {k} chunk(s) to undo");
            }
            show(&d.replay(rime)?, json);
        }
        DraftCmd::Text { strict, .. } => {
            let v = d.replay(rime)?;
            if v.composing {
                eprintln!("sime: still composing '{}' — not included (pick, {{space}} or {{Escape}} it)", v.preedit);
                if strict {
                    return Ok(ExitCode::from(2));
                }
            }
            print!("{}", v.text);
            let _ = std::io::stdout().flush();
        }
        DraftCmd::New { .. } | DraftCmd::Ls | DraftCmd::Rm { .. } => unreachable!(),
    }
    Ok(ExitCode::SUCCESS)
}
