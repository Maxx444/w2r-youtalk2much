//! The game-facing layer: settings, the hooks on the game's voice routines, the plugin manager
//! card and the debug log.
//!
//! How a line is paced (the design Quiet Unit Voices uses, written here from scratch):
//! - The four voice emitters (`SoundAck`, `SoundUnitD`, `SoundTrainedReady`, `SoundUnitReady`)
//!   always run, because they also do other work (the click counter that leads to the annoyed
//!   lines, the spot the Space bar jumps to). Their hooks only note which group the line is and
//!   the unit's type while the game's own routine runs.
//! - The two play routines they end in (`SoundPlayNear`, `SoundPlayFar`) are the only place a
//!   line is skipped: with a note set and the line's group busy, the play is not called.
//! - A played line starts its wait: its own length (from `SoundTable` and its DirectSound buffer)
//!   plus the gap.
//!
//! Hooks run on the game's thread. Host functions are only called from the thread that ran
//! `on_load` (the main thread); anything else in a detour is plain Rust and fault-safe reads.

use core::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use w2r_abi::*;

use crate::logs;
use crate::model::{self, Decision, Emitter, GROUPS, Group, Pacer, Scope, Settings};

static HOST: AtomicPtr<W2rHost> = AtomicPtr::new(core::ptr::null_mut());
static PACER: Mutex<Option<Pacer>> = Mutex::new(None);
static EPOCH: OnceLock<Instant> = OnceLock::new();

static DEBUG: AtomicBool = AtomicBool::new(false);
/// The open debug logs (launch and match).
static LOGS: Mutex<Logs> = Mutex::new(Logs { dir: None, launch: None, game: None, pending: None });
/// This launch's log name, fixed when the plugin loads (`2026-12-06_00-01`).
static LAUNCH: OnceLock<String> = OnceLock::new();
/// The card's "Clean up match logs" state: the files and size it asks about, and the last result.
static CLEANUP: Mutex<Cleanup> = Mutex::new(Cleanup { asking: None, result: String::new() });

/// Game data, found once in `on_load`.
struct Game {
    /// `SoundTable`'s address: 0x163 entries of 0x18 bytes, byte length at +0x00, the
    /// DirectSound buffer at +0x14.
    sound_table: usize,
    /// `UnitTypeFlags` by unit type (bit 0x20: a building).
    type_flags: Vec<u32>,
}
static GAME: OnceLock<Game> = OnceLock::new();

const SOUND_COUNT: usize = 0x163;
const SOUND_STRIDE: usize = 0x18;
const SOUND_BUFFER: usize = 0x14;
/// `IDirectSoundBuffer::GetFormat`'s slot in the vtable (5th method).
const VT_GET_FORMAT: usize = 0x14;
/// `IDirectSoundBuffer::GetCurrentPosition` and `GetStatus` slots.
const VT_GET_POSITION: usize = 0x10;
const VT_GET_STATUS: usize = 0x24;
const DSBSTATUS_PLAYING: u32 = 1;
/// The game's effects are 22050 Hz, 16-bit mono when the buffer cannot be asked.
const FALLBACK_BYTES_PER_SEC: u32 = 44_100;
/// The unit's type byte.
const UNIT_TYPE: usize = 0x27;
const FLAG_BUILDING: u32 = 0x20;

/// The note an emitter hook leaves for the play hook while the game's routine runs:
/// `(group + 1) << 8 | unit type`, 0 for none.
static NOTE: AtomicU32 = AtomicU32::new(0);
/// The unit of the last click, so a repeat click on the same unit stays the game's.
static LAST_CLICK: AtomicUsize = AtomicUsize::new(0);

/// Each hooked routine's `original` (the next detour in the chain, or the game's code).
static ORIG_ACK: AtomicUsize = AtomicUsize::new(0);
static ORIG_SELECT: AtomicUsize = AtomicUsize::new(0);
static ORIG_TRAINED: AtomicUsize = AtomicUsize::new(0);
static ORIG_UNIT_READY: AtomicUsize = AtomicUsize::new(0);
static ORIG_NEAR: AtomicUsize = AtomicUsize::new(0);
static ORIG_FAR: AtomicUsize = AtomicUsize::new(0);
static HOOKS: Mutex<Vec<W2rHandle>> = Mutex::new(Vec::new());

