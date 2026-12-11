//! `wal-virtools.exe`: a Virtools player, in place of a game's missing one.
//!
//! A Virtools game is a composition (`.cmo`/`.vmo`, or `.nmo` object files) played by the
//! engine's DLLs (`CK2.dll`, `VxMath.dll`, the render engines, managers, plug-ins and building
//! blocks), through their exports, by a player program. When a dump lacks that program (UNIS's
//! Frost Island: no player, no `main.vmo`), this one does what Virtools' own web player
//! (`VirtoolsView.dll`, `NeMoView`) does with the same DLLs:
//!
//! 1. `CKStartUp()`, then the plug-in manager parses `RenderEngines`, `Managers`, `plugins` and
//!    `BuildingBlocks` next to the program (`CKPluginManager::ParsePlugins`).
//! 2. `CKCreateContext(&context, window, NULL)` on the program's window, the time manager's
//!    limits (`ChangeLimitOptions(0x40, 1)`, `SetFrameRateLimit(60)`), the asset search paths
//!    (`CKPathManager::AddPath`: 0 bitmaps, 1 data, 2 sounds).
//! 3. The render context (`CKRenderManager` virtual `CreateRenderContext`, slot 0xb4) on the
//!    window's client area, with the render driver chosen among the render manager's
//!    (`GetRenderDriverCount` 0x90, `GetRenderDriverDescription` 0x94: the first Direct3D 9
//!    hardware one).
//! 4. The game's boot script (`WAL_VIRTOOLS_SCRIPT`, a text file of the profile), its commands
//!    run in order between frames: load object files, make the level, add the game's objects
//!    and scripts to it, play, activate scripts, send messages... (see `Script`).
//! 5. The frame loop of `NeMoView`: `CKTimeManager::GetTimeToWaitForLimits`, then
//!    `CKContext::Process()` (behaviours) and the render context's `Render()` (slot 0x7c) when
//!    their time comes, else a short wait; the window's messages between frames.
//!
//! The window: `WAL_VIRTOOLS_SIZE` (default 1280x720), a popup at the screen's top left (the
//! payload fits it onto the screen); the render context has that size whatever the window's
//! (the picture stretched to the window). Log: `wal-virtools.log` next to the program.

#![windows_subsystem = "windows"]
#![cfg_attr(not(windows), allow(dead_code))]

use std::ffi::{CString, c_void};
use std::io::Write;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryA};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_OWNDC, CreateWindowExW, DefWindowProcW, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
    PostQuitMessage, RegisterClassW, SW_SHOW, SetCursor, SetForegroundWindow, WM_SETCURSOR, ShowWindow, TranslateMessage, WM_CLOSE, WM_DESTROY, WM_QUIT,
    WNDCLASSW, WS_POPUP, WS_VISIBLE,
};

/// Class ids (`CK_CLASSID`).
const CKCID_LEVEL: u32 = 21;
const CKCID_BEOBJECT: u32 = 19;
const CKCID_DATAARRAY: u32 = 52;

fn log(msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir().join("wal-virtools.log")) {
        let _ = writeln!(f, "[{:.3}] {msg}", start().elapsed().as_secs_f64());
    }
}

fn start() -> Instant {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// The program's folder (the game's: its DLLs and data).
fn dir() -> std::path::PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf())).unwrap_or_default()
}

fn fail(msg: &str) -> ! {
    log(&format!("error: {msg}"));
    std::process::exit(1);
}

/// An export of a module (loaded if needed).
fn export(module: &str, name: &str) -> usize {
    let m = CString::new(module).unwrap();
    let h = unsafe { LoadLibraryA(m.as_ptr().cast()) };
    if h.is_null() {
        fail(&format!("cannot load {module}"));
    }
    let n = CString::new(name).unwrap();
    match unsafe { GetProcAddress(h, n.as_ptr().cast()) } {
        Some(f) => f as usize,
        None => fail(&format!("{module}: {name} not found")),
    }
}

macro_rules! ck {
    ($name:literal, $ty:ty) => {{
        #[allow(unused_unsafe)]
        let f: $ty = unsafe { std::mem::transmute(export("CK2.dll", $name)) };
        f
    }};
}

type P = *mut c_void;

/// A virtual method of an object (its vtable's entry at byte `offset`).
unsafe fn virt(this: P, offset: usize) -> usize {
    unsafe { *((*(this as *const *const u8)).add(offset) as *const usize) }
}

