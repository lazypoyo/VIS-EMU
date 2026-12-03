//! Minimal libretro frontend host for VIS-EMU.
//!
//! Loads a libretro core (a .dll/.so/.dylib), runs it on its own thread with
//! the *software* renderer, and exposes the latest video frame as RGBA bytes
//! plus a simple joypad-bitmask input. Audio is accepted and discarded for now.

use libloading::Library;
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- logging

static LOG: Mutex<Option<File>> = Mutex::new(None);

/// Start writing host log lines to `path` (truncates the file).
pub fn init_logging(path: &Path) {
    if let Ok(f) = OpenOptions::new().create(true).write(true).truncate(true).open(path) {
        if let Ok(mut g) = LOG.lock() {
            *g = Some(f);
        }
    }
}

pub fn log(msg: &str) {
    eprintln!("[host] {msg}");
    if let Ok(mut g) = LOG.lock() {
        if let Some(f) = g.as_mut() {
            let _ = writeln!(f, "{msg}");
        }
    }
}

// ------------------------------------------------------- libretro FFI bits

const ENV_SET_MESSAGE: c_uint = 6;
const ENV_GET_SYSTEM_DIRECTORY: c_uint = 9;
const ENV_SET_PIXEL_FORMAT: c_uint = 10;
const ENV_SET_INPUT_DESCRIPTORS: c_uint = 11;
const ENV_GET_VARIABLE: c_uint = 15;
const ENV_SET_VARIABLES: c_uint = 16;
const ENV_GET_VARIABLE_UPDATE: c_uint = 17;
const ENV_GET_SAVE_DIRECTORY: c_uint = 31;
const ENV_SET_CONTROLLER_INFO: c_uint = 35;
const ENV_SET_GEOMETRY: c_uint = 37;
const ENV_SET_SERIALIZATION_QUIRKS: c_uint = 44;
const ENV_GET_CORE_OPTIONS_VERSION: c_uint = 52;

const PIXEL_FORMAT_XRGB8888: c_int = 1;
const DEVICE_JOYPAD: c_uint = 1;
const JOYPAD_MASK_QUERY: c_uint = 256;
const HW_FRAME_BUFFER_VALID: usize = usize::MAX; // ((void*)-1)