/// The card's lines, each under the host's 128-byte UI limit.
const INTRO: [&str; 3] = [
    "Keeps voice lines from piling up: a line of a unit kind waits until that kind's",
    "last line has finished, plus the gap. Settings: Options > Sound > You Talk 2 Much",
    "(Scope 'All Units' makes one line wait for any unit of the group).",
];
const CREDITS: [&str; 5] = [
    "By Maxx444. Requested by dannyldd.",
    "Pacing idea from NGAS (New Generation Audio System) for War2Combat",
    "by dannyldd, Ed Gorod and Mistral.",
    "Per-unit-kind pause and skip-at-play design from Quiet Unit Voices",
    "by Beau Hastings (a port of dannyldd's NGAS). Built on Beau's W2R SDK.",
];

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut *mut c_void) -> i32;
    fn GetModuleFileNameW(module: *mut c_void, name: *mut u16, size: u32) -> u32;
    fn GetLocalTime(time: *mut SystemTime16);
    fn ReadProcessMemory(
        process: *mut c_void,
        base: *const c_void,
        buffer: *mut c_void,
        size: usize,
        read: *mut usize,
    ) -> i32;
}

fn host() -> Option<&'static W2rHost> {
    unsafe { HOST.load(Ordering::Acquire).as_ref() }
}

fn s(text: &str) -> W2rStr {
    W2rStr {
        ptr: text.as_ptr().cast(),
        len: text.len() as u32,
    }
}

fn log(level: u32, msg: &str) {
    if let Some(h) = host() {
        unsafe { (h.log)(h.token, level, s(msg)) };
    }
}

/// Milliseconds since the plugin loaded, real time.
fn now_ms() -> u64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// A fault-safe read of game memory: `None` instead of a crash for a bad address.
fn read<const N: usize>(addr: usize) -> Option<[u8; N]> {
    if addr == 0 {
        return None;
    }
    let mut buf = [0u8; N];
    let mut got = 0usize;
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            addr as *const c_void,
            buf.as_mut_ptr().cast(),
            N,
            &mut got,
        )
    };
    (ok != 0 && got == N).then_some(buf)
}

fn read_u8(addr: usize) -> Option<u8> {
    read::<1>(addr).map(|b| b[0])
}

fn read_u32(addr: usize) -> Option<u32> {
    read::<4>(addr).map(u32::from_le_bytes)
}

fn with_pacer<R>(f: impl FnOnce(&mut Pacer) -> R) -> R {
    let mut guard = PACER.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(Pacer::default))
}

// ---------------------------------------------------------------------------------------------
// Settings

fn get_i64(key: &str, default: i64) -> i64 {
    let Some(h) = host() else { return default };
    let mut v = 0i64;
    if unsafe { (h.settings_get_i64)(h.token, s(key), &mut v) } == W2R_OK { v } else { default }
}

fn set_i64(key: &str, value: i64) {
    if let Some(h) = host() {
        unsafe { (h.settings_set_i64)(h.token, s(key), value) };
    }
}

fn load_settings() -> Settings {
    let mut out = Settings {
        enabled: get_i64(model::ENABLED_KEY, 1) != 0,
        ..Settings::default()
    };
    for g in GROUPS {
        let st = &mut out.groups[g as usize];
        st.on = get_i64(g.on_key(), i64::from(g.default_on())) != 0;
        st.scope = Scope::from_index(get_i64(g.scope_key(), Scope::SameKind as i64));
        st.gap_ms = model::gap_ms(get_i64(g.gap_key(), model::GAP_DEFAULT_INDEX as i64));
    }
    out
}

fn def(kind: u32, key: &str, label: &str, description: &str, active_when: &str) -> W2rSettingDef {
    W2rSettingDef {
        struct_size: W2R_SETTING_DEF_V1_SIZE,
        kind,
        default_int: 0,
        min: 0,
        max: 0,
        flags: 0,
        choice_count: 0,
        choices: core::ptr::null(),
        reserved: 0,
        key: s(key),
        label: s(label),
        description: s(description),
        category: s(model::OPTIONS_CATEGORY),
        subcategory: s(model::OPTIONS_HEADING),
        default_str: s(""),
        active_when: s(active_when),
    }
}