/// The engine's entry points.
struct Ck {
    get_object: unsafe extern "thiscall" fn(P, *const u8, u32, P) -> P,
    get_level: unsafe extern "thiscall" fn(P) -> P,
    get_scene: unsafe extern "thiscall" fn(P) -> P,
    add_to_level: unsafe extern "thiscall" fn(P, P) -> i32,
    script_count: unsafe extern "thiscall" fn(P) -> i32,
    script: unsafe extern "thiscall" fn(P, i32) -> P,
    get_name: unsafe extern "thiscall" fn(P) -> *const u8,
    activate: unsafe extern "thiscall" fn(P, P, i32),
    message_manager: unsafe extern "thiscall" fn(P) -> P,
    add_message_type: unsafe extern "thiscall" fn(P, *const u8) -> i32,
    send_single: unsafe extern "thiscall" fn(P, i32, P, P) -> P,
    send_broadcast: unsafe extern "thiscall" fn(P, i32, u32, P) -> P,
    message_count: unsafe extern "thiscall" fn(P) -> i32,
    message_name: unsafe extern "thiscall" fn(P, i32) -> *const u8,
    load: unsafe extern "thiscall" fn(P, *const u8, P, u32, P) -> i32,
    create_array: unsafe extern "C" fn() -> P,
    delete_array: unsafe extern "C" fn(P),
    create_object: unsafe extern "thiscall" fn(P, u32, *const u8, u32, P) -> P,
    set_level: unsafe extern "thiscall" fn(P, P),
    level_scene: unsafe extern "thiscall" fn(P) -> P,
    create_level_scene: unsafe extern "thiscall" fn(P),
    add_render_context: unsafe extern "thiscall" fn(P, P, i32),
    launch_scene: unsafe extern "thiscall" fn(P, P, u32, u32) -> i32,
    play: unsafe extern "thiscall" fn(P) -> i32,
    reset: unsafe extern "thiscall" fn(P, i32) -> i32,
    process: unsafe extern "thiscall" fn(P) -> i32,
    time_manager: unsafe extern "thiscall" fn(P) -> P,
    wait_for_limits: unsafe extern "thiscall" fn(P, *mut f32, *mut f32),
    reset_chronos: unsafe extern "thiscall" fn(P, i32, i32),
    path_manager: unsafe extern "thiscall" fn(P) -> P,
    add_path: unsafe extern "thiscall" fn(P, i32, P) -> i32,
    xstring: unsafe extern "thiscall" fn(P, *const u8, i32) -> P,
    xstring_drop: unsafe extern "thiscall" fn(P),
    rows: unsafe extern "thiscall" fn(P) -> i32,
    sub_count: unsafe extern "thiscall" fn(P) -> i32,
    sub: unsafe extern "thiscall" fn(P, i32) -> P,
    in_count: unsafe extern "thiscall" fn(P) -> i32,
    input: unsafe extern "thiscall" fn(P, i32) -> P,
    input_data: unsafe extern "thiscall" fn(P, i32) -> *const u8,
    proto_name: unsafe extern "thiscall" fn(P) -> *const u8,
    is_active: unsafe extern "thiscall" fn(P) -> i32,
    array_reset: unsafe extern "thiscall" fn(P),
    array_end: unsafe extern "thiscall" fn(P) -> i32,
    array_data: unsafe extern "thiscall" fn(P, P) -> P,
    array_next: unsafe extern "thiscall" fn(P),
    count_by_class: unsafe extern "thiscall" fn(P, u32) -> i32,
    list_by_class: unsafe extern "thiscall" fn(P, u32) -> *const u32,
    object: unsafe extern "thiscall" fn(P, u32) -> P,
    columns: unsafe extern "thiscall" fn(P) -> i32,
    element_text: unsafe extern "thiscall" fn(P, i32, i32, *mut u8) -> i32,
    set_element_text: unsafe extern "thiscall" fn(P, i32, i32, *const u8) -> i32,
}

