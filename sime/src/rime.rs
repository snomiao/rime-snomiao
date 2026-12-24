//! Minimal runtime binding to librime (see ../rime_api.h, librime 1.16).
//!
//! librime is loaded with dlopen so one binary works against Squirrel's
//! bundled dylib, a system librime.so, or Weasel's rime.dll.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs;
use std::path::{Path, PathBuf};

type Bool = c_int;
type SessionId = usize;

#[repr(C)]
struct RimeTraits {
    data_size: c_int,
    shared_data_dir: *const c_char,
    user_data_dir: *const c_char,
    distribution_name: *const c_char,
    distribution_code_name: *const c_char,
    distribution_version: *const c_char,
    app_name: *const c_char,
    modules: *const *const c_char,
    min_log_level: c_int,
    log_dir: *const c_char,
    prebuilt_data_dir: *const c_char,
    staging_dir: *const c_char,
}

#[repr(C)]
struct RimeComposition {
    length: c_int,
    cursor_pos: c_int,
    sel_start: c_int,
    sel_end: c_int,
    preedit: *mut c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RimeCandidate {
    text: *mut c_char,
    comment: *mut c_char,
    reserved: *mut c_void,
}

#[repr(C)]
struct RimeMenu {
    page_size: c_int,
    page_no: c_int,
    is_last_page: Bool,
    highlighted_candidate_index: c_int,
    num_candidates: c_int,
    candidates: *mut RimeCandidate,
    select_keys: *mut c_char,
}

#[repr(C)]
struct RimeCommit {
    data_size: c_int,
    text: *mut c_char,
}

#[repr(C)]
struct RimeContext {
    data_size: c_int,
    composition: RimeComposition,
    menu: RimeMenu,
    commit_text_preview: *mut c_char,
    select_labels: *mut *mut c_char,
}

#[repr(C)]
struct RimeStatus {
    data_size: c_int,
    schema_id: *mut c_char,
    schema_name: *mut c_char,
    is_disabled: Bool,
    is_composing: Bool,
    is_ascii_mode: Bool,
    is_full_shape: Bool,
    is_simplified: Bool,
    is_traditional: Bool,
    is_ascii_punct: Bool,
}

#[repr(C)]
struct RimeCandidateListIterator {
    ptr: *mut c_void,
    index: c_int,
    candidate: RimeCandidate,
}

#[repr(C)]
struct RimeSchemaListItem {
    schema_id: *mut c_char,
    name: *mut c_char,
    reserved: *mut c_void,
}

#[repr(C)]
struct RimeSchemaList {
    size: usize,
    list: *mut RimeSchemaListItem,
}

/// Field order must match `RimeApi` in rime_api.h exactly. Unused entries are
/// kept as pointer-sized placeholders.
#[repr(C)]
struct RimeApi {
    data_size: c_int,
    setup: unsafe extern "C" fn(*mut RimeTraits),
    _set_notification_handler: usize,
    initialize: unsafe extern "C" fn(*mut RimeTraits),
    finalize: unsafe extern "C" fn(),
    start_maintenance: unsafe extern "C" fn(Bool) -> Bool,
    _is_maintenance_mode: usize,
    join_maintenance_thread: unsafe extern "C" fn(),
    _deployer_initialize: usize,
    _prebuild: usize,
    _deploy: usize,
    _deploy_schema: usize,
    _deploy_config_file: usize,
    _sync_user_data: usize,
    create_session: unsafe extern "C" fn() -> SessionId,
    _find_session: usize,
    destroy_session: unsafe extern "C" fn(SessionId) -> Bool,
    _cleanup_stale_sessions: usize,
    _cleanup_all_sessions: usize,
    process_key: unsafe extern "C" fn(SessionId, c_int, c_int) -> Bool,
    _commit_composition: usize,
    clear_composition: unsafe extern "C" fn(SessionId),
    get_commit: unsafe extern "C" fn(SessionId, *mut RimeCommit) -> Bool,
    free_commit: unsafe extern "C" fn(*mut RimeCommit) -> Bool,
    get_context: unsafe extern "C" fn(SessionId, *mut RimeContext) -> Bool,
    free_context: unsafe extern "C" fn(*mut RimeContext) -> Bool,
    get_status: unsafe extern "C" fn(SessionId, *mut RimeStatus) -> Bool,
    free_status: unsafe extern "C" fn(*mut RimeStatus) -> Bool,
    set_option: unsafe extern "C" fn(SessionId, *const c_char, Bool),
    get_option: unsafe extern "C" fn(SessionId, *const c_char) -> Bool,
    _set_property: usize,
    _get_property: usize,
    get_schema_list: unsafe extern "C" fn(*mut RimeSchemaList) -> Bool,
    free_schema_list: unsafe extern "C" fn(*mut RimeSchemaList),
    _get_current_schema: usize,
    select_schema: unsafe extern "C" fn(SessionId, *const c_char) -> Bool,
    _schema_open_to_config_end: [usize; 12],
    _simulate_key_sequence: usize,
    _register_module_to_config_begin_list: [usize; 21],
    get_input: unsafe extern "C" fn(SessionId) -> *const c_char,
    _get_caret_pos: usize,
    select_candidate: unsafe extern "C" fn(SessionId, usize) -> Bool,
    get_version: unsafe extern "C" fn() -> *const c_char,
    _set_caret_pos: usize,
    _select_candidate_on_current_page: usize,
    candidate_list_begin: unsafe extern "C" fn(SessionId, *mut RimeCandidateListIterator) -> Bool,
    candidate_list_next: unsafe extern "C" fn(*mut RimeCandidateListIterator) -> Bool,
    candidate_list_end: unsafe extern "C" fn(*mut RimeCandidateListIterator),
    _user_config_open_to_delete_candidate_on_current_page: [usize; 10],
    _get_state_label_abbreviated: usize,
    _set_input: usize,
}

fn struct_init<T>() -> T {
    // RIME_STRUCT_INIT: zero the struct and set data_size = sizeof(T) - sizeof(int).
    let mut v: T = unsafe { std::mem::zeroed() };
    unsafe { *(&mut v as *mut T as *mut c_int) = (std::mem::size_of::<T>() - std::mem::size_of::<c_int>()) as c_int };
    v
}

fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub text: String,
    pub comment: String,
}