/// Options > Sound > "You Talk 2 Much": the master switch, then per group its checkbox, scope
/// and gap (greyed while the group or the master switch is off).
fn declare_settings(h: &W2rHost) {
    if h.struct_size < W2R_HOST_SETTINGS_DECLARE_SIZE {
        log(W2R_LOG_WARN, "this core has no settings screen; running on the defaults");
        return;
    }
    let submit = |d: &W2rSettingDef, key: &str| {
        let st = unsafe { (h.settings_declare)(h.token, d) };
        if st != W2R_OK {
            log(W2R_LOG_WARN, &format!("declaring {key}: status {st}"));
        }
    };
    let mut master = def(
        W2R_SETTING_BOOL,
        model::ENABLED_KEY,
        "Pace Unit Voices",
        "Off plays every voice line as the game does.",
        "",
    );
    master.default_int = 1;
    submit(&master, model::ENABLED_KEY);

    let scopes: Vec<W2rStr> = model::SCOPE_LABELS.iter().map(|l| s(l)).collect();
    let gaps: Vec<W2rStr> = model::GAP_LABELS.iter().map(|l| s(l)).collect();
    for g in GROUPS {
        let mut on = def(W2R_SETTING_BOOL, g.on_key(), g.title(), g.description(), model::ENABLED_KEY);
        on.default_int = i64::from(g.default_on());
        submit(&on, g.on_key());

        let mut scope = def(
            W2R_SETTING_CHOICE,
            g.scope_key(),
            "Scope",
            "Same Unit Kind: a line holds back lines of the same unit type only. All Units: any line of this group.",
            g.on_key(),
        );
        scope.choices = scopes.as_ptr();
        scope.choice_count = scopes.len() as u32;
        scope.default_int = Scope::SameKind as i64;
        submit(&scope, g.scope_key());

        let mut gap = def(
            W2R_SETTING_CHOICE,
            g.gap_key(),
            "Gap",
            "Extra quiet time after each line has finished.",
            g.on_key(),
        );
        gap.choices = gaps.as_ptr();
        gap.choice_count = gaps.len() as u32;
        gap.default_int = model::GAP_DEFAULT_INDEX as i64;
        submit(&gap, g.gap_key());
    }
}

// ---------------------------------------------------------------------------------------------
// Debug logs in w2r\logs\w2r-youtalk2much\ (see logs.rs for the files and what is kept)
//
// The plugin's own folder under the loader's logs, not w2r.log (w2r.log gets one pointer line).
// Written with std::fs, not host calls, so lines from any thread are kept.

/// `w2r\logs\w2r-youtalk2much`: two folders up from this DLL (`w2r\plugins\w2r-youtalk2much\<dll>`),
/// then `logs\w2r-youtalk2much`.
fn logs_dir() -> Option<std::path::PathBuf> {
    const FROM_ADDRESS: u32 = 0x4;
    const UNCHANGED_REFCOUNT: u32 = 0x2;
    let mut module: *mut c_void = core::ptr::null_mut();
    let here = logs_dir as *const () as *const u16;
    if unsafe { GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, here, &mut module) } == 0 {
        return None;
    }
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    use std::os::windows::ffi::OsStringExt;
    let dll = std::path::PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
    let plugins = dll.parent()?.parent()?;
    if !plugins.file_name()?.eq_ignore_ascii_case("plugins") {
        return None; // not loaded from w2r\plugins: don't guess where the logs are
    }
    Some(plugins.parent()?.join("logs").join("w2r-youtalk2much"))
}

struct Logs {
    dir: Option<std::path::PathBuf>,
    launch: Option<logs::Writer>,
    /// The match log while a match runs.
    game: Option<logs::Writer>,
    /// A match that has started but has no voice line yet: its log name and start time (ms). The
    /// match log is only made on the first voice line, so a match quit at once leaves no file.
    pending: Option<(String, u64)>,
}

struct Cleanup {
    asking: Option<(Vec<std::path::PathBuf>, u64)>,
    result: String,
}

fn logs_lock() -> std::sync::MutexGuard<'static, Logs> {
    LOGS.lock().unwrap_or_else(|e| e.into_inner())
}

#[repr(C)]
#[derive(Default)]
struct SystemTime16 {
    year: u16,
    month: u16,
    weekday: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    millis: u16,
}

fn local_stamp() -> logs::Stamp {
    let mut t = SystemTime16::default();
    unsafe { GetLocalTime(&mut t) };
    logs::Stamp { year: t.year, month: t.month, day: t.day, hour: t.hour, minute: t.minute, second: t.second }
}