impl Ck {
    fn new() -> Ck {
        let vx = |name: &str| export("VxMath.dll", name);
        Ck {
            get_object: ck!("?GetObjectByNameAndParentClass@CKContext@@QAEPAVCKObject@@PADIPAV2@@Z", _),
            get_level: ck!("?GetCurrentLevel@CKContext@@QAEPAVCKLevel@@XZ", _),
            get_scene: ck!("?GetCurrentScene@CKContext@@QAEPAVCKScene@@XZ", _),
            add_to_level: ck!("?AddObject@CKLevel@@QAEHPAVCKObject@@@Z", _),
            script_count: ck!("?GetScriptCount@CKBeObject@@QAEHXZ", _),
            script: ck!("?GetScript@CKBeObject@@QAEPAVCKBehavior@@H@Z", _),
            get_name: ck!("?GetName@CKObject@@QAEPADXZ", _),
            activate: ck!("?Activate@CKScene@@QAEXPAVCKSceneObject@@H@Z", _),
            message_manager: ck!("?GetMessageManager@CKContext@@QAEPAVCKMessageManager@@XZ", _),
            add_message_type: ck!("?AddMessageType@CKMessageManager@@QAEHPAD@Z", _),
            send_single: ck!("?SendMessageSingle@CKMessageManager@@QAEPAVCKMessage@@HPAVCKBeObject@@0@Z", _),
            message_count: ck!("?GetMessageTypeCount@CKMessageManager@@QAEHXZ", _),
            message_name: ck!("?GetMessageTypeName@CKMessageManager@@QAEPADH@Z", _),
            send_broadcast: ck!("?SendMessageBroadcast@CKMessageManager@@QAEPAVCKMessage@@HIPAVCKBeObject@@@Z", _),
            load: ck!("?Load@CKContext@@QAEHPADPAVCKObjectArray@@W4CK_LOAD_FLAGS@@PAUCKGUID@@@Z", _),
            create_array: ck!("?CreateCKObjectArray@@YAPAVCKObjectArray@@XZ", _),
            delete_array: ck!("?DeleteCKObjectArray@@YAXPAVCKObjectArray@@@Z", _),
            create_object: ck!("?CreateObject@CKContext@@QAEPAVCKObject@@IPADW4CK_OBJECTCREATION_OPTIONS@@PAW4CK_LOADMODE@@@Z", _),
            set_level: ck!("?SetCurrentLevel@CKContext@@QAEXPAVCKLevel@@@Z", _),
            level_scene: ck!("?GetLevelScene@CKLevel@@QAEPAVCKScene@@XZ", _),
            create_level_scene: ck!("?CreateLevelScene@CKLevel@@QAEXXZ", _),
            add_render_context: ck!("?AddRenderContext@CKLevel@@QAEXPAVCKRenderContext@@H@Z", _),
            launch_scene: ck!("?LaunchScene@CKLevel@@QAEHPAVCKScene@@W4CK_SCENEOBJECTACTIVITY_FLAGS@@W4CK_SCENEOBJECTRESET_FLAGS@@@Z", _),
            play: ck!("?Play@CKContext@@QAEHXZ", _),
            reset: ck!("?Reset@CKContext@@QAEHH@Z", _),
            process: ck!("?Process@CKContext@@QAEHXZ", _),
            time_manager: ck!("?GetTimeManager@CKContext@@QAEPAVCKTimeManager@@XZ", _),
            wait_for_limits: ck!("?GetTimeToWaitForLimits@CKTimeManager@@QAEXAAM0@Z", _),
            reset_chronos: ck!("?ResetChronos@CKTimeManager@@QAEXHH@Z", _),
            path_manager: ck!("?GetPathManager@CKContext@@QAEPAVCKPathManager@@XZ", _),
            add_path: ck!("?AddPath@CKPathManager@@QAEHHAAVXString@@@Z", _),
            xstring: unsafe { std::mem::transmute(vx("??0XString@@QAE@PBDH@Z")) },
            xstring_drop: unsafe { std::mem::transmute(vx("??1XString@@QAE@XZ")) },
            rows: ck!("?GetRowCount@CKDataArray@@QAEHXZ", _),
            sub_count: ck!("?GetSubBehaviorCount@CKBehavior@@QAEHXZ", _),
            sub: ck!("?GetSubBehavior@CKBehavior@@QAEPAV1@H@Z", _),
            in_count: ck!("?GetInputParameterCount@CKBehavior@@QAEHXZ", _),
            input: ck!("?GetInputParameter@CKBehavior@@QAEPAVCKParameterIn@@H@Z", _),
            input_data: ck!("?GetInputParameterReadDataPtr@CKBehavior@@QAEPAXH@Z", _),
            proto_name: ck!("?GetPrototypeName@CKBehavior@@QAEPADXZ", _),
            is_active: ck!("?IsActive@CKBehavior@@QAEHXZ", _),
            array_reset: ck!("?Reset@CKObjectArray@@QAEXXZ", _),
            array_end: ck!("?EndOfList@CKObjectArray@@QAEHXZ", _),
            array_data: ck!("?GetData@CKObjectArray@@QAEPAVCKObject@@PAVCKContext@@@Z", _),
            array_next: ck!("?Next@CKObjectArray@@QAEXXZ", _),
            count_by_class: ck!("?GetObjectsCountByClassID@CKContext@@QAEHI@Z", _),
            list_by_class: ck!("?GetObjectsListByClassID@CKContext@@QAEPAII@Z", _),
            object: ck!("?GetObjectA@CKContext@@QAEPAVCKObject@@I@Z", _),
            columns: ck!("?GetColumnCount@CKDataArray@@QAEHXZ", _),
            element_text: ck!("?GetElementStringValue@CKDataArray@@QAEHHHPAD@Z", _),
            set_element_text: ck!("?SetElementStringValue@CKDataArray@@QAEHHHPAD@Z", _),
        }
    }

