//! `sime daemon`: keep one librime warm so each `sime` call skips librime's
//! setup and maintenance (~0.4 s) and only pays for its own work.
//!
//! Every client connection gets a brand-new session on the shared engine,
//! with learning off, so it behaves exactly like a fresh process. The daemon
//! is started on demand by the first command that wants it, and exits after
//! `SIME_DAEMON_IDLE` seconds (default 300) without requests. One daemon per
//! sime binary + Rime setup: rebuilding sime or pointing at another Rime dir
//! gets a new one, and editing the Rime config retires the old one.
//!
//! Protocol: one JSON object per line each way over a unix socket in
//! `<data>/daemon/` (mode 0700). Requests are `{"op": …, …}`; replies are
//! `{"r": …}` or `{"err": "…"}`.

use crate::keys;
use crate::rime::{Engine, Paths, Rime};
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DEFAULT_IDLE_SECS: u64 = 300;

fn idle_timeout() -> Duration {
    let secs = std::env::var("SIME_DAEMON_IDLE").ok().and_then(|s| s.parse().ok()).unwrap_or(DEFAULT_IDLE_SECS);
    Duration::from_secs(secs.max(1))
}

pub fn dir(paths: &Paths) -> PathBuf {
    paths.user.with_file_name("daemon")
}

/// Identifies "this binary on this Rime setup".
fn key(paths: &Paths) -> String {
    let mut h = DefaultHasher::new();
    if let Ok(exe) = std::env::current_exe() {
        exe.hash(&mut h);
        if let Ok(m) = fs::metadata(&exe) {
            m.len().hash(&mut h);
            m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).hash(&mut h);
        }
    }
    for p in [&paths.lib, &paths.shared, &paths.source, &paths.user] {
        p.hash(&mut h);
    }
    // the daemon's lua sees its own env, so a different setting needs its own daemon
    std::env::var_os("RIME_LLM_OFF").hash(&mut h);
    format!("{:016x}", h.finish())
}

pub fn socket_path(paths: &Paths) -> PathBuf {
    dir(paths).join(format!("{}.sock", key(paths)))
}

/// Size+mtime of everything rime reads from the source dir (and its compiled
/// `build/`), minus files the running IME rewrites on its own (user.yaml…).
fn config_sig(source: &Path) -> u64 {
    fn walk(dir: &Path, depth: usize, h: &mut DefaultHasher) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "user.yaml" || name == "installation.yaml" || name == "sync"
                || name.ends_with(".userdb") || name.ends_with(".userdb.txt") || name.ends_with(".log")
            {
                continue;
            }
            let Ok(m) = fs::metadata(e.path()) else { continue };
            name.hash(h);
            if m.is_dir() {
                if depth < 2 {
                    walk(&e.path(), depth + 1, h);
                }
            } else {
                m.len().hash(h);
                m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).hash(h);
            }
        }
    }
    let mut h = DefaultHasher::new();
    walk(source, 0, &mut h);
    h.finish()
}

// ---------------------------------------------------------------- client

pub struct Conn {
    r: BufReader<UnixStream>,
    w: UnixStream,
}

impl Conn {
    fn open(sock: &Path) -> std::io::Result<Conn> {
        let w = UnixStream::connect(sock)?;
        Ok(Conn { r: BufReader::new(w.try_clone()?), w })
    }

    fn call(&mut self, req: &Value) -> std::io::Result<Value> {
        writeln!(self.w, "{req}")?;
        let mut line = String::new();
        if self.r.read_line(&mut line)? == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "daemon closed the connection"));
        }
        serde_json::from_str(&line).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }

    /// Call `op`; the daemon going away mid-command is fatal.
    pub fn get(&mut self, op: &str, mut args: Value) -> Value {
        args["op"] = json!(op);
        match self.call(&args) {
            Ok(mut v) => match v.get("err").and_then(|e| e.as_str()) {
                Some(e) => {
                    eprintln!("sime: daemon: {e}");
                    std::process::exit(3)
                }
                None => v["r"].take(),
            },
            Err(e) => {
                eprintln!("sime: lost the daemon ({e}); retry, or pass --no-daemon");
                std::process::exit(3)
            }
        }
    }

    pub fn unit(&mut self, op: &str, args: Value) -> Result<(), String> {
        self.get(op, args);
        Ok(())
    }
}