/// At load: fixes this launch's log name and deletes old launch logs (never match logs).
fn start_launch() {
    let base = LAUNCH.get_or_init(|| logs::launch_base(local_stamp()));
    if let Some(dir) = logs_dir() {
        let gone = logs::prune_launch_logs(&dir, base);
        if gone > 0 {
            log(W2R_LOG_DEBUG, &format!("deleted {gone} old launch log file(s)"));
        }
        logs_lock().dir = Some(dir);
    }
}

fn set_debug(on: bool) {
    DEBUG.store(false, Ordering::Release);
    let mut l = logs_lock();
    l.launch = None;
    l.game = None;
    l.pending = None;
    if !on {
        return;
    }
    let Some(dir) = l.dir.clone().or_else(logs_dir) else {
        drop(l);
        log(W2R_LOG_WARN, "could not find the logs folder; debug log stays off");
        return;
    };
    l.dir = Some(dir.clone());
    let base = LAUNCH.get_or_init(|| logs::launch_base(local_stamp()));
    match logs::Writer::open(&dir, base) {
        Ok(w) => {
            let path = w.path();
            l.launch = Some(w);
            drop(l);
            DEBUG.store(true, Ordering::Release);
            log(W2R_LOG_INFO, &format!("debug log: {}", path.display()));
            debug_line("debug log on (ms = time since the game loaded the plugin)");
        }
        Err(e) => {
            drop(l);
            log(W2R_LOG_WARN, &format!("could not open a log in {}: {e}; debug log stays off", dir.display()));
        }
    }
}

/// A match starts: its log is made on its first voice line (see `voice_line`).
fn start_match_log() {
    if !DEBUG.load(Ordering::Acquire) {
        return;
    }
    let mut l = logs_lock();
    l.game = None;
    l.pending = Some((logs::match_base(local_stamp()), now_ms()));
}

fn end_match_log() {
    let mut l = logs_lock();
    l.pending = None;
    if let Some(mut w) = l.game.take() {
        let _ = w.write_line(&stamp_line("--- match end ---"));
    }
    if let Some(launch) = l.launch.as_mut() {
        let _ = launch.write_line(&stamp_line("--- match end ---"));
    }
}

fn stamp_line(text: &str) -> String {
    format!("{:>9} ms  {text}\r\n", now_ms())
}

/// A marker line (match start, settings changed...): the match log once it exists, else the
/// launch log. Never makes a match log.
fn debug_line(text: &str) {
    if !DEBUG.load(Ordering::Acquire) {
        return;
    }
    let line = stamp_line(text);
    let mut l = logs_lock();
    let l = &mut *l;
    if let Some(w) = l.game.as_mut().or(l.launch.as_mut()) {
        let _ = w.write_line(&line);
    }
}

/// A voice line: makes the match log on a match's first one (the launch log says which file),
/// then writes it there; outside a match it goes to the launch log.
fn voice_line(text: &str) {
    if !DEBUG.load(Ordering::Acquire) {
        return;
    }
    let mut l = logs_lock();
    let l = &mut *l;
    if let Some((base, started)) = l.pending.take() {
        let note = match l.dir.as_deref().map(|d| logs::Writer::open(d, &base)) {
            Some(Ok(mut w)) => {
                let name = w.path().file_name().unwrap_or_default().to_string_lossy().into_owned();
                let _ = w.write_line(&format!("{started:>9} ms  --- match start ---\r\n"));
                l.game = Some(w);
                format!("--- first voice line: this match's lines go to {name} ---")
            }
            Some(Err(e)) => format!("--- could not make a match log ({e}); lines stay here ---"),
            None => "--- no logs folder for a match log; lines stay here ---".into(),
        };
        if let Some(w) = l.launch.as_mut() {
            let _ = w.write_line(&stamp_line(&note));
        }
    }
    let line = stamp_line(text);
    if let Some(w) = l.game.as_mut().or(l.launch.as_mut()) {
        let _ = w.write_line(&line);
    }
}