    /// An object by name, of the class or a class derived from it.
    fn find(&self, ctx: P, name: &str, class: u32) -> P {
        let n = CString::new(name).unwrap();
        unsafe { (self.get_object)(ctx, n.as_ptr().cast(), class, std::ptr::null_mut()) }
    }

    fn name(&self, obj: P) -> String {
        let p = unsafe { (self.get_name)(obj) };
        if p.is_null() {
            return String::new();
        }
        unsafe { std::ffi::CStr::from_ptr(p.cast()) }.to_string_lossy().into_owned()
    }

    fn add_path(&self, ctx: P, category: i32, path: &str) -> i32 {
        let mut xs = [0u8; 16];
        let p = CString::new(path).unwrap();
        unsafe {
            (self.xstring)(xs.as_mut_ptr().cast(), p.as_ptr().cast(), 0);
            let r = (self.add_path)((self.path_manager)(ctx), category, xs.as_mut_ptr().cast());
            (self.xstring_drop)(xs.as_mut_ptr().cast());
            r
        }
    }
}

/// A behavior's tree (debugging: what a script does): each behavior, its prototype, its input
/// parameters' values (as integer, float and text).
fn graph(ck: &Ck, b: P, depth: usize, out: &mut String) {
    if b.is_null() || depth > 12 || out.len() > 400_000 {
        return;
    }
    let cstr = |p: *const u8| if p.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(p.cast()) }.to_string_lossy().into_owned() };
    unsafe {
        let mut params = Vec::new();
        for i in 0..(ck.in_count)(b) {
            let pin = (ck.input)(b, i);
            let name = if pin.is_null() { String::new() } else { ck.name(pin) };
            let d = (ck.input_data)(b, i);
            let v = if d.is_null() {
                "-".to_string()
            } else {
                let raw = std::slice::from_raw_parts(d, 16);
                let n = i32::from_le_bytes(raw[..4].try_into().unwrap());
                let f = f32::from_le_bytes(raw[..4].try_into().unwrap());
                let text: String = raw.iter().take_while(|&&c| c >= 0x20 && c < 0x7f).map(|&c| c as char).collect();
                if text.len() >= 3 { format!("{n}/{f:.3}/\"{text}\"") } else { format!("{n}/{f:.3}") }
            };
            params.push(format!("{name}={v}"));
        }
        out.push_str(&format!("\n{}{} <{}>{} [{}]", "  ".repeat(depth), ck.name(b), cstr((ck.proto_name)(b)), if (ck.is_active)(b) != 0 { " *" } else { "" }, params.join(", ")));
        for i in 0..(ck.sub_count)(b) {
            graph(ck, (ck.sub)(b, i), depth + 1, out);
        }
    }
}

/// The player's state.
struct Player {
    ck: Ck,
    ctx: P,
    render: P,
    playing: bool,
}

impl Player {
    fn level(&self) -> P {
        unsafe { (self.ck.get_level)(self.ctx) }
    }

    /// A message type sent to one object.
    fn message(&self, object: &str, msg: &str) -> bool {
        let obj = self.ck.find(self.ctx, object, CKCID_BEOBJECT);
        if obj.is_null() {
            return false;
        }
        let m = CString::new(msg).unwrap();
        unsafe {
            let mm = (self.ck.message_manager)(self.ctx);
            let ty = (self.ck.add_message_type)(mm, m.as_ptr().cast());
            !(self.ck.send_single)(mm, ty, obj, std::ptr::null_mut()).is_null()
        }
    }
}

/// `WAL_VIRTOOLS_WATCH=<array>[,<array>...]`: the data arrays logged when their content changes
/// (finding what a script reads: a board's fields).
struct Watch {
    arrays: Vec<(String, String)>,
}

impl Watch {
    fn new() -> Watch {
        let names = std::env::var("WAL_VIRTOOLS_WATCH").unwrap_or_default();
        Watch { arrays: names.split(',').map(str::trim).filter(|n| !n.is_empty()).map(|n| (n.to_string(), String::new())).collect() }
    }

