//! Silent Scope: Bone Eater's e-Amusement card by itself: a card configured in the GUI
//! (`WAL_KONAMI_CARD_PIN`, `WAL_KONAMI_CARD_AUTO` not `0`) is touched when the game waits for
//! one, and its passcode is entered on the game's screens (the cabinet's player aims at the
//! digits seen in the scope). The `card` control and the scope's keypad work as on the cabinet.

use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use wal_payload_common::log;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};

/// The passcode keypad's update (a vtable slot): the registration's and the login's screens.
const KEYPAD: usize = 0x158740;
const KEYPAD_SLOT: usize = 0x10ca728;
/// ARK's entry flow: waiting for a card (`arkEntryFlowGetCurrentScene`).
const EAPASS_WAIT: i32 = 1;
/// The touch, and each passcode, this long after their screen is ready.
const DELAY: Duration = Duration::from_millis(1000);

static ORIG_KEYPAD: AtomicUsize = AtomicUsize::new(0);
static SCENE: AtomicI32 = AtomicI32::new(-1);
/// When the card is to be touched.
static TOUCH_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// A login's typing: since when the keypad is empty, the passcodes typed.
struct Typing {
    empty: Option<Instant>,
    typed: u32,
}
static TYPING: Mutex<Typing> = Mutex::new(Typing { empty: None, typed: 0 });

/// The configured card's passcode, when it enters by itself.
fn pin() -> Option<&'static [u8]> {
    static PIN: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    PIN.get_or_init(|| {
        let pin = std::env::var("WAL_KONAMI_CARD_PIN").unwrap_or_default().trim().as_bytes().to_vec();
        (crate::icca::auto_insert() && pin.len() == 4 && pin.iter().all(u8::is_ascii_digit)).then_some(pin)
    })
    .as_deref()
}

/// Each copy of gamendd.dll.
pub(crate) fn install(game: usize) {
    let slot = (game + KEYPAD_SLOT) as *mut usize;
    if pin().is_none() || unsafe { slot.read() } != game + KEYPAD {
        return;
    }
    let mut old = 0;
    unsafe {
        VirtualProtect(slot as *const _, 8, PAGE_READWRITE, &mut old);
        ORIG_KEYPAD.store(game + KEYPAD, Ordering::Relaxed);
        slot.write(keypad as *const () as usize);
        VirtualProtect(slot as *const _, 8, old, &mut old);
    }
    log!("ndd: the configured card enters by itself");
}

/// Each frame: the card touched once at each wait for one.
pub(crate) fn frame() {
    if pin().is_none() {
        return;
    }
    type GetScene = unsafe extern "system" fn(i32, *mut i32) -> i32;
    static GET: OnceLock<Option<GetScene>> = OnceLock::new();
    let get = GET.get_or_init(|| unsafe {
        let ark = GetModuleHandleA(c"arkndd.dll".as_ptr() as *const u8);
        GetProcAddress(ark, c"arkEntryFlowGetCurrentScene".as_ptr() as *const u8).map(|f| std::mem::transmute(f))
    });
    let Some(get) = get else { return };
    let mut scene = -1;
    if unsafe { get(0, &mut scene) } != 0 {
        return;
    }
    let mut touch_at = TOUCH_AT.lock().unwrap();
    if SCENE.swap(scene, Ordering::Relaxed) != scene {
        log!("ndd: entry flow scene {scene}");
        *touch_at = (scene == EAPASS_WAIT).then(|| Instant::now() + DELAY);
        if scene == EAPASS_WAIT {
            *TYPING.lock().unwrap() = Typing { empty: None, typed: 0 };
        }
    }
    if touch_at.is_some_and(|t| Instant::now() >= t) {
        *touch_at = None;
        crate::icca::touch();
    }
}

/// The keypad's update: empty and in use (+8: 2, +0x454), the passcode as its text (+0x1f8, a
/// `std::string`: 4 characters are in place), changed (+0x409) and complete (+0x455). Once for a
/// login, twice for a registration (its confirmation); a refused one is left to the player.
unsafe extern "system" fn keypad(pad: usize) {
    let original: unsafe extern "system" fn(usize) = unsafe { std::mem::transmute(ORIG_KEYPAD.load(Ordering::Relaxed)) };
    unsafe { original(pad) };
    let Some(pin) = pin() else { return };
    let read = |at: usize| unsafe { ((pad + at) as *const u64).read() };
    let state = unsafe { ((pad + 8) as *const i32).read() };
    let length = unsafe { ((pad + 0x404) as *const i32).read() };
    let mut typing = TYPING.lock().unwrap();
    let in_use = state == 2 && unsafe { ((pad + 0x454) as *const u8).read() } != 0;
    if !in_use || length != 4 || read(0x208) != 0 || read(0x210) != 15 {
        typing.empty = None;
        return;
    }
    let ready = typing.empty.get_or_insert_with(Instant::now).elapsed() >= DELAY;
    if ready && typing.typed < 2 {
        typing.typed += 1;
        typing.empty = None;
        unsafe {
            let text = (pad + 0x1f8) as *mut u8;
            text.copy_from_nonoverlapping(pin.as_ptr(), 4);
            text.add(4).write(0);
            ((pad + 0x208) as *mut u64).write(4);
            ((pad + 0x409) as *mut u8).write(1);
            ((pad + 0x455) as *mut u8).write(1);
        }
        log!("ndd: the card's passcode entered");
    }
}
