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
        while std::fs::metadata(PATH).map_or(true, |m| m.len() as usize != SIZE) {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
        log!("alls: {PATH} written, amdaemon's first start ends");
        unsafe { windows_sys::Win32::System::Threading::ExitProcess(0) };
    });
    true
}

/// A new install: amdaemon run once before (the same command line, through `wal-loader` with
/// this payload), until it wrote its backup (60 s at most).
fn first_start() {
    let exe = std::env::current_exe().unwrap_or_default();
    // this architecture's loader: wal-loader64.exe beside a 32-bit game (CHUNITHM NEW!!)
    let other = exe.with_file_name(if cfg!(target_pointer_width = "64") { "wal-loader64.exe" } else { "wal-loader32.exe" });
    let loader = if other.exists() { other } else { exe.with_file_name("wal-loader.exe") };
    let payload = crate::daemon::module_path();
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

pub(crate) fn apply() {
    config_free_play(wal_payload_common::free_play("WAL_ALLS_FREEPLAY").unwrap_or(true));
    // `WAL_ALLS_FIRST_START=0`: no first start (a Nu amdaemon that never writes the backup:
    // Initial D ARCADE STAGE Zero, its 60 s wait at every start for nothing)
    if std::fs::metadata(PATH).is_err() && std::env::var("WAL_ALLS_FIRST_START").map_or(true, |v| v.trim() != "0") {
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