    fn check(&mut self, p: &Player) {
        // `*`: the names of the arrays, once they exist
        if self.arrays.first().is_some_and(|a| a.0 == "*") {
            let names: Vec<String> = unsafe {
                let n = (p.ck.count_by_class)(p.ctx, CKCID_DATAARRAY).max(0) as usize;
                let ids = (p.ck.list_by_class)(p.ctx, CKCID_DATAARRAY);
                (0..n).filter(|_| !ids.is_null()).map(|i| p.ck.name((p.ck.object)(p.ctx, *ids.add(i)))).collect()
            };
            let text = names.join(", ");
            if text != self.arrays[0].1 {
                log(&format!("arrays: {text}"));
                self.arrays[0].1 = text;
            }
        }
        for (name, last) in self.arrays.iter_mut().filter(|a| a.0 != "*") {
            let array = p.ck.find(p.ctx, name, CKCID_DATAARRAY);
            if array.is_null() {
                continue;
            }
            let mut text = String::new();
            unsafe {
                for row in 0..(p.ck.rows)(array) {
                    let cells: Vec<String> = (0..(p.ck.columns)(array))
                        .map(|col| {
                            let mut buf = [0u8; 512];
                            (p.ck.element_text)(array, row, col, buf.as_mut_ptr());
                            let end = buf.iter().position(|&b| b == 0).unwrap_or(0);
                            String::from_utf8_lossy(&buf[..end]).into_owned()
                        })
                        .collect();
                    text.push_str(&format!("\n  {}", cells.join(" | ")));
                }
            }
            if text != *last {
                log(&format!("array {name}:{text}"));
                *last = text;
            }
        }
    }
}

