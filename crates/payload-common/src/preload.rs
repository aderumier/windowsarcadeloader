//! `WAL_PRELOAD_DLLS=<path>[;<path>...]` (profile `env`, paths relative to the game's folder):
//! these DLLs loaded at the payload's start, on a thread of its own, before the game starts its
//! other threads. A DLL whose `DllMain` does graphics work (Veggie Blast's Virtools plugin
//! `plugins\ddsreader.dll`: `Direct3DCreate8` in its `DLL_PROCESS_ATTACH`) runs it under the
//! loader lock; loaded later by the game, while its WPF render thread created a Direct3D 9 device,
//! NVIDIA's driver lock (held by that thread, which waited for the loader lock) and the loader
//! lock deadlocked: no picture, native Windows. Loaded first, the game's own load finds it
//! loaded and its `DllMain` does not run again.

use crate::log;

pub fn init() {
    let Ok(spec) = std::env::var("WAL_PRELOAD_DLLS") else { return };
    let files = parse(&spec);
    if files.is_empty() {
        return;
    }
    // a thread: the payload starts under the loader lock, the DLL's DllMain must not
    std::thread::spawn(move || {
        let Some(dir) = game_dir() else { return };
        for file in files {
            let path = dir.join(&file);
            let wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
            // its own folder searched for its imports first, then the usual order (the game's)
            let module = unsafe {
                windows_sys::Win32::System::LibraryLoader::LoadLibraryExW(
                    wide.as_ptr(),
                    std::ptr::null_mut(),
                    windows_sys::Win32::System::LibraryLoader::LOAD_WITH_ALTERED_SEARCH_PATH,
                )
            };
            log!("preload: {} {}", path.display(), if module.is_null() { "failed" } else { "loaded" });
        }
    });
}

/// The relative paths of a `;`-separated list (`/` or `\`), empty items skipped.
fn parse(spec: &str) -> Vec<String> {
    spec.split(';').map(|p| p.trim().replace('/', "\\")).filter(|p| !p.is_empty()).collect()
}

fn game_dir() -> Option<std::path::PathBuf> {
    let mut buf = [0u16; 1024];
    let n = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    std::path::PathBuf::from(String::from_utf16_lossy(&buf[..n])).parent().map(|p| p.to_path_buf())
}

#[cfg(test)]
mod tests {
    #[test]
    fn list_parsed() {
        assert_eq!(super::parse(" plugins/ddsreader.dll ; ;x.dll"), vec!["plugins\\ddsreader.dll".to_string(), "x.dll".to_string()]);
        assert!(super::parse("").is_empty());
    }
}
