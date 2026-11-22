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

use crate::model::{self, Decision, Emitter, GROUPS, Group, Pacer, Scope, Settings};

static HOST: AtomicPtr<W2rHost> = AtomicPtr::new(core::ptr::null_mut());
static PACER: Mutex<Option<Pacer>> = Mutex::new(None);
static EPOCH: OnceLock<Instant> = OnceLock::new();
/// The thread that ran `on_load`; host calls from a detour happen only on it.
static MAIN_THREAD: AtomicU32 = AtomicU32::new(0);

static DEBUG: AtomicBool = AtomicBool::new(false);
static DEBUG_FILE: AtomicU32 = AtomicU32::new(0);
const DEBUG_NAME: &str = "debug.log";
/// Older sessions, newest first; three are kept in all, counting the current one.
const DEBUG_OLDER: [&str; 2] = ["debug.1.log", "debug.2.log"];
const COPY_CHUNK: usize = 65_536;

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
    fn GetCurrentThreadId() -> u32;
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

fn on_main_thread() -> bool {
    unsafe { GetCurrentThreadId() == MAIN_THREAD.load(Ordering::Acquire) }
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
// Debug log (data\debug.log, three sessions kept)

fn copy_data(h: &W2rHost, from: &str, to: &str) {
    let mut src: W2rHandle = 0;
    if unsafe { (h.data_open)(h.token, s(from), W2R_FILE_READ, &mut src) } != W2R_OK {
        return;
    }
    let mut dst: W2rHandle = 0;
    if unsafe { (h.data_open)(h.token, s(to), W2R_FILE_WRITE, &mut dst) } == W2R_OK {
        let mut buf = vec![0u8; COPY_CHUNK];
        loop {
            let mut got = 0u32;
            let st = unsafe {
                (h.data_read)(h.token, src, buf.as_mut_ptr().cast(), COPY_CHUNK as u32, &mut got)
            };
            if st != W2R_OK || got == 0 {
                break;
            }
            if unsafe { (h.data_write)(h.token, dst, buf.as_ptr().cast(), got) } != W2R_OK {
                break;
            }
        }
        unsafe { (h.data_close)(h.token, dst) };
    }
    unsafe { (h.data_close)(h.token, src) };
}

fn set_debug(on: bool) {
    let Some(h) = host() else { return };
    let old = DEBUG_FILE.swap(0, Ordering::AcqRel);
    if old != 0 {
        unsafe { (h.data_close)(h.token, old) };
    }
    DEBUG.store(false, Ordering::Release);
    if !on {
        return;
    }
    copy_data(h, DEBUG_OLDER[0], DEBUG_OLDER[1]);
    copy_data(h, DEBUG_NAME, DEBUG_OLDER[0]);
    let mut file: W2rHandle = 0;
    if unsafe { (h.data_open)(h.token, s(DEBUG_NAME), W2R_FILE_WRITE, &mut file) } == W2R_OK {
        DEBUG_FILE.store(file, Ordering::Release);
        DEBUG.store(true, Ordering::Release);
        debug_line("debug log started (ms = time since the game loaded the plugin)");
    } else {
        log(W2R_LOG_WARN, "could not open data\\debug.log; debug log stays off");
    }
}

/// One line in the debug log; dropped off the main thread (host calls are main-thread only).
fn debug_line(text: &str) {
    if !DEBUG.load(Ordering::Acquire) || !on_main_thread() {
        return;
    }
    let (Some(h), file) = (host(), DEBUG_FILE.load(Ordering::Acquire)) else { return };
    if file == 0 {
        return;
    }
    let line = format!("{:>9} ms  {text}\r\n", now_ms());
    unsafe { (h.data_write)(h.token, file, line.as_ptr().cast(), line.len() as u32) };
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
    let result = match decision {
        Decision::Skip { left_ms } => {
            debug_line(&format!(
                "{:<9} type {unit_type:>3}  sound {id:>3}  SKIPPED ({left_ms} ms left) [{which}]",
                group.log_name()
            ));
            0
        }
        Decision::Pass => call(a, b, c, d),
        Decision::Play => {
            let r = call(a, b, c, d);
            let ms = duration_ms(id);
            with_pacer(|p| p.played(group, unit_type, ms, now));
            debug_line(&format!(
                "{:<9} type {unit_type:>3}  sound {id:>3}  played, {ms} ms [{which}]",
                group.log_name()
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
    MAIN_THREAD.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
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
        (h.subscribe)(h.token, W2R_EVT_SETTINGS_CHANGED);
    }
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
            debug_line("--- match start: all waits cleared ---");
        }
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
        if (ui.checkbox)(ui.ctx, s("Debug Log (plugins\\w2r-youtalk2much\\data\\debug.log)"), &mut debug) != 0 {
            set_i64(model::DEBUG_KEY, i64::from(debug != 0));
            set_debug(debug != 0);
        }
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