/// One command of the boot script; `Ok(false)` = not done yet, retried at the next frame.
fn command(p: &mut Player, words: &[&str], waited: Duration) -> Result<bool, String> {
    let ck = &p.ck;
    let class = |s: Option<&&str>| s.and_then(|s| s.parse::<u32>().ok()).unwrap_or(CKCID_BEOBJECT);
    match words {
        // path <category> <folder>...: asset search paths (0 bitmaps, 1 data, 2 sounds)
        ["path", category, folders @ ..] => {
            let category: i32 = category.parse().map_err(|_| "bad category")?;
            for f in folders {
                let full = if *f == "." { dir() } else { dir().join(f) };
                let r = ck.add_path(p.ctx, category, &full.to_string_lossy());
                log(&format!("path {category} {}: {r}", full.display()));
            }
            Ok(true)
        }
        // load <file> [flags]: an object file into the context (CKContext::Load)
        ["load", file, rest @ ..] => {
            let flags = rest.first().and_then(|f| f.parse().ok()).unwrap_or(0);
            let path = CString::new(dir().join(file).to_string_lossy().into_owned()).unwrap();
            let r = unsafe {
                let array = (ck.create_array)();
                let r = (ck.load)(p.ctx, path.as_ptr().cast(), array, flags, std::ptr::null_mut());
                // `list`: the names of the objects loaded (writing a boot script)
                if rest.contains(&"list") {
                    let mut names = Vec::new();
                    (ck.array_reset)(array);
                    while (ck.array_end)(array) == 0 {
                        let obj = (ck.array_data)(array, p.ctx);
                        if !obj.is_null() {
                            names.push(ck.name(obj));
                        }
                        (ck.array_next)(array);
                    }
                    names.retain(|n| !n.is_empty());
                    log(&format!("{file} objects: {}", names.join(", ")));
                }
                (ck.delete_array)(array);
                r
            };
            log(&format!("load {file} flags {flags}: {r}"));
            if r != 0 { Err(format!("loading {file} failed ({r})")) } else { Ok(true) }
        }
        // level [name]: the current level (made if there is none), its scene, the render context
        ["level", rest @ ..] => unsafe {
            let mut level = p.level();
            if level.is_null() {
                let name = CString::new(rest.first().copied().unwrap_or("Level")).unwrap();
                level = (ck.create_object)(p.ctx, CKCID_LEVEL, name.as_ptr().cast(), 0, std::ptr::null_mut());
                if level.is_null() {
                    return Err("level creation failed".into());
                }
            }
            if (ck.level_scene)(level).is_null() {
                (ck.create_level_scene)(level);
            }
            (ck.set_level)(p.ctx, level);
            (ck.add_render_context)(level, p.render, 1);
            log(&format!("level {level:?}, scene {:?}", (ck.get_scene)(p.ctx)));
            Ok(true)
        },
        // add <object> [class] [scripts]: an object (and its scripts) in the current level;
        // waits for the object to exist
        ["add", object, rest @ ..] => unsafe {
            let obj = ck.find(p.ctx, object, class(rest.first()));
            if obj.is_null() {
                return Ok(false);
            }
            let r = (ck.add_to_level)(p.level(), obj);
            let mut scripts = 0;
            if rest.contains(&"scripts") {
                for i in 0..(ck.script_count)(obj) {
                    let s = (ck.script)(obj, i);
                    if !s.is_null() && (ck.add_to_level)(p.level(), s) >= 0 {
                        scripts += 1;
                    }
                }
            }
            log(&format!("add {object}: {r}, {scripts} script(s), after {:.1} s", waited.as_secs_f32()));
            Ok(true)
        },
        // camera <object>: the render context's camera, if it has none
        ["camera", object] => unsafe {
            let cam = ck.find(p.ctx, object, 34);
            if cam.is_null() {
                return Ok(false);
            }
            // CKRenderContext: its viewpoint holder at +0x40, the attached camera at +0x10
            let holder = *(p.render.cast::<u8>().add(0x40) as *const P);
            let current = if holder.is_null() { std::ptr::null_mut() } else { *(holder.cast::<u8>().add(0x10) as *const P) };
            if current.is_null() {
                let attach: unsafe extern "thiscall" fn(P, P) = std::mem::transmute(virt(p.render, 0x18c));
                attach(p.render, cam);
                log(&format!("camera {object} attached"));
            } else {
                log(&format!("camera kept ({})", ck.name(current)));
            }
            Ok(true)
        },
        ["launch"] => unsafe {
            let r = (ck.launch_scene)(p.level(), std::ptr::null_mut(), 0, 0);
            log(&format!("launch scene: {r}"));
            Ok(true)
        },
        ["reset"] => {
            log(&format!("reset: {}", unsafe { (ck.reset)(p.ctx, 0) }));
            Ok(true)
        }
        ["play"] => {
            log(&format!("play: {}", unsafe { (ck.play)(p.ctx) }));
            p.playing = true;
            Ok(true)
        }
        // wait <ms>
        ["wait", ms] => Ok(waited.as_millis() >= ms.parse::<u128>().map_err(|_| "bad wait")?),
        // activate <object> <script> [reset]: a script of the object, in the current scene
        ["activate", object, script, rest @ ..] => unsafe {
            let obj = ck.find(p.ctx, object, CKCID_BEOBJECT);
            if obj.is_null() {
                return Ok(false);
            }
            let reset = rest.first().and_then(|r| r.parse().ok()).unwrap_or(1);
            for i in 0..(ck.script_count)(obj) {
                let s = (ck.script)(obj, i);
                if !s.is_null() && ck.name(s).eq_ignore_ascii_case(&script) {
                    (ck.activate)((ck.get_scene)(p.ctx), s, reset);
                    log(&format!("activate {object} / {script}"));
                    return Ok(true);
                }
            }
            Err(format!("{object} has no script {script:?}"))
        },
        // cell <array> <row> <value> [column]: a data array's cell (column 1 by default) in the
        // row whose first column is <row>; waits for the array
        ["cell", array, row, value, rest @ ..] => unsafe {
            let a = ck.find(p.ctx, array, CKCID_DATAARRAY);
            if a.is_null() {
                return Ok(false);
            }
            let col = rest.first().and_then(|c| c.parse().ok()).unwrap_or(1);
            for r in 0..(ck.rows)(a) {
                let mut buf = [0u8; 256];
                (ck.element_text)(a, r, 0, buf.as_mut_ptr());
                let end = buf.iter().position(|&b| b == 0).unwrap_or(0);
                if buf[..end].eq_ignore_ascii_case(row.as_bytes()) {
                    let v = CString::new(*value).unwrap();
                    (ck.set_element_text)(a, r, col, v.as_ptr().cast());
                    log(&format!("cell {array} {row} = {value}"));
                    return Ok(true);
                }
            }
            Err(format!("{array} has no row {row}"))
        },
        // graph <object>: its scripts' trees in the log; waits for the object
        ["graph", object] => unsafe {
            let obj = ck.find(p.ctx, object, CKCID_BEOBJECT);
            if obj.is_null() {
                return Ok(false);
            }
            let mut out = String::new();
            for i in 0..(ck.script_count)(obj) {
                graph(ck, (ck.script)(obj, i), 1, &mut out);
            }
            log(&format!("graph {object}:{out}"));
            Ok(true)
        },
        // messages: the message types' numbers and names in the log
        ["messages"] => unsafe {
            let mm = (ck.message_manager)(p.ctx);
            let names: Vec<String> = (0..(ck.message_count)(mm))
                .map(|i| {
                    let n = (ck.message_name)(mm, i);
                    format!("{i}={}", if n.is_null() { String::new() } else { std::ffi::CStr::from_ptr(n.cast()).to_string_lossy().into_owned() })
                })
                .collect();
            log(&format!("messages: {}", names.join(", ")));
            Ok(true)
        },
        // broadcast <message>: to every behavioral object
        ["broadcast", msg] => unsafe {
            let m = CString::new(*msg).unwrap();
            let mm = (ck.message_manager)(p.ctx);
            let ty = (ck.add_message_type)(mm, m.as_ptr().cast());
            (ck.send_broadcast)(mm, ty, CKCID_BEOBJECT, std::ptr::null_mut());
            log(&format!("broadcast {msg}"));
            Ok(true)
        },
        // message <object> <message>: waits for the object
        ["message", object, msg] => {
            let sent = p.message(object, msg);
            if sent {
                log(&format!("message {msg} -> {object}"));
            }
            Ok(sent)
        }
        _ => Err(format!("unknown command {words:?}")),
    }
}

