//! The system's backup amdaemon keeps on the AMFS drive (`E:\sysfile.dat`, 0x6000 bytes): the
//! payload sets its DIP switches and free play there before amdaemon reads it (segatools'
//! `platform/system.c`, public domain).
//!
//! A new install has none: amdaemon's start that writes it sets up no Aime reader (COM4 never
//! opened), CHUNITHM NEW!! stopped 40 s into its first boot (`amdaemon::Aime::getUnit`:
//! "`unitIndex` is out of range", the game's assert log); an empty file (zeros under their sums)
//! was ERROR 0032 (main board). As a cabinet restarting after its first initialization: the
//! payload first runs amdaemon once more (`wal-loader`, `WAL_ALLS_PRERUN=1`), which ends itself
//! once its `sysfile.dat` is written, then goes on with the file there.
//!
//! 512-byte blocks, each a CRC-32 of its bytes 4..512 first: the credit block at 0x0000 (copy at
//! 0x3000; free play at +10), the DIP switch block at 0x2800 (copy at 0x5800; the switches
//! at +8, bit 0 = DIP 1).
//!
//! amdaemon writes its configuration's credit settings over the backup's at start (a game's
//! `config_common.json` with `"credit": {"config": {"freeplay": false}}`: O.N.G.E.K.I.'s free play
//! undone): the free play setting is also written into the profile's `config_wal.json` (the
//! configuration file named so on amdaemon's command line, read last).

use wal_payload_common::log;

const PATH: &str = "E:\\sysfile.dat";
const SIZE: usize = 0x6000;
const BLOCK: usize = 512;

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// A backup amdaemon has written: its full size, the credit block and its copy summed (not the
/// zeros of a file only made yet).
fn filled(file: &[u8]) -> bool {
    file.len() == SIZE
        && [0x0000, 0x3000].iter().all(|&at| {
            let block = &file[at..at + BLOCK];
            block[..4] != [0; 4] && u32::from_le_bytes(block[..4].try_into().unwrap()) == crc32(&block[4..])
        })
}

/// Sets the byte at `offset` of the block at `at` and its copy at `copy`, their sums updated.
fn set(file: &mut [u8], at: usize, copy: usize, offset: usize, value: u8) {
    let block = &mut file[at..at + BLOCK];
    block[offset] = value;
    let sum = crc32(&block[4..]);
    block[..4].copy_from_slice(&sum.to_le_bytes());
    let block = file[at..at + BLOCK].to_vec();
    file[copy..copy + BLOCK].copy_from_slice(&block);
}

/// The free play setting in the profile's `config_wal.json` (amdaemon's configuration read
/// last): its `credit.config.freeplay`.
fn config_free_play(free_play: bool) {
    use wal_payload_common::json::Json;
    let Some(path) = std::env::args().find(|a| a.to_ascii_lowercase().ends_with("config_wal.json")) else { return };
    let Some(mut doc) = std::fs::read_to_string(&path).ok().and_then(|t| Json::parse(&t)).filter(|d| matches!(d, Json::Obj(_))) else {
        log!("alls: {path}: unreadable, its free play unchanged");
        return;
    };
    let mut credit = doc.get("credit").cloned().unwrap_or(Json::obj());
    let mut config = credit.get("config").cloned().unwrap_or(Json::obj());
    if config.get("freeplay") == Some(&Json::Bool(free_play)) {
        return;
    }
    config.set("freeplay", free_play);
    credit.set("config", config);
    doc.set("credit", credit);
    match std::fs::write(&path, doc.to_string()) {
        Ok(()) => log!("alls: {path}: free play {free_play}"),
        Err(e) => log!("alls: {path}: {e}"),
    }
}

/// This amdaemon is the first start's run (`WAL_ALLS_PRERUN=1`): it ends once its backup is
/// written (both copies: the whole file, then a second).
pub(crate) fn prerun() -> bool {
    if std::env::var("WAL_ALLS_PRERUN").is_err() {
        return false;
    }
    log!("alls: amdaemon's first start: it ends once {PATH} is written");
    std::thread::spawn(|| {
        // its blocks filled and the file unchanged for 2 s (amdaemon makes the file at its full
        // size first: ended then, native Windows' slower amdaemon left zeros, ERROR 0032)
        let mut last: Option<Vec<u8>> = None;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let now = std::fs::read(PATH).ok();
            if settled(last.as_deref(), now.as_deref()) {
                break;
            }
            last = now;
        }
        log!("alls: {PATH} written, amdaemon's first start ends");
        // terminated, not ExitProcess: under Wine amdaemon's other threads stayed in their waits
        // and the process never ended (the parent's 60 s timeout, the game started meanwhile
        // without its amdaemon: error 4102 in Chrono Regalia, O.N.G.E.K.I., Initial D THE ARCADE)
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    });
    true
}