/// The card's "Clean up match logs" button: asks first, with the count and size.
unsafe fn cleanup_ui(ui: &W2rUi) {
    let mut c = CLEANUP.lock().unwrap_or_else(|e| e.into_inner());
    match c.asking.take() {
        None => unsafe {
            if (ui.button)(ui.ctx, s("Clean up match logs...")) != 0 {
                let l = logs_lock();
                let open = l.game.as_ref().map(logs::Writer::path);
                let found = l.dir.as_deref().map(|d| logs::match_logs(d, open.as_deref()));
                drop(l);
                match found {
                    Some((files, bytes)) if !files.is_empty() => {
                        c.result.clear();
                        c.asking = Some((files, bytes));
                    }
                    _ => c.result = "No match logs to delete.".into(),
                }
            }
            if !c.result.is_empty() {
                (ui.label)(ui.ctx, s(&c.result));
            }
        },
        Some((files, bytes)) => unsafe {
            let ask = format!(
                "Delete {} match log file(s), {:.1} MB, in logs\\w2r-youtalk2much? This cannot be undone.",
                files.len(),
                bytes as f64 / (1024.0 * 1024.0)
            );
            (ui.label)(ui.ctx, s(&ask));
            let pressed = if ui.struct_size >= W2R_UI_BUTTON_ROW_SIZE {
                let labels = [s("Delete"), s("Cancel")];
                (ui.button_row)(ui.ctx, labels.as_ptr(), 2)
            } else if (ui.button)(ui.ctx, s("Delete")) != 0 {
                0
            } else if (ui.button)(ui.ctx, s("Cancel")) != 0 {
                1
            } else {
                -1
            };
            match pressed {
                0 => {
                    let gone = files.iter().filter(|f| std::fs::remove_file(f).is_ok()).count();
                    c.result = format!("Deleted {gone} of {} match log file(s).", files.len());
                }
                1 => c.result = "Nothing deleted.".into(),
                _ => c.asking = Some((files, bytes)),
            }
        },
    }
}

// ---------------------------------------------------------------------------------------------
// Game reads

fn unit_type(unit: usize) -> Option<u8> {
    if unit == 0 { None } else { read_u8(unit + UNIT_TYPE) }
}

fn is_building(unit_type: u8) -> bool {
    GAME.get()
        .and_then(|g| g.type_flags.get(usize::from(unit_type)).copied())
        .is_some_and(|f| f & FLAG_BUILDING != 0)
}

/// How long sound `id` lasts: its byte length over its buffer's bytes per second.
fn duration_ms(id: usize) -> u32 {
    let Some(game) = GAME.get() else { return 0 };
    if id >= SOUND_COUNT {
        return 0;
    }
    let entry = game.sound_table + id * SOUND_STRIDE;
    let Some(len) = read_u32(entry) else { return 0 };
    let rate = read_u32(entry + SOUND_BUFFER)
        .filter(|&b| b != 0)
        .and_then(|b| buffer_bytes_per_sec(b as usize))
        .unwrap_or(FALLBACK_BYTES_PER_SEC);
    model::duration_from(len, rate)
}

type GetFormatFn = unsafe extern "system" fn(*mut c_void, *mut u8, u32, *mut u32) -> i32;

/// `nAvgBytesPerSec` of the game's DirectSound buffer, asked through its own `GetFormat`. The
/// buffer, its vtable and the method pointer are all read fault-safely first.
fn buffer_bytes_per_sec(buffer: usize) -> Option<u32> {
    let vtable = read_u32(buffer)? as usize;
    let get_format = read_u32(vtable + VT_GET_FORMAT)? as usize;
    // The method must at least be readable code-ish memory in the process.
    read_u8(get_format)?;
    let mut fmt = [0u8; 40];
    let mut written = 0u32;
    let hr = unsafe {
        let f: GetFormatFn = core::mem::transmute(get_format);
        f(buffer as *mut c_void, fmt.as_mut_ptr(), fmt.len() as u32, &mut written)
    };
    if hr < 0 || written < 16 {
        return None;
    }
    let avg = u32::from_le_bytes([fmt[8], fmt[9], fmt[10], fmt[11]]);
    (avg != 0).then_some(avg)
}

type GetStatusFn = unsafe extern "system" fn(*mut c_void, *mut u32) -> i32;
type GetPositionFn = unsafe extern "system" fn(*mut c_void, *mut u32, *mut u32) -> i32;