/// The boot script: one command per line (`#` comments), names with spaces in double quotes.
struct Script {
    lines: Vec<String>,
    next: usize,
    since: Instant,
}

impl Script {
    fn load() -> Script {
        let path = std::env::var("WAL_VIRTOOLS_SCRIPT").unwrap_or_else(|_| "virtools.txt".into());
        let text = std::fs::read_to_string(dir().join(&path)).or_else(|_| std::fs::read_to_string(&path)).unwrap_or_else(|e| fail(&format!("script {path}: {e}")));
        let lines = text.lines().map(|l| l.split('#').next().unwrap_or("").trim().to_string()).filter(|l| !l.is_empty()).collect();
        Script { lines, next: 0, since: Instant::now() }
    }

    /// Runs the commands that can run now.
    fn run(&mut self, p: &mut Player) {
        while let Some(line) = self.lines.get(self.next) {
            let owned = words(line);
            let words: Vec<&str> = owned.iter().map(String::as_str).collect();
            match command(p, &words, self.since.elapsed()) {
                Ok(true) => {
                    self.next += 1;
                    self.since = Instant::now();
                }
                Ok(false) => {
                    if self.since.elapsed() > Duration::from_secs(120) {
                        log(&format!("gave up waiting: {line}"));
                        self.next += 1;
                        self.since = Instant::now();
                    }
                    return;
                }
                Err(e) => fail(&format!("{line}: {e}")),
            }
        }
    }
}

/// A line's words: whitespace separated, double quotes around a word with spaces.
fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => {
            unsafe { PostQuitMessage(0) };
            0
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            0
        }
        // a cabinet has no mouse pointer: the game draws its own marks
        WM_SETCURSOR => {
            unsafe { SetCursor(std::ptr::null_mut()) };
            1
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn window(width: i32, height: i32) -> HWND {
    let class = wide("WalVirtools");
    let title = wide(&std::env::var("WAL_VIRTOOLS_TITLE").unwrap_or_else(|_| "Virtools".into()));
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSW {
            style: CS_OWNDC,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), WS_POPUP | WS_VISIBLE, 0, 0, width, height, std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null());
        if hwnd.is_null() {
            fail("cannot create the window");
        }
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        hwnd
    }
}