#[derive(Debug, Default)]
pub struct Context {
    pub preedit: String,
    pub cursor: usize,
    pub candidates: Vec<Candidate>,
    pub labels: Vec<String>,
    pub page_no: usize,
    pub page_size: usize,
    pub is_last_page: bool,
    pub highlighted: usize,
}

#[derive(Debug, Default)]
pub struct Status {
    pub schema_id: String,
    pub schema_name: String,
    pub is_composing: bool,
    pub is_ascii_mode: bool,
}

pub struct Paths {
    pub lib: PathBuf,
    pub shared: PathBuf,
    pub source: PathBuf,
    pub user: PathBuf,
    pub log: PathBuf,
}

pub struct Rime {
    _lib: libloading::Library,
    api: &'static RimeApi,
    session: SessionId,
    pub version: String,
    tmp: Option<PathBuf>,
}

impl Rime {
    /// `learn = false` runs on a throwaway copy of the user dir, so nothing
    /// typed or picked changes future rankings (same keys → same result) and
    /// parallel runs never fight over userdb locks.
    pub fn open(paths: &Paths, verbose: bool, learn: bool) -> Result<Self, String> {
        let lib = unsafe { libloading::Library::new(&paths.lib) }
            .map_err(|e| format!("cannot load librime at {}: {e}", paths.lib.display()))?;
        let api: &'static RimeApi = unsafe {
            let get: libloading::Symbol<unsafe extern "C" fn() -> *const RimeApi> =
                lib.get(b"rime_get_api\0").map_err(|e| format!("rime_get_api: {e}"))?;
            let p = get();
            if p.is_null() {
                return Err("rime_get_api returned null".into());
            }
            &*p
        };
        let need = std::mem::size_of::<RimeApi>() - std::mem::size_of::<c_int>();
        if (api.data_size as usize) < need {
            return Err(format!("librime too old (api size {} < {need}); need ≥ 1.11", api.data_size));
        }

        prepare_user_dir(&paths.source, &paths.user)?;
        fs::create_dir_all(&paths.log).ok();
        let tmp = if learn { None } else { Some(scratch_user_dir(&paths.user)?) };
        let user_dir = tmp.clone().unwrap_or_else(|| paths.user.clone());