/// The sound's DirectSound buffer: is it playing, and where. Debug log only.
fn sound_state(id: usize) -> Option<(bool, u32)> {
    let game = GAME.get()?;
    if id >= SOUND_COUNT {
        return None;
    }
    let buffer = read_u32(game.sound_table + id * SOUND_STRIDE + SOUND_BUFFER)? as usize;
    if buffer == 0 {
        return None;
    }
    let vtable = read_u32(buffer)? as usize;
    let get_status = read_u32(vtable + VT_GET_STATUS)? as usize;
    let get_position = read_u32(vtable + VT_GET_POSITION)? as usize;
    read_u8(get_status)?;
    read_u8(get_position)?;
    let (mut status, mut play, mut write) = (0u32, 0u32, 0u32);
    unsafe {
        let f: GetStatusFn = core::mem::transmute(get_status);
        if f(buffer as *mut c_void, &mut status) < 0 {
            return None;
        }
        let f: GetPositionFn = core::mem::transmute(get_position);
        if f(buffer as *mut c_void, &mut play, &mut write) < 0 {
            return None;
        }
    }
    Some((status & DSBSTATUS_PLAYING != 0, play))
}

/// Whether a play call really started the sound: playing afterwards, and either not playing
/// before or started again from the top. "?" when the buffer cannot be asked.
fn heard(before: Option<(bool, u32)>, after: Option<(bool, u32)>) -> &'static str {
    match (before, after) {
        (Some((was, at)), Some((now, pos))) => {
            if now && (!was || pos < at) { "yes" } else { "no" }
        }
        _ => "?",
    }
}

// ---------------------------------------------------------------------------------------------
// Detours

type EmitterFn = unsafe extern "C" fn(usize);
type PlayFn = unsafe extern "C" fn(usize, usize, usize, usize) -> usize;

fn group_from_note(note: u32) -> Option<Group> {
    GROUPS.get(((note >> 8) as usize).checked_sub(1)?).copied()
}

/// Runs the game's emitter with a note for the play hook; the routine itself always runs.
unsafe fn emit(orig: &AtomicUsize, emitter: Emitter, unit: usize) {
    let original = orig.load(Ordering::Acquire);
    if original == 0 {
        return;
    }
    let mut note = 0;
    if let Some(t) = unit_type(unit) {
        let group = model::group_for(emitter, is_building(t));
        // A repeat click on the same unit is the game's (its click counter and annoyed lines).
        let repeat = emitter == Emitter::Select && LAST_CLICK.swap(unit, Ordering::AcqRel) == unit;
        if !(repeat && group == Group::Units) {
            note = ((group as u32 + 1) << 8) | u32::from(t);
        }
    }
    let outer = NOTE.swap(note, Ordering::AcqRel);
    unsafe { core::mem::transmute::<usize, EmitterFn>(original)(unit) };
    NOTE.store(outer, Ordering::Release);
}

unsafe extern "C" fn ack_detour(unit: usize) {
    unsafe { emit(&ORIG_ACK, Emitter::Ack, unit) }
}
unsafe extern "C" fn select_detour(unit: usize) {
    unsafe { emit(&ORIG_SELECT, Emitter::Select, unit) }
}
unsafe extern "C" fn trained_detour(unit: usize) {
    unsafe { emit(&ORIG_TRAINED, Emitter::TrainedReady, unit) }
}
unsafe extern "C" fn unit_ready_detour(unit: usize) {
    unsafe { emit(&ORIG_UNIT_READY, Emitter::UnitReady, unit) }
}