/// Pumps the window's messages; false once the window is closed.
fn pump() -> bool {
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            if msg.message == WM_QUIT {
                return false;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    true
}

/// The engine's temporary folders (`%TEMP%\VTmp<n>`: a composition's embedded files, 25 MB
/// for Frost Island) left by earlier runs: the engine removes its own when the context closes,
/// never when the launcher ends the game.
fn remove_stale_temp() {
    let Ok(temp) = std::env::var("TEMP") else { return };
    let Ok(entries) = std::fs::read_dir(&temp) else { return };
    for e in entries.flatten() {
        let real_dir = e.file_type().is_ok_and(|t| t.is_dir());
        if real_dir && e.file_name().to_string_lossy().starts_with("VTmp") {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// The render driver: the first Direct3D 9 hardware one (`VxDriverDesc`: the description's
/// text at +0, the name's at +8, the specific capabilities at +0x98).
unsafe fn choose_driver(manager: P) -> i32 {
    let count: unsafe extern "thiscall" fn(P) -> i32 = unsafe { std::mem::transmute(virt(manager, 0x90)) };
    let desc: unsafe extern "thiscall" fn(P, i32) -> *const u8 = unsafe { std::mem::transmute(virt(manager, 0x94)) };
    let text = |p: *const u8| unsafe {
        let s = *(p as *const *const i8);
        if s.is_null() { String::new() } else { std::ffi::CStr::from_ptr(s).to_string_lossy().into_owned() }
    };
    let mut chosen = -1;
    let n = unsafe { count(manager) };
    for i in 0..n {
        let d = unsafe { desc(manager, i) };
        if d.is_null() {
            continue;
        }
        let caps = unsafe { *(d.add(0x98) as *const u32) };
        log(&format!("render driver {i}: {:?} / {:?}, caps {caps:#x}", text(d), text(unsafe { d.add(8) })));
        if chosen < 0 && caps & 0x820 == 0x820 {
            chosen = i;
        }
    }
    chosen.max(0)
}

fn main() {
    let dir = dir();
    let _ = std::env::set_current_dir(&dir);
    let _ = std::fs::remove_file(dir.join("wal-virtools.log"));
    start();
    remove_stale_temp();
    let (width, height) = std::env::var("WAL_VIRTOOLS_SIZE")
        .ok()
        .and_then(|s| s.split_once('x').and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?))))
        .unwrap_or((1280, 720));
    let mut script = Script::load();
    let hwnd = window(width, height);

    unsafe {
        // 1. the engine and its plug-ins
        let startup: unsafe extern "C" fn() -> i32 = ck!("?CKStartUp@@YAHXZ", _);
        log(&format!("CKStartUp: {}", startup()));
        let get_pm: unsafe extern "C" fn() -> P = ck!("?CKGetPluginManager@@YAPAVCKPluginManager@@XZ", _);
        let parse: unsafe extern "thiscall" fn(P, *const u8) -> i32 = ck!("?ParsePlugins@CKPluginManager@@QAEHPAD@Z", _);
        for folder in ["RenderEngines", "Managers", "plugins", "BuildingBlocks"] {
            let path = CString::new(dir.join(folder).to_string_lossy().into_owned()).unwrap();
            log(&format!("plug-ins {folder}: {}", parse(get_pm(), path.as_ptr().cast())));
        }

        // 2. the context
        let create: unsafe extern "C" fn(*mut P, P, *const u8) -> i32 = ck!("?CKCreateContext@@YAHPAPAVCKContext@@PAXPBD@Z", _);
        let mut ctx: P = std::ptr::null_mut();
        let r = create(&mut ctx, hwnd, std::ptr::null());
        log(&format!("CKCreateContext: {r}, {ctx:?}"));
        if r != 0 || ctx.is_null() {
            fail("no context");
        }
        let ck = Ck::new();
        let tm = (ck.time_manager)(ctx);
        let limits: unsafe extern "thiscall" fn(P, u32, u32) = ck!("?ChangeLimitOptions@CKTimeManager@@QAEXW4CK_FRAMERATE_LIMITS@@0@Z", _);
        let rate: unsafe extern "thiscall" fn(P, f32) = ck!("?SetFrameRateLimit@CKTimeManager@@QAEXM@Z", _);
        limits(tm, 0x40, 1);
        rate(tm, std::env::var("WAL_VIRTOOLS_FPS").ok().and_then(|f| f.parse().ok()).unwrap_or(60.0));
        for category in 0..3 {
            ck.add_path(ctx, category, &dir.to_string_lossy());
        }

        // 3. the render context
        let get_rm: unsafe extern "thiscall" fn(P) -> P = ck!("?GetRenderManager@CKContext@@QAEPAVCKRenderManager@@XZ", _);
        let rm = get_rm(ctx);
        let driver = choose_driver(rm);
        // the game's own size, whatever the window became (the payload fits it onto the screen):
        // the scripts place their 2D frames and pick in its pixels (Frost Island's guns: 1280x720)
        let mut rect = RECT { left: 0, top: 0, right: width, bottom: height };
        let create_rc: unsafe extern "thiscall" fn(P, P, i32, *mut RECT, i32, i32, i32, i32, i32) -> P = std::mem::transmute(virt(rm, 0xb4));
        let render = create_rc(rm, hwnd, driver, &mut rect, 0, -1, -1, -1, 0);
        log(&format!("render context (driver {driver}, {}x{}): {render:?}", rect.right, rect.bottom));
        if render.is_null() {
            fail("no render context");
        }
        let render_frame: unsafe extern "thiscall" fn(P, u32) -> i32 = std::mem::transmute(virt(render, 0x7c));

        // 4. + 5. the boot script between the frames
        let mut p = Player { ck, ctx, render, playing: false };
        let mut frames = 0u64;
        let mut watch = Watch::new();
        while pump() {
            script.run(&mut p);
            if !p.playing {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            let (mut before_render, mut before_beh) = (0f32, 0f32);
            (p.ck.wait_for_limits)(tm, &mut before_render, &mut before_beh);
            if before_beh <= 0.0 {
                (p.ck.reset_chronos)(tm, 0, 1);
                (p.ck.process)(ctx);
            }
            if before_render <= 0.0 {
                (p.ck.reset_chronos)(tm, 1, 0);
                render_frame(render, 0);
                frames += 1;
                if frames % 6 == 0 {
                    watch.check(&p);
                }
                if frames % 600 == 1 {
                    log(&format!("frame {frames}"));
                }
            }
            let wait = before_render.min(before_beh);
            if wait > 1.0 {
                std::thread::sleep(Duration::from_secs_f32(wait * 0.9 / 1000.0));
            }
        }
    }
    log("window closed");
}