/// The backup written: filled (`filled`) and the same as one second before.
fn settled(last: Option<&[u8]>, now: Option<&[u8]>) -> bool {
    now.is_some_and(filled) && now == last
}

/// The loaders that can start amdaemon again, most likely first: the launcher installs them
/// beside the game and its payload, not always amdaemon's folder (Initial D THE ARCADE: amdaemon
/// in AMDaemon, the game in WindowsNoEditor\...\Win64: the first start never ran, error 0032).
/// In each folder this architecture's loader under its own name first (wal-loader64.exe beside a
/// 32-bit game: CHUNITHM NEW!!).
fn loader_candidates(exe: &std::path::Path, payload: &std::path::Path, is64: bool) -> Vec<std::path::PathBuf> {
    let own = if is64 { "wal-loader64.exe" } else { "wal-loader32.exe" };
    let mut dirs = Vec::new();
    for dir in [payload.parent(), exe.parent()].into_iter().flatten() {
        if !dirs.iter().any(|d: &&std::path::Path| d.as_os_str().eq_ignore_ascii_case(dir.as_os_str())) {
            dirs.push(dir);
        }
    }
    dirs.iter().flat_map(|d| [d.join(own), d.join("wal-loader.exe")]).collect()
}

/// A new install: amdaemon run once before (the same command line, through `wal-loader` with
/// this payload), until it wrote its backup (60 s at most).
fn first_start() {
    let exe = std::env::current_exe().unwrap_or_default();
    let payload = crate::daemon::module_path();
    let candidates = loader_candidates(&exe, std::path::Path::new(&payload), cfg!(target_pointer_width = "64"));
    let loader = candidates.iter().find(|p| p.exists()).unwrap_or(&candidates[candidates.len() - 1]).clone();
    log!("alls: no {PATH} (a new install): amdaemon's first start run before");
    let child = std::process::Command::new(&loader).arg(&payload).arg(&exe).args(std::env::args().skip(1)).env("WAL_ALLS_PRERUN", "1").stderr(std::process::Stdio::piped()).spawn();
    log!("alls: {} {payload} {} {:?}", loader.display(), exe.display(), std::env::args().skip(1).collect::<Vec<_>>());
    let mut child = match child {
        Ok(child) => child,
        Err(e) => {
            log!("alls: {}: {e}", loader.display());
            return;
        }
    };
    // its process and the amdaemon it starts in one job: ended together (the loader alone ended,
    // its amdaemon kept the system's ports and the real start failed: crossbeats' exit code 1)
    let job = unsafe { windows_sys::Win32::System::JobObjects::CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if !job.is_null() {
        use std::os::windows::io::AsRawHandle;
        unsafe { windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(job, child.as_raw_handle() as _) };
    }
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut e, &mut err);
                }
                if !err.trim().is_empty() {
                    log!("alls: wal-loader: {}", err.trim());
                }
                log!("alls: amdaemon's first start done ({status}, {:.1} s), {PATH} {}", start.elapsed().as_secs_f32(), if std::fs::metadata(PATH).is_ok() { "written" } else { "missing" });
                return;
            }
            Ok(None) if start.elapsed().as_secs() < 60 => std::thread::sleep(std::time::Duration::from_millis(250)),
            _ => {
                log!("alls: amdaemon's first start still running after 60 s: ended");
                if job.is_null() || unsafe { windows_sys::Win32::System::JobObjects::TerminateJobObject(job, 1) } == 0 {
                    let _ = child.kill();
                }
                let _ = child.wait();
                // its ports free before this amdaemon opens them
                std::thread::sleep(std::time::Duration::from_secs(1));
                return;
            }
        }
    }
}

/// amdaemon's first start before this one: a new install (no backup yet) of an ALLS cabinet.
/// Not on a Nu cabinet (`WAL_ALLS_JVS=1`): its amLib keeps the system backup in the AMEX
/// board's SRAM, the file is never written (every CHUNITHM, Initial D ARCADE STAGE Zero, Project
/// DIVA: a 60 s wait at every start for nothing). `WAL_ALLS_FIRST_START=0`: never.
fn wants_first_start(has_backup: bool, setting: Option<&str>, nu: bool) -> bool {
    !has_backup && !nu && setting.map_or(true, |v| v.trim() != "0")
}