/// The only place a line is skipped. The note is taken for the call, so a play routine that
/// calls the other one inside is decided once.
unsafe fn play(orig: &AtomicUsize, which: &str, a: usize, b: usize, c: usize, d: usize) -> usize {
    let original = orig.load(Ordering::Acquire);
    if original == 0 {
        return 0;
    }
    let call = |a, b, c, d| unsafe { core::mem::transmute::<usize, PlayFn>(original)(a, b, c, d) };
    let note = NOTE.swap(0, Ordering::AcqRel);
    let Some(group) = group_from_note(note) else {
        return call(a, b, c, d);
    };
    let unit_type = (note & 0xff) as u8;
    // The id is a 16-bit value; the upper half of the argument is whatever the caller left there.
    let id = a & 0xffff;
    let now = now_ms();
    let decision = with_pacer(|p| p.decide(group, unit_type, now));
    // Debug log only: ask the sound's buffer before and after, to log whether it was heard.
    let watch = DEBUG.load(Ordering::Acquire);
    let state = || if watch { sound_state(id) } else { None };
    let result = match decision {
        Decision::Skip { left_ms } => {
            voice_line(&format!(
                "{:<9} type {unit_type:>3}  sound {id:>3}  SKIPPED ({left_ms} ms left) [{which}]",
                group.log_name()
            ));
            0
        }
        Decision::Pass => {
            let before = state();
            let r = call(a, b, c, d);
            if watch {
                // Not paced (pacing or the group off): logged so another plugin's effect, or
                // the stock game, can be measured.
                let after = state();
                voice_line(&format!(
                    "{:<9} type {unit_type:>3}  sound {id:>3}  passed, {} ms, heard {} [{which}]",
                    group.log_name(),
                    duration_ms(id),
                    heard(before, after)
                ));
            }
            r
        }
        Decision::Play => {
            let before = state();
            let r = call(a, b, c, d);
            let after = state();
            let ms = duration_ms(id);
            with_pacer(|p| p.played(group, unit_type, ms, now));
            voice_line(&format!(
                "{:<9} type {unit_type:>3}  sound {id:>3}  played, {ms} ms, heard {} [{which}]",
                group.log_name(),
                heard(before, after)
            ));
            r
        }
    };
    NOTE.store(note, Ordering::Release);
    result
}

unsafe extern "C" fn near_detour(a: usize, b: usize, c: usize, d: usize) -> usize {
    unsafe { play(&ORIG_NEAR, "near", a, b, c, d) }
}
unsafe extern "C" fn far_detour(a: usize, b: usize, c: usize, d: usize) -> usize {
    unsafe { play(&ORIG_FAR, "far", a, b, c, d) }
}

// ---------------------------------------------------------------------------------------------
// Load

fn lookup(h: &W2rHost, name: &str) -> Option<W2rHandle> {
    let mut handle: W2rHandle = 0;
    let st = unsafe { (h.symbol_lookup)(h.token, s(name), &mut handle) };
    if st == W2R_OK {
        Some(handle)
    } else {
        log(W2R_LOG_ERROR, &format!("{name}: unknown symbol (status {st})"));
        None
    }
}

fn address(h: &W2rHost, symbol: W2rHandle) -> Option<usize> {
    let mut addr = 0usize;
    (unsafe { (h.symbol_address)(h.token, symbol, &mut addr) } == W2R_OK && addr != 0).then_some(addr)
}

fn find_game(h: &W2rHost) -> Option<Game> {
    let table = lookup(h, "SoundTable")?;
    let flags = lookup(h, "UnitTypeFlags")?;
    let sound_table = address(h, table)?;
    let mut type_flags = Vec::new();
    for t in 0..=0xffu32 {
        let mut v = 0u32;
        let st = unsafe { (h.symbol_read)(h.token, flags, t * 4, (&mut v as *mut u32).cast(), 4) };
        if st != W2R_OK {
            break;
        }
        type_flags.push(v);
    }
    if type_flags.is_empty() {
        log(W2R_LOG_ERROR, "UnitTypeFlags could not be read");
        return None;
    }
    Some(Game { sound_table, type_flags })
}

fn install(h: &W2rHost, name: &str, detour: *mut c_void, orig: &AtomicUsize) -> bool {
    let Some(target) = lookup(h, name) else { return false };
    let mut original: *mut c_void = core::ptr::null_mut();
    let mut hook: W2rHandle = 0;
    let st = unsafe { (h.hook_install)(h.token, target, detour, &mut original, &mut hook) };
    if st != W2R_OK {
        log(W2R_LOG_ERROR, &format!("{name}: hook_install returned {st}"));
        return false;
    }
    orig.store(original as usize, Ordering::Release);
    HOOKS.lock().unwrap_or_else(|e| e.into_inner()).push(hook);
    if let Some(addr) = address(h, target) {
        log(W2R_LOG_DEBUG, &format!("{name} hooked at {addr:#x}"));
    }
    true
}

fn remove_hooks() {
    let Some(h) = host() else { return };
    let hooks = core::mem::take(&mut *HOOKS.lock().unwrap_or_else(|e| e.into_inner()));
    for hook in hooks {
        unsafe { (h.hook_remove)(h.token, hook) };
    }
}