        let c = |p: &Path| CString::new(p.to_string_lossy().as_bytes()).unwrap();
        let shared = c(&paths.shared);
        let user = c(&user_dir);
        let log = c(&paths.log);
        let prebuilt_path = paths.source.join("build");
        let prebuilt = c(if prebuilt_path.is_dir() { &prebuilt_path } else { &paths.shared });
        let staging = c(&paths.user.join("build"));
        fs::create_dir_all(paths.user.join("build")).ok();
        let name = CString::new("sime").unwrap();
        let code = CString::new("sime").unwrap();
        let ver = CString::new(env!("CARGO_PKG_VERSION")).unwrap();
        let app = CString::new("rime.sime").unwrap();

        let mut traits: RimeTraits = struct_init();
        traits.shared_data_dir = shared.as_ptr();
        traits.user_data_dir = user.as_ptr();
        traits.distribution_name = name.as_ptr();
        traits.distribution_code_name = code.as_ptr();
        traits.distribution_version = ver.as_ptr();
        traits.app_name = app.as_ptr();
        // 3 = FATAL only: blocked userdbs (learning off) log expected ERRORs
        traits.min_log_level = if verbose { 0 } else { 3 };
        traits.log_dir = log.as_ptr();
        traits.prebuilt_data_dir = if prebuilt_path.is_dir() { prebuilt.as_ptr() } else { std::ptr::null() };
        traits.staging_dir = staging.as_ptr();

        // plugins log to stderr before glog is initialised; keep that quiet
        let _quiet = if verbose { None } else { QuietStderr::new() };
        unsafe {
            (api.setup)(&mut traits);
            (api.initialize)(&mut traits);
            if (api.start_maintenance)(0) != 0 {
                drop(_quiet);
                // scratch dirs always look "modified" to rime; that redeploy is
                // cheap (tables are prebuilt), so only announce real ones
                if tmp.is_none() || verbose { eprintln!("sime: deploying Rime data into {} (first run or config changed)…", paths.user.display()); }
                (api.join_maintenance_thread)();

            }
        }
        let session = unsafe { (api.create_session)() };
        if session == 0 {
            return Err("failed to create rime session".into());
        }
        let version = cstr(unsafe { (api.get_version)() });
        Ok(Rime { _lib: lib, api, session, version, tmp })
    }

    pub fn select_schema(&self, id: &str) -> bool {
        let id = CString::new(id).unwrap();
        unsafe { (self.api.select_schema)(self.session, id.as_ptr()) != 0 }
    }

    pub fn schemas(&self) -> Vec<(String, String)> {
        let mut list = RimeSchemaList { size: 0, list: std::ptr::null_mut() };
        let mut out = vec![];
        unsafe {
            if (self.api.get_schema_list)(&mut list) != 0 {
                for i in 0..list.size {
                    let it = &*list.list.add(i);
                    out.push((cstr(it.schema_id), cstr(it.name)));
                }
                (self.api.free_schema_list)(&mut list);
            }
        }
        out
    }

    pub fn clear(&self) {
        api_clear(self.api, self.session)
    }

    pub fn process_key(&self, keysym: i32, mask: i32) -> bool {
        api_process_key(self.api, self.session, keysym, mask)
    }

    pub fn input(&self) -> String {
        api_input(self.api, self.session)
    }

    pub fn take_commit(&self) -> Option<String> {
        api_take_commit(self.api, self.session)
    }

    pub fn context(&self) -> Context {
        api_context(self.api, self.session)
    }

    pub fn status(&self) -> Status {
        api_status(self.api, self.session)
    }

    pub fn get_option(&self, name: &str) -> bool {
        let n = CString::new(name).unwrap();
        unsafe { (self.api.get_option)(self.session, n.as_ptr()) != 0 }
    }

    pub fn set_option(&self, name: &str, v: bool) {
        api_set_option(self.api, self.session, name, v)
    }

    /// All candidates of the current composition (across pages), up to `limit`.
    pub fn candidates(&self, limit: usize) -> Vec<Candidate> {
        api_candidates(self.api, self.session, limit)
    }

    /// Select by absolute index (0-based) in the current candidate list.
    pub fn select(&self, index: usize) -> bool {
        unsafe { (self.api.select_candidate)(self.session, index) != 0 }
    }
}