/// Greet a running daemon: Some((conn, hello)) if it is current.
fn hello(sock: &Path) -> Option<(Conn, Value)> {
    let mut c = Conn::open(sock).ok()?;
    let v = c.call(&json!({"op": "hello"})).ok()?;
    if v["r"]["ok"].as_bool() == Some(true) {
        let r = v["r"].clone();
        Some((c, r))
    } else {
        None
    }
}

/// A session on the daemon, starting it if needed. None → run locally.
pub fn connect(paths: &Paths) -> Option<Rime> {
    let sock = socket_path(paths);
    if let Some((c, h)) = hello(&sock) {
        return Some(Rime::remote(c, h["version"].as_str().unwrap_or("").into()));
    }
    let mut child = spawn(paths).ok()?;
    let deadline = Instant::now() + Duration::from_secs(120); // first deploy can be slow
    while Instant::now() < deadline {
        if let Some((c, h)) = hello(&sock) {
            return Some(Rime::remote(c, h["version"].as_str().unwrap_or("").into()));
        }
        // exit 0 = another daemon won the start race; keep waiting for it
        if let Ok(Some(st)) = child.try_wait() {
            if !st.success() {
                return None;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    None
}

fn spawn(paths: &Paths) -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe()?;
    let args: Vec<OsString> = vec![
        "--librime".into(),
        paths.lib.clone().into(),
        "--shared-dir".into(),
        paths.shared.clone().into(),
        "--rime-dir".into(),
        paths.source.clone().into(),
        "daemon".into(),
        "run".into(),
    ];
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn()
}

pub fn status(paths: &Paths) -> Option<Value> {
    hello(&socket_path(paths)).map(|(_, h)| h)
}

pub fn stop(paths: &Paths) -> bool {
    let Some((mut c, _)) = hello(&socket_path(paths)) else { return false };
    c.call(&json!({"op": "stop"})).is_ok()
}

// ---------------------------------------------------------------- server

enum Job {
    Open(u64, mpsc::Sender<Value>),
    Call(u64, Value, mpsc::Sender<Value>),
    Close(u64),
}

struct Lock(#[allow(dead_code)] fs::File); // held for the flock

impl Lock {
    fn try_take(path: &Path) -> Option<Lock> {
        use std::os::fd::AsRawFd;
        let f = fs::OpenOptions::new().create(true).truncate(false).write(true).open(path).ok()?;
        (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(Lock(f))
    }
}

pub fn run(paths: &Paths) -> Result<ExitCode, String> {
    let dir = dir(paths);
    fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).ok();
    let key = key(paths);
    let sock = dir.join(format!("{key}.sock"));
    let Some(lock) = Lock::try_take(&dir.join(format!("{key}.lock"))) else {
        return Ok(ExitCode::SUCCESS); // another daemon is starting or running
    };
    let mut lock = Some(lock);
    sweep_locks(&dir, &key);

    let engine = Rc::new(Engine::open(paths, false, false)?);
    let sig = config_sig(&paths.source);
    fs::remove_file(&sock).ok();
    let listener = UnixListener::bind(&sock).map_err(|e| format!("bind {}: {e}", sock.display()))?;
    fs::set_permissions(&sock, fs::Permissions::from_mode(0o600)).ok();

    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::spawn(move || {
        for (id, stream) in (1u64..).zip(listener.incoming()) {
            let Ok(stream) = stream else { continue };
            let tx = tx.clone();
            std::thread::spawn(move || serve_conn(id, stream, tx));
        }
    });

    let started = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let idle = idle_timeout();
    let mut sessions: HashMap<u64, Rime> = HashMap::new();
    let mut last = Instant::now();
    let mut touched = Instant::now();
    let mut draining = false;
    let retire = |lock: &mut Option<Lock>, draining: &mut bool| {
        // new clients start a fresh daemon; this one finishes its sessions
        fs::remove_file(&sock).ok();
        lock.take();
        *draining = true;
    };
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(Job::Open(id, reply)) => {
                last = Instant::now();
                if draining || config_sig(&paths.source) != sig {
                    if !draining {
                        retire(&mut lock, &mut draining);
                    }
                    reply.send(json!({"r": {"ok": false, "stale": true}})).ok();
                    continue;
                }
                match Rime::on(engine.clone()) {
                    Ok(r) => {
                        sessions.insert(id, r);
                        reply.send(json!({"r": {
                            "ok": true, "version": engine.version, "pid": std::process::id(),
                            "started": started, "idle_secs": idle.as_secs(), "socket": sock,
                        }})).ok();
                    }
                    Err(e) => {
                        reply.send(json!({"err": e})).ok();
                    }
                }
            }
            Ok(Job::Call(id, req, reply)) => {
                last = Instant::now();
                let out = match sessions.get_mut(&id) {
                    None => json!({"err": "no session (say hello first)"}),
                    Some(r) => {
                        if req["op"] == "stop" {
                            if !draining {
                                retire(&mut lock, &mut draining);
                            }
                            json!({"r": true})
                        } else {
                            handle(r, &req)
                        }
                    }
                };
                reply.send(out).ok();
            }
            Ok(Job::Close(id)) => {
                sessions.remove(&id);
                last = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if sessions.is_empty() && (draining || last.elapsed() >= idle) {
            break;
        }
        if touched.elapsed() >= Duration::from_secs(60) {
            engine.touch();
            touched = Instant::now();
        }
    }
    if !draining {
        fs::remove_file(&sock).ok();
    }
    drop(sessions);
    drop(engine); // finalize + remove the scratch dir
    drop(lock);
    std::process::exit(0)
}

/// Drop lock files of daemons that are gone (old builds, other setups).
fn sweep_locks(dir: &Path, ours: &str) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()).map(String::from) else { continue };
        if stem == ours || p.extension().and_then(|x| x.to_str()) != Some("lock") {
            continue;
        }
        if let Some(l) = Lock::try_take(&p) {
            // nobody holds it: no daemon for that key is alive
            fs::remove_file(dir.join(format!("{stem}.sock"))).ok();
            fs::remove_file(&p).ok();
            drop(l);
        }
    }
}