unsafe extern "C" fn on_load(host: *const W2rHost) -> W2rStatus {
    HOST.store(host.cast_mut(), Ordering::Release);
    let Some(h) = self::host() else { return W2R_E_STATE };
    let _ = now_ms();
    declare_settings(h);
    let settings = load_settings();
    with_pacer(|p| p.settings = settings);

    let Some(game) = find_game(h) else {
        log(W2R_LOG_ERROR, "game data not found; needs W2R Mod Loader core 2.0.0 or newer");
        return W2R_E_STATE;
    };
    let _ = GAME.set(game);

    // The play routines first, so no note is ever left without its hook.
    let hooks: [(&str, *mut c_void, &AtomicUsize); 6] = [
        ("SoundPlayNear", near_detour as *mut c_void, &ORIG_NEAR),
        ("SoundPlayFar", far_detour as *mut c_void, &ORIG_FAR),
        ("SoundAck", ack_detour as *mut c_void, &ORIG_ACK),
        ("SoundUnitD", select_detour as *mut c_void, &ORIG_SELECT),
        ("SoundTrainedReady", trained_detour as *mut c_void, &ORIG_TRAINED),
        ("SoundUnitReady", unit_ready_detour as *mut c_void, &ORIG_UNIT_READY),
    ];
    for (name, detour, orig) in hooks {
        if !install(h, name, detour, orig) {
            remove_hooks();
            log(W2R_LOG_ERROR, "voice pacing off: needs W2R Mod Loader core 2.0.0 or newer with hooks.raw approved");
            return W2R_E_STATE;
        }
    }
    unsafe {
        (h.subscribe)(h.token, W2R_EVT_MATCH_START);
        (h.subscribe)(h.token, W2R_EVT_MATCH_END);
        (h.subscribe)(h.token, W2R_EVT_SETTINGS_CHANGED);
    }
    start_launch();
    if get_i64(model::DEBUG_KEY, 0) != 0 {
        set_debug(true);
    }
    log(W2R_LOG_INFO, "voice pacing ready");
    W2R_OK
}

unsafe extern "C" fn on_event(event: *const W2rEvent) {
    let Some(event) = (unsafe { event.as_ref() }) else { return };
    match event.id {
        W2R_EVT_SETTINGS_CHANGED => {
            let settings = load_settings();
            with_pacer(|p| {
                p.settings = settings;
                p.reset();
            });
            debug_line("--- settings changed: all waits cleared ---");
        }
        W2R_EVT_MATCH_START => {
            with_pacer(Pacer::reset);
            LAST_CLICK.store(0, Ordering::Release);
            start_match_log();
            debug_line("--- match start: all waits cleared ---");
        }
        W2R_EVT_MATCH_END => end_match_log(),
        _ => {}
    }
}

unsafe extern "C" fn on_ui(ui: *const W2rUi) {
    let Some(ui) = (unsafe { ui.as_ref() }) else { return };
    unsafe {
        for line in INTRO {
            (ui.label)(ui.ctx, s(line));
        }
        let mut enabled = i32::from(with_pacer(|p| p.settings.enabled));
        if (ui.checkbox)(ui.ctx, s("Pace Unit Voices"), &mut enabled) != 0 {
            set_i64(model::ENABLED_KEY, i64::from(enabled != 0));
            with_pacer(|p| {
                p.settings.enabled = enabled != 0;
                p.reset();
            });
        }
        let mut debug = i32::from(DEBUG.load(Ordering::Acquire));
        if (ui.checkbox)(ui.ctx, s("Debug Log (logs\\w2r-youtalk2much\\)"), &mut debug) != 0 {
            set_i64(model::DEBUG_KEY, i64::from(debug != 0));
            set_debug(debug != 0);
        }
        cleanup_ui(ui);
        for line in CREDITS {
            (ui.label)(ui.ctx, s(line));
        }
    }
}

unsafe extern "C" fn on_unload() {
    remove_hooks();
    set_debug(false);
    HOST.store(core::ptr::null_mut(), Ordering::Release);
}

static TABLE: W2rPlugin = W2rPlugin {
    struct_size: W2R_PLUGIN_V1_SIZE,
    on_load: Some(on_load),
    on_event: Some(on_event),
    on_ui: Some(on_ui),
    on_unload: Some(on_unload),
};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn w2r_plugin_main(_host: *const W2rHost) -> *const W2rPlugin {
    &TABLE
}