#[cfg(test)]
mod first_start_tests {
    use super::wants_first_start;

    #[test]
    fn alls_new_install_only() {
        assert!(wants_first_start(false, None, false));
        assert!(wants_first_start(false, Some("1"), false));
        assert!(!wants_first_start(true, None, false));
        assert!(!wants_first_start(false, Some("0"), false));
        assert!(!wants_first_start(false, None, true));
    }
}

pub(crate) fn apply() {
    config_free_play(wal_payload_common::free_play("WAL_ALLS_FREEPLAY").unwrap_or(true));
    let nu = std::env::var("WAL_ALLS_JVS").is_ok_and(|v| v.trim() == "1");
    if wants_first_start(std::fs::metadata(PATH).is_ok(), std::env::var("WAL_ALLS_FIRST_START").ok().as_deref(), nu) {
        first_start();
    }
    let Ok(mut file) = std::fs::read(PATH) else {
        log!("alls: no {PATH} yet (amdaemon's first start): DIP switches and free play from the next one");
        return;
    };
    if file.len() != SIZE {
        log!("alls: {PATH}: {} bytes, left as is", file.len());
        return;
    }
    let dipsw = std::env::var("WAL_ALLS_DIPSW").ok().and_then(|v| u8::from_str_radix(v.trim(), 16).ok()).unwrap_or(0x01);
    let free_play = wal_payload_common::free_play("WAL_ALLS_FREEPLAY").unwrap_or(true);
    let before = file.clone();
    set(&mut file, 0x0000, 0x3000, 10, free_play as u8);
    set(&mut file, 0x2800, 0x5800, 8, dipsw);
    if file != before {
        if let Err(e) = std::fs::write(PATH, &file) {
            log!("alls: {PATH}: {e}");
            return;
        }
    }
    log!("alls: system DIP switches {dipsw:02x}, free play {free_play}");
}

#[cfg(test)]
mod loader_tests {
    use super::loader_candidates;
    use std::path::{Path, PathBuf};

    #[test]
    fn payload_folder_first() {
        let exe = Path::new(r"Z:\App\DAC\AMDaemon\amdaemon.exe");
        let payload = Path::new(r"Z:\App\DAC\WindowsNoEditor\GameProject\Binaries\Win64\wal_alls.dll");
        let c = loader_candidates(exe, payload, true);
        assert_eq!(c[0], PathBuf::from(r"Z:\App\DAC\WindowsNoEditor\GameProject\Binaries\Win64\wal-loader64.exe"));
        assert_eq!(c[1], PathBuf::from(r"Z:\App\DAC\WindowsNoEditor\GameProject\Binaries\Win64\wal-loader.exe"));
        assert_eq!(c[3], PathBuf::from(r"Z:\App\DAC\AMDaemon\wal-loader.exe"));
    }

    #[test]
    fn made_file_not_filled() {
        let mut file = vec![0u8; super::SIZE];
        assert!(!super::filled(&file));
        super::set(&mut file, 0x0000, 0x3000, 10, 1);
        assert!(super::filled(&file));
        file[0x3000 + 20] ^= 1;
        assert!(!super::filled(&file));
        assert!(!super::filled(&file[..0x100]));
    }

    #[test]
    fn one_folder_once() {
        let c = loader_candidates(Path::new(r"X:\App\amdaemon.exe"), Path::new(r"x:\app\wal_payload64.dll"), true);
        assert_eq!(c.len(), 2);
    }
}

#[cfg(test)]
mod settled_tests {
    use super::{crc32, settled, BLOCK, SIZE};

    fn backup() -> Vec<u8> {
        let mut f = vec![0u8; SIZE];
        for at in [0x0000, 0x3000] {
            f[at + 4] = 1;
            let sum = crc32(&f[at + 4..at + BLOCK]);
            f[at..at + 4].copy_from_slice(&sum.to_le_bytes());
        }
        f
    }

    #[test]
    fn ends_once_filled_and_unchanged() {
        let full = backup();
        let zeros = vec![0u8; SIZE];
        assert!(!settled(None, None));
        assert!(!settled(None, Some(&full)));
        assert!(!settled(Some(&zeros), Some(&zeros)));
        assert!(settled(Some(&full), Some(&full)));
    }
}