#[repr(C)]
struct GameInfo {
    path: *const c_char,
    data: *const c_void,
    size: usize,
    meta: *const c_char,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Geometry {
    base_width: c_uint,
    base_height: c_uint,
    max_width: c_uint,
    max_height: c_uint,
    aspect_ratio: f32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Timing {
    fps: f64,
    sample_rate: f64,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct AvInfo {
    geometry: Geometry,
    timing: Timing,
}

#[repr(C)]
struct Variable {
    key: *const c_char,
    value: *const c_char,
}

#[repr(C)]
struct SystemInfo {
    library_name: *const c_char,
    library_version: *const c_char,
    valid_extensions: *const c_char,
    need_fullpath: bool,
    block_extract: bool,
}

type EnvFn = unsafe extern "C" fn(c_uint, *mut c_void) -> bool;
type VideoFn = unsafe extern "C" fn(*const c_void, c_uint, c_uint, usize);
type AudioSampleFn = unsafe extern "C" fn(i16, i16);
type AudioBatchFn = unsafe extern "C" fn(*const i16, usize) -> usize;
type InputPollFn = unsafe extern "C" fn();
type InputStateFn = unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint) -> i16;

struct CoreFns {
    set_environment: unsafe extern "C" fn(EnvFn),
    set_video_refresh: unsafe extern "C" fn(VideoFn),
    set_audio_sample: unsafe extern "C" fn(AudioSampleFn),
    set_audio_sample_batch: unsafe extern "C" fn(AudioBatchFn),
    set_input_poll: unsafe extern "C" fn(InputPollFn),
    set_input_state: unsafe extern "C" fn(InputStateFn),
    init: unsafe extern "C" fn(),
    deinit: unsafe extern "C" fn(),
    get_system_info: unsafe extern "C" fn(*mut SystemInfo),
    get_system_av_info: unsafe extern "C" fn(*mut AvInfo),
    load_game: unsafe extern "C" fn(*const GameInfo) -> bool,
    unload_game: unsafe extern "C" fn(),
    run: unsafe extern "C" fn(),
}

// ------------------------------------------------------------ shared state

struct Frame {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}

struct Shared {
    frame: Mutex<Frame>,
    seq: AtomicU32,
    input: AtomicU32,
    system_dir: CString,
    save_dir: CString,
}

static SHARED: OnceLock<Shared> = OnceLock::new();

fn shared() -> Option<&'static Shared> {
    SHARED.get()
}

/// Set the held joypad buttons. Bit N = RETRO_DEVICE_ID_JOYPAD_* id N
/// (0=B 1=Y 2=Select 3=Start 4=Up 5=Down 6=Left 7=Right 8=A 9=X 10=L 11=R).
pub fn set_input(mask: u32) {
    if let Some(s) = shared() {
        s.input.store(mask, Ordering::Relaxed);
    }
}

/// Latest video frame as `(seq, width, height, RGBA bytes)`, or `None` if
/// nothing newer than `last_seq` has been drawn yet.
pub fn latest_frame(last_seq: u32) -> Option<(u32, u32, u32, Vec<u8>)> {
    let s = shared()?;
    let seq = s.seq.load(Ordering::Acquire);
    if seq == last_seq || seq == 0 {
        return None;
    }
    let f = s.frame.lock().ok()?;
    if f.w == 0 || f.h == 0 {
        return None;
    }
    Some((seq, f.w, f.h, f.rgba.clone()))
}

/// File name of the core library for this OS.
pub fn core_file_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "azahar_libretro.dll"
    } else if cfg!(target_os = "macos") {
        "azahar_libretro.dylib"
    } else {
        "azahar_libretro.so"
    }
}

// --------------------------------------------------------------- callbacks

unsafe extern "C" fn env_cb(cmd: c_uint, data: *mut c_void) -> bool {
    let Some(s) = shared() else { return false };
    match cmd {
        ENV_GET_SYSTEM_DIRECTORY => {
            *(data as *mut *const c_char) = s.system_dir.as_ptr();
            true
        }
        ENV_GET_SAVE_DIRECTORY => {
            *(data as *mut *const c_char) = s.save_dir.as_ptr();
            true
        }
        ENV_SET_PIXEL_FORMAT => *(data as *const c_int) == PIXEL_FORMAT_XRGB8888,
        ENV_GET_VARIABLE => {
            let v = &mut *(data as *mut Variable);
            v.value = std::ptr::null();
            if !v.key.is_null() {
                let key = CStr::from_ptr(v.key).to_string_lossy();
                if key.contains("graphics_api") {
                    // No GPU context in this frontend yet: use the software renderer.
                    v.value = b"Software\0".as_ptr() as *const c_char;
                    return true;
                }
            }
            false
        }
        ENV_GET_VARIABLE_UPDATE => {
            *(data as *mut bool) = false;
            true
        }
        ENV_GET_CORE_OPTIONS_VERSION => {
            *(data as *mut c_uint) = 0;
            true
        }
        ENV_SET_VARIABLES
        | ENV_SET_SERIALIZATION_QUIRKS
        | ENV_SET_CONTROLLER_INFO
        | ENV_SET_INPUT_DESCRIPTORS
        | ENV_SET_GEOMETRY
        | ENV_SET_MESSAGE => true,
        // Everything else (hardware rendering, log interface, ...) is unsupported.
        _ => false,
    }
}

