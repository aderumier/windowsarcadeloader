//! `WAL_GL_MAX_FPS=<n>` (60 in the launcher's defaults, `0`: no limit): OpenGL buffer swaps
//! paced to `n` per second, native Windows only.
//!
//! Arcade games are timed by their frames: without vsync (a high refresh rate screen, vsync
//! turned off in the graphics driver) they ran too fast (issue #21: Aliens Extermination). The
//! swaps of the game and its directory's DLLs (`gdi32!SwapBuffers`, `opengl32!wglSwapBuffers`)
//! and the `wglSwapBuffers` a renderer takes from `GetProcAddress` wait until one frame period
//! after the previous swap of the same DC (sleep, then spin the last 2 ms; a late frame starts
//! the next period from now). Nothing under Wine: vsync paces the games there (Direct3D 9/8:
//! `WAL_D3D9_MAX_FPS`, DXGI: `WAL_DXGI_MAX_FPS`). `WAL_GL_TRACE=1`: the swaps per second logged
//! every 10 s.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::log;

static PERIOD: Mutex<Option<Duration>> = Mutex::new(None);
/// The next swap's time per DC (a game drawing two windows each frame not slowed to half).
static NEXT: Mutex<Vec<(usize, Instant)>> = Mutex::new(Vec::new());
static ORIG_GDI_SWAP: AtomicUsize = AtomicUsize::new(0);
static ORIG_WGL_SWAP: AtomicUsize = AtomicUsize::new(0);
static ORIG_GET_PROC: AtomicUsize = AtomicUsize::new(0);
/// The `wglSwapBuffers` `GetProcAddress` gave before [`proc_swap`] replaced it.
static ORIG_PROC_SWAP: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// In a paced swap: a hooked swap calling another one paced once.
    static SWAPPING: Cell<bool> = const { Cell::new(false) };
}

fn parse(value: &str) -> Option<Duration> {
    value.trim().parse::<f64>().ok().filter(|f| f.is_finite() && *f > 0.0).map(|f| Duration::from_secs_f64(1.0 / f))
}

pub fn init() {
    if crate::registry::under_wine() {
        return;
    }
    let Some(period) = std::env::var("WAL_GL_MAX_FPS").ok().and_then(|v| parse(&v)) else { return };
    *PERIOD.lock().unwrap() = Some(period);
    crate::late_hooks::hook("gdi32.dll", "SwapBuffers", gdi_swap as *const () as usize, &ORIG_GDI_SWAP);
    crate::late_hooks::hook("opengl32.dll", "wglSwapBuffers", wgl_swap as *const () as usize, &ORIG_WGL_SWAP);
    crate::late_hooks::hook("kernel32.dll", "GetProcAddress", get_proc_address as *const () as usize, &ORIG_GET_PROC);
    log!("gl fps: OpenGL swaps at most {:.1} per second", 1.0 / period.as_secs_f64());
}

/// The next swap after one at `now` that waited for `deadline`.
fn next_deadline(deadline: Option<Instant>, now: Instant, period: Duration) -> Instant {
    match deadline {
        Some(deadline) if now < deadline + period => deadline + period,
        _ => now + period,
    }
}

fn wait(key: usize, period: Duration) {
    let deadline = NEXT.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| *k == key).map(|&(_, t)| t);
    if let Some(deadline) = deadline {
        let now = Instant::now();
        if deadline > now {
            let left = deadline - now;
            if left > Duration::from_millis(2) {
                std::thread::sleep(left - Duration::from_millis(2));
            }
            while Instant::now() < deadline {
                std::hint::spin_loop();
            }
        }
    }
    let next = next_deadline(deadline, Instant::now(), period);
    let mut all = NEXT.lock().unwrap_or_else(|e| e.into_inner());
    match all.iter_mut().find(|(k, _)| *k == key) {
        Some(entry) => entry.1 = next,
        None => {
            // DCs come and go: the list kept short
            if all.len() >= 16 {
                all.remove(0);
            }
            all.push((key, next));
        }
    }
}

/// Paces the swap, then calls the original (`orig`).
fn swap(hdc: *mut c_void, orig: &AtomicUsize) -> i32 {
    let f: unsafe extern "system" fn(*mut c_void) -> i32 = unsafe { std::mem::transmute(orig.load(Ordering::Relaxed)) };
    if SWAPPING.with(|s| s.replace(true)) {
        return unsafe { f(hdc) };
    }
    if let Some(period) = *PERIOD.lock().unwrap_or_else(|e| e.into_inner()) {
        wait(hdc as usize, period);
    }
    let ok = unsafe { f(hdc) };
    SWAPPING.with(|s| s.set(false));
    count();
    ok
}

/// `WAL_GL_TRACE=1`: the swaps per second in the log, every 10 s.
fn count() {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var("WAL_GL_TRACE").is_ok_and(|v| v.trim() == "1")) {
        return;
    }
    static STATE: Mutex<Option<(Instant, u32)>> = Mutex::new(None);
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let (since, n) = state.get_or_insert_with(|| (Instant::now(), 0));
    *n += 1;
    let secs = since.elapsed().as_secs_f64();
    if secs >= 10.0 {
        log!("gl fps: {:.1} swaps/s", *n as f64 / secs);
        *state = None;
    }
}

unsafe extern "system" fn gdi_swap(hdc: *mut c_void) -> i32 {
    swap(hdc, &ORIG_GDI_SWAP)
}

unsafe extern "system" fn wgl_swap(hdc: *mut c_void) -> i32 {
    swap(hdc, &ORIG_WGL_SWAP)
}

unsafe extern "system" fn proc_swap(hdc: *mut c_void) -> i32 {
    swap(hdc, &ORIG_PROC_SWAP)
}

unsafe extern "system" fn get_proc_address(module: *mut c_void, name: *const u8) -> usize {
    let orig: unsafe extern "system" fn(*mut c_void, *const u8) -> usize = unsafe { std::mem::transmute(ORIG_GET_PROC.load(Ordering::Relaxed)) };
    let f = unsafe { orig(module, name) };
    // by name (not an ordinal); our own hook never kept as the original
    if f != 0 && f != proc_swap as *const () as usize && name as usize > 0xffff && unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes() == b"wglSwapBuffers" {
        ORIG_PROC_SWAP.store(f, Ordering::Relaxed);
        return proc_swap as *const () as usize;
    }
    f
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    #[test]
    fn values() {
        assert_eq!(super::parse("60"), Some(Duration::from_secs_f64(1.0 / 60.0)));
        assert_eq!(super::parse("0"), None);
        assert_eq!(super::parse("off"), None);
    }

    #[test]
    fn on_time_frames_keep_the_grid_late_ones_restart_it() {
        let t = Instant::now();
        let p = Duration::from_millis(16);
        assert_eq!(super::next_deadline(None, t, p), t + p);
        assert_eq!(super::next_deadline(Some(t), t + Duration::from_millis(1), p), t + p);
        let late = t + Duration::from_millis(40);
        assert_eq!(super::next_deadline(Some(t), late, p), late + p);
    }
}