fn serve_conn(id: u64, stream: UnixStream, tx: mpsc::Sender<Job>) {
    let Ok(w) = stream.try_clone() else { return };
    let mut w = w;
    let mut r = BufReader::new(stream);
    let mut opened = false;
    let mut line = String::new();
    loop {
        line.clear();
        match r.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                writeln!(w, "{}", json!({"err": format!("bad request: {e}")})).ok();
                continue;
            }
        };
        let (rtx, rrx) = mpsc::channel();
        let job = if req["op"] == "hello" && !opened {
            opened = true;
            Job::Open(id, rtx)
        } else {
            Job::Call(id, req, rtx)
        };
        if tx.send(job).is_err() {
            break;
        }
        let Ok(out) = rrx.recv() else { break };
        if writeln!(w, "{out}").is_err() {
            break;
        }
    }
    tx.send(Job::Close(id)).ok();
}

fn handle(r: &mut Rime, q: &Value) -> Value {
    let s = |k: &str| q[k].as_str().unwrap_or("").to_string();
    let n = |k: &str| q[k].as_i64().unwrap_or(0);
    let r_ = match q["op"].as_str().unwrap_or("") {
        "select_schema" => json!(r.select_schema(&s("id"))),
        "schemas" => json!(r.schemas()),
        "clear" => {
            r.clear();
            Value::Null
        }
        "process_key" => json!(r.process_key(n("sym") as i32, n("mask") as i32)),
        "input" => json!(r.input()),
        "take_commit" => json!(r.take_commit()),
        "context" => r.context().json(),
        "status" => r.status().json(),
        "get_option" => json!(r.get_option(&s("name"))),
        "set_option" => {
            r.set_option(&s("name"), q["v"].as_bool().unwrap_or(false));
            Value::Null
        }
        "candidates" => {
            let limit = q["limit"].as_u64().unwrap_or(0) as usize;
            Value::Array(r.candidates(limit).iter().map(|c| c.json()).collect())
        }
        "select" => json!(r.select(q["index"].as_u64().unwrap_or(0) as usize)),
        "new_session" => match r.new_session() {
            Ok(()) => Value::Null,
            Err(e) => return json!({"err": e}),
        },
        "type" => {
            let ks: Vec<keys::Key> = q["keys"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|k| keys::Key { sym: k[0].as_i64().unwrap_or(0) as i32, mask: k[1].as_i64().unwrap_or(0) as i32 })
                .collect();
            let mut text = s("text");
            keys::type_keys(r, &ks, &mut text);
            json!(text)
        }
        op => return json!({"err": format!("unknown op '{op}'")}),
    };
    json!({"r": r_})
}