unsafe extern "C" fn video_cb(data: *const c_void, w: c_uint, h: c_uint, pitch: usize) {
    if data.is_null() || data as usize == HW_FRAME_BUFFER_VALID || w == 0 || h == 0 {
        return;
    }
    let Some(s) = shared() else { return };
    let (w, h) = (w as usize, h as usize);
    let Ok(mut f) = s.frame.lock() else { return };
    f.w = w as u32;
    f.h = h as u32;
    f.rgba.resize(w * h * 4, 255);
    for y in 0..h {
        // XRGB8888 little-endian in memory = B, G, R, X
        let src = std::slice::from_raw_parts((data as *const u8).add(y * pitch), w * 4);
        let dst = &mut f.rgba[y * w * 4..(y + 1) * w * 4];
        for (s4, d4) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            d4[0] = s4[2];
            d4[1] = s4[1];
            d4[2] = s4[0];
            d4[3] = 255;
        }
    }
    drop(f);
    s.seq.fetch_add(1, Ordering::Release);
}

unsafe extern "C" fn audio_sample_cb(_l: i16, _r: i16) {}

unsafe extern "C" fn audio_batch_cb(_data: *const i16, frames: usize) -> usize {
    frames // audio is discarded for now
}

unsafe extern "C" fn input_poll_cb() {}

unsafe extern "C" fn input_state_cb(port: c_uint, device: c_uint, _index: c_uint, id: c_uint) -> i16 {
    if port != 0 || device != DEVICE_JOYPAD {
        return 0;
    }
    let Some(s) = shared() else { return 0 };
    let mask = s.input.load(Ordering::Relaxed);
    if id == JOYPAD_MASK_QUERY {
        mask as u16 as i16
    } else if id < 16 {
        ((mask >> id) & 1) as i16
    } else {
        0
    }
}

// ----------------------------------------------------------------- session