impl Drop for Rime {
    fn drop(&mut self) {
        unsafe {
            (self.api.destroy_session)(self.session);
            (self.api.finalize)();
        }
        if let Some(t) = &self.tmp {
            fs::remove_dir_all(t).ok();
        }
    }
}

fn api_clear(api: &RimeApi, session: SessionId) {
    unsafe { (api.clear_composition)(session) }
}

fn api_process_key(api: &RimeApi, session: SessionId, keysym: i32, mask: i32) -> bool {
    unsafe { (api.process_key)(session, keysym, mask) != 0 }
}

fn api_input(api: &RimeApi, session: SessionId) -> String {
    cstr(unsafe { (api.get_input)(session) })
}

fn api_take_commit(api: &RimeApi, session: SessionId) -> Option<String> {
    let mut commit: RimeCommit = struct_init();
    unsafe {
        if (api.get_commit)(session, &mut commit) != 0 {
            let t = cstr(commit.text);
            (api.free_commit)(&mut commit);
            return Some(t);
        }
    }
    None
}

fn api_context(api: &RimeApi, session: SessionId) -> Context {
    let mut ctx: RimeContext = struct_init();
    let mut out = Context::default();
    unsafe {
        if (api.get_context)(session, &mut ctx) == 0 {
            return out;
        }
        out.preedit = cstr(ctx.composition.preedit);
        out.cursor = ctx.composition.cursor_pos.max(0) as usize;
        let m = &ctx.menu;
        out.page_no = m.page_no.max(0) as usize;
        out.page_size = m.page_size.max(0) as usize;
        out.is_last_page = m.is_last_page != 0;
        out.highlighted = m.highlighted_candidate_index.max(0) as usize;
        for i in 0..m.num_candidates.max(0) as usize {
            let c = *m.candidates.add(i);
            out.candidates.push(Candidate { text: cstr(c.text), comment: cstr(c.comment) });
            let label = if !ctx.select_labels.is_null() {
                cstr(*ctx.select_labels.add(i))
            } else if !m.select_keys.is_null() {
                CStr::from_ptr(m.select_keys).to_bytes().get(i).map(|b| (*b as char).to_string()).unwrap_or_default()
            } else {
                String::new()
            };
            out.labels.push(if label.is_empty() { ((i + 1) % 10).to_string() } else { label });
        }
        (api.free_context)(&mut ctx);
    }
    out
}

fn api_status(api: &RimeApi, session: SessionId) -> Status {
    let mut st: RimeStatus = struct_init();
    let mut out = Status::default();
    unsafe {
        if (api.get_status)(session, &mut st) != 0 {
            out.schema_id = cstr(st.schema_id);
            out.schema_name = cstr(st.schema_name);
            out.is_composing = st.is_composing != 0;
            out.is_ascii_mode = st.is_ascii_mode != 0;
            (api.free_status)(&mut st);
        }
    }
    out
}

fn api_set_option(api: &RimeApi, session: SessionId, name: &str, v: bool) {
    let n = CString::new(name).unwrap();
    unsafe { (api.set_option)(session, n.as_ptr(), v as Bool) }
}

fn api_candidates(api: &RimeApi, session: SessionId, limit: usize) -> Vec<Candidate> {
    let mut out = vec![];
    let mut it: RimeCandidateListIterator = unsafe { std::mem::zeroed() };
    unsafe {
        if (api.candidate_list_begin)(session, &mut it) == 0 {
            return out;
        }
        while out.len() < limit && (api.candidate_list_next)(&mut it) != 0 {
            out.push(Candidate { text: cstr(it.candidate.text), comment: cstr(it.candidate.comment) });
        }
        (api.candidate_list_end)(&mut it);
    }
    out
}

