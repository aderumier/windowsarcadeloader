//! Capcom's backup board library (`backupca.dll`, `WAL_TYPEX_ZEND_BACKUP`): Mario Party Fushigi
//! no Challenge World's center PC.
//!
//! `backupca.dll` drives the board (`zendctl.dll`, `\\.\BACKUP-CA2x`): its SRAM in 32-bit words
//! (`BKUP_ZEN::zenMemRead32 / zenMemWrite32(value, index)`), a watchdog (`BKUP_WDT`), the DIP
//! switches. Without the driver the program never gets past its start. The executable's imports
//! are answered here: the SRAM kept in `zend-sram.bin` of the game's data folder, written through
//! on every write; the watchdog does nothing; the DIP switches are `WAL_TYPEX_ZEND_DIPSW` (hex,
//! default 0).
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::Mutex;

use wal_payload_common::{drive, iat, log};

type P = *mut std::ffi::c_void;

/// Words of SRAM kept (1 MB, the board's 1752F part is smaller).
const WORDS: usize = 256 * 1024;

struct Sram {
    data: Vec<u32>,
    file: Option<File>,
}

static SRAM: Mutex<Option<Sram>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Sram) -> R) -> R {
    let mut guard = SRAM.lock().unwrap();
    let sram = guard.get_or_insert_with(|| {
        let path = format!("{}\\zend-sram.bin", drive::data_dir());
        let mut data = vec![0u32; WORDS];
        let file = File::options().read(true).write(true).create(true).truncate(false).open(&path);
        let file = match file {
            Ok(mut f) => {
                let mut old = Vec::new();
                let _ = f.read_to_end(&mut old);
                for (w, b) in data.iter_mut().zip(old.chunks_exact(4)) {
                    *w = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                }
                if old.len() != WORDS * 4 {
                    let bytes: Vec<u8> = data.iter().flat_map(|w| w.to_le_bytes()).collect();
                    let _ = f.seek(SeekFrom::Start(0)).and_then(|_| f.write_all(&bytes)).and_then(|_| f.set_len(bytes.len() as u64));
                }
                Some(f)
            }
            Err(e) => {
                log!("zend: cannot open {path}: {e} (not kept)");
                None
            }
        };
        log!("zend: backup SRAM in {path}");
        Sram { data, file }
    });
    f(sram)
}

unsafe extern "thiscall" fn bkup_new(this: P) -> P {
    this
}
unsafe extern "thiscall" fn bkup_delete(_this: P) {}
unsafe extern "thiscall" fn get_ver(_this: P) -> *const u8 {
    c"1.00".as_ptr() as *const u8
}
unsafe extern "thiscall" fn get_dipsw(_this: P) -> u32 {
    std::env::var("WAL_TYPEX_ZEND_DIPSW").ok().and_then(|v| u32::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok()).unwrap_or(0)
}
unsafe extern "thiscall" fn set_mode(_this: P, _mode: i32) -> bool {
    true
}
unsafe extern "thiscall" fn wdt_status(_this: P) -> i32 {
    0
}
unsafe extern "thiscall" fn wdt_ok(_this: P) -> bool {
    true
}
unsafe extern "C" fn device_ok() -> bool {
    true
}

unsafe extern "C" fn mem_read32(value: *mut u32, index: i32) -> bool {
    let Some(i) = usize::try_from(index).ok().filter(|i| *i < WORDS) else { return false };
    let v = with(|s| s.data[i]);
    if !value.is_null() {
        unsafe { *value = v };
    }
    true
}

unsafe extern "C" fn mem_write32(value: u32, index: i32) -> bool {
    let Some(i) = usize::try_from(index).ok().filter(|i| *i < WORDS) else { return false };
    with(|s| {
        if s.data[i] == value {
            return;
        }
        s.data[i] = value;
        if let Some(f) = s.file.as_mut()
            && let Err(e) = f.seek(SeekFrom::Start(i as u64 * 4)).and_then(|_| f.write_all(&value.to_le_bytes()))
        {
            log!("zend: write failed: {e}");
            s.file = None;
        }
    });
    true
}

pub(crate) fn init() {
    if std::env::var("WAL_TYPEX_ZEND_BACKUP").map_or(true, |v| v.trim() == "0") {
        return;
    }
    let hooks: [(&str, usize); 12] = [
        ("??0BKUP@Backupca@@QAE@XZ", bkup_new as *const () as usize),
        ("??1BKUP@Backupca@@QAE@XZ", bkup_delete as *const () as usize),
        ("?get_Ver@BKUP@Backupca@@QAEPADXZ", get_ver as *const () as usize),
        ("?get_dipsw@BKUP@Backupca@@QAEIXZ", get_dipsw as *const () as usize),
        ("?SetSyncMode@BKUP_MEM@Backupca@@QAE_NH@Z", set_mode as *const () as usize),
        ("?SetSaveMode@BKUP_MEM@Backupca@@QAE_NH@Z", set_mode as *const () as usize),
        ("?status_read@BKUP_WDT@Backupca@@QAEHXZ", wdt_status as *const () as usize),
        ("?clr@BKUP_WDT@Backupca@@QAE_NXZ", wdt_ok as *const () as usize),
        ("?stop@BKUP_WDT@Backupca@@QAE_NXZ", wdt_ok as *const () as usize),
        ("?getDeviceOK@BKUP_ZEN@Backupca@@SA_NXZ", device_ok as *const () as usize),
        ("?zenMemRead32@BKUP_ZEN@Backupca@@SA_NPAKH@Z", mem_read32 as *const () as usize),
        ("?zenMemWrite32@BKUP_ZEN@Backupca@@SA_NKH@Z", mem_write32 as *const () as usize),
    ];
    let mut n = 0;
    for (name, f) in hooks {
        if unsafe { iat::hook("backupca.dll", name, f) }.is_some() {
            n += 1;
        }
    }
    log!("zend: backup board emulated ({n} imports)");
}