/// A running emulation session. Dropping it stops the emulation thread.
pub struct Session {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    pub core_name: String,
    pub fps: f64,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

macro_rules! sym {
    ($lib:expr, $name:literal, $ty:ty) => {{
        let s: libloading::Symbol<$ty> = $lib
            .get(concat!($name, "\0").as_bytes())
            .map_err(|e| format!("core is missing `{}`: {e}", $name))?;
        *s
    }};
}

unsafe fn load_core(core_path: &Path) -> Result<(Library, CoreFns), String> {
    let lib = Library::new(core_path).map_err(|e| format!("could not load core: {e}"))?;
    let fns = CoreFns {
        set_environment: sym!(lib, "retro_set_environment", unsafe extern "C" fn(EnvFn)),
        set_video_refresh: sym!(lib, "retro_set_video_refresh", unsafe extern "C" fn(VideoFn)),
        set_audio_sample: sym!(lib, "retro_set_audio_sample", unsafe extern "C" fn(AudioSampleFn)),
        set_audio_sample_batch: sym!(
            lib,
            "retro_set_audio_sample_batch",
            unsafe extern "C" fn(AudioBatchFn)
        ),
        set_input_poll: sym!(lib, "retro_set_input_poll", unsafe extern "C" fn(InputPollFn)),
        set_input_state: sym!(lib, "retro_set_input_state", unsafe extern "C" fn(InputStateFn)),
        init: sym!(lib, "retro_init", unsafe extern "C" fn()),
        deinit: sym!(lib, "retro_deinit", unsafe extern "C" fn()),
        get_system_info: sym!(lib, "retro_get_system_info", unsafe extern "C" fn(*mut SystemInfo)),
        get_system_av_info: sym!(
            lib,
            "retro_get_system_av_info",
            unsafe extern "C" fn(*mut AvInfo)
        ),
        load_game: sym!(lib, "retro_load_game", unsafe extern "C" fn(*const GameInfo) -> bool),
        unload_game: sym!(lib, "retro_unload_game", unsafe extern "C" fn()),
        run: sym!(lib, "retro_run", unsafe extern "C" fn()),
    };
    Ok((lib, fns))
}

/// Load `core_path`, load the homebrew/content at `content`, and start running it.
/// `data_dir` holds the core's system and save folders (created if missing).
pub fn start(core_path: &Path, content: &Path, data_dir: &Path) -> Result<Session, String> {
    let system_dir = data_dir.join("system");
    let save_dir = data_dir.join("save");
    fs::create_dir_all(&system_dir).map_err(|e| format!("cannot create {}: {e}", system_dir.display()))?;
    fs::create_dir_all(&save_dir).map_err(|e| format!("cannot create {}: {e}", save_dir.display()))?;

    let to_cstring = |p: &Path| {
        CString::new(p.to_string_lossy().as_bytes()).map_err(|_| "path contains a NUL byte".to_string())
    };
    SHARED.get_or_init(|| Shared {
        frame: Mutex::new(Frame { w: 0, h: 0, rgba: Vec::new() }),
        seq: AtomicU32::new(0),
        input: AtomicU32::new(0),
        system_dir: to_cstring(&system_dir).unwrap_or_default(),
        save_dir: to_cstring(&save_dir).unwrap_or_default(),
    });

    let content_c = to_cstring(content)?;
    let core_path = core_path.to_path_buf();
    let content_display = content.display().to_string();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let (tx, rx) = mpsc::channel::<Result<(String, f64), String>>();

    let handle = thread::Builder::new()
        .name("libretro-core".into())
        .spawn(move || unsafe {
            // Load + init + load game all happen on this thread.
            let (lib, core) = match load_core(&core_path) {
                Ok(v) => v,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    return;
                }
            };
            (core.set_environment)(env_cb);
            (core.init)();
            (core.set_video_refresh)(video_cb);
            (core.set_audio_sample)(audio_sample_cb);
            (core.set_audio_sample_batch)(audio_batch_cb);
            (core.set_input_poll)(input_poll_cb);
            (core.set_input_state)(input_state_cb);

            let mut sys = SystemInfo {
                library_name: std::ptr::null(),
                library_version: std::ptr::null(),
                valid_extensions: std::ptr::null(),
                need_fullpath: false,
                block_extract: false,
            };
            (core.get_system_info)(&mut sys);
            let name = if sys.library_name.is_null() {
                "unknown core".to_string()
            } else {
                let n = CStr::from_ptr(sys.library_name).to_string_lossy();
                let v = if sys.library_version.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(sys.library_version).to_string_lossy().into_owned()
                };
                format!("{n} {v}").trim().to_string()
            };
            log(&format!("core: {name}"));
            log(&format!("loading content: {content_display}"));

            let info = GameInfo {
                path: content_c.as_ptr(),
                data: std::ptr::null(),
                size: 0,
                meta: std::ptr::null(),
            };
            if !(core.load_game)(&info) {
                let _ = tx.send(Err("the core refused to load that file (is it a decrypted .3dsx / .cxi / .cci you own?)".into()));
                std::mem::forget(lib);
                return;
            }
            let mut av = AvInfo::default();
            (core.get_system_av_info)(&mut av);
            let fps = if av.timing.fps >= 1.0 { av.timing.fps } else { 60.0 };
            log(&format!(
                "av: {}x{} @ {:.2} fps",
                av.geometry.base_width, av.geometry.base_height, fps
            ));
            let _ = tx.send(Ok((name, fps)));

            let frame_time = Duration::from_secs_f64(1.0 / fps);
            let mut next = Instant::now();
            while !stop_thread.load(Ordering::Relaxed) {
                (core.run)();
                next += frame_time;
                let now = Instant::now();
                if next > now {
                    thread::sleep(next - now);
                } else if now - next > Duration::from_millis(100) {
                    next = now; // fell behind; don't try to catch up
                }
            }
            log("stopping emulation");
            (core.unload_game)();
            (core.deinit)();
            // Never unload the core library: cores keep global state and
            // helper threads that can crash on FreeLibrary/dlclose.
            std::mem::forget(lib);
        })
        .map_err(|e| format!("could not start emulation thread: {e}"))?;

    match rx.recv() {
        Ok(Ok((core_name, fps))) => Ok(Session { stop, handle: Some(handle), core_name, fps }),
        Ok(Err(e)) => {
            let _ = handle.join();
            Err(e)
        }
        Err(_) => Err("the emulation thread died while loading (the core may have crashed)".into()),
    }
}