/// A per-process user dir: links to everything in `user` except the userdbs,
/// with private copies of the files rime rewrites. Stale ones are swept.
fn scratch_user_dir(user: &Path) -> Result<PathBuf, String> {
    let root = user.with_file_name("scratch");
    fs::create_dir_all(&root).map_err(|e| format!("create {}: {e}", root.display()))?;
    if let Ok(rd) = fs::read_dir(&root) {
        for e in rd.flatten() {
            let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok());
            if old.is_some_and(|d| d.as_secs() > 3600) {
                fs::remove_dir_all(e.path()).ok();
            }
        }
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = root.join(format!("{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    for e in fs::read_dir(user).map_err(|e| e.to_string())?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".userdb") || name == "build" || name.starts_with('.') {
            continue;
        }
        let src = e.path();
        if name == "user.yaml" || name == "installation.yaml" {
            fs::copy(&src, dir.join(&name)).ok();
        } else {
            let target = fs::read_link(&src).unwrap_or(src);
            link(&target, &dir.join(&name)).map_err(|err| format!("link {name}: {err}"))?;
        }
    }
    // Rime also learns *within* a session (a pick re-ranks the next lookup),
    // so a fresh userdb isn't enough for "same keys → same text". A plain file
    // where each <name>.userdb directory would go makes it fail to open; the
    // translators then run on their dictionaries alone.
    let mut names: Vec<String> = vec![];
    for e in fs::read_dir(user).map_err(|e| e.to_string())?.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        for suffix in [".dict.yaml", ".schema.yaml", ".userdb"] {
            if let Some(base) = n.strip_suffix(suffix) {
                names.push(base.to_string());
            }
        }
    }
    for base in names {
        let p = dir.join(format!("{base}.userdb"));
        if !p.exists() {
            fs::write(&p, b"sime: user dictionary disabled (learning is off)\n").ok();
        }
    }
    Ok(dir)
}

/// sime keeps its own user data dir so it never fights the running IME over
/// userdb locks or its build dir. Config files are mirrored from `source`
/// (symlinks where possible) and compiled tables are reused via prebuilt_data_dir.
fn prepare_user_dir(source: &Path, user: &Path) -> Result<(), String> {
    fs::create_dir_all(user).map_err(|e| format!("create {}: {e}", user.display()))?;
    let skip = |name: &str| {
        name == "build" || name == "user.yaml" || name == "installation.yaml" || name == "sync"
            || name.ends_with(".userdb") || name.ends_with(".userdb.txt") || name.starts_with('.')
    };
    // drop links whose target vanished
    if let Ok(rd) = fs::read_dir(user) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_symlink() && !p.exists() {
                fs::remove_file(&p).ok();
            }
        }
    }
    let rd = fs::read_dir(source).map_err(|e| format!("read Rime dir {}: {e}", source.display()))?;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if skip(&name) {
            continue;
        }
        let dst = user.join(&name);
        if dst.symlink_metadata().is_ok() {
            continue;
        }
        link(&e.path(), &dst).map_err(|err| format!("link {} → {}: {err}", e.path().display(), dst.display()))?;
    }
    Ok(())
}

#[cfg(unix)]
fn link(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(src, dst)
}

#[cfg(windows)]
fn link(src: &Path, dst: &Path) -> std::io::Result<()> {
    let r = if src.is_dir() {
        std::os::windows::fs::symlink_dir(src, dst)
    } else {
        std::os::windows::fs::symlink_file(src, dst)
    };
    r.or_else(|_| copy_recursive(src, dst))
}

#[cfg(windows)]
fn copy_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    if src.is_dir() {
        fs::create_dir_all(dst)?;
        for e in fs::read_dir(src)?.flatten() {
            copy_recursive(&e.path(), &dst.join(e.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(src, dst).map(|_| ())
    }
}

/// Temporarily point fd 2 at /dev/null (unix); restored on drop.
struct QuietStderr {
    #[cfg(unix)]
    saved: c_int,
}

impl QuietStderr {
    #[cfg(unix)]
    fn new() -> Option<Self> {
        unsafe {
            let saved = libc::dup(2);
            let null = libc::open(b"/dev/null\0".as_ptr() as *const c_char, libc::O_WRONLY);
            if saved < 0 || null < 0 {
                return None;
            }
            libc::dup2(null, 2);
            libc::close(null);
            Some(QuietStderr { saved })
        }
    }
    #[cfg(not(unix))]
    fn new() -> Option<Self> {
        None
    }
}

impl Drop for QuietStderr {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::dup2(self.saved, 2);
            libc::close(self.saved);
        }
    }
}
