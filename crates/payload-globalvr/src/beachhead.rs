//! Beach Head 2000's cabinet: its frontend `UniverShell.exe` (a web browser showing the shell's
//! HTML pages, scripted through the `ShellControl.ocx` ActiveX control: attract, coins, high
//! scores, operator menus) starting the game, `Beach16.exe`, for each play. Beach Head 2002's and
//! Beach Head 2003 Desert War's the same, with the multigame shell (its control a later version)
//! and `BH2.exe` / `desertwar.exe`.
//!
//! The controls of both: `beachhead_io.rs` (Beach Head 2002's through `GVRInputRaw.dll`,
//! `turret.rs`); the shell's state kept between launches: `beachhead_save.rs`.
//!
//! In the frontend:
//! * the ActiveX controls Wine lacks, registered once its OLE is up (`amovie.rs`);
//! * the multigame shell's licenses (its control's check of the dongle and of the codes the
//!   cabinet's setup stored, for each game) all valid;
//! * the game started with the payload: the shell control's `CreateProcessA` runs it through
//!   `wal-loader` (installed next to the payload), which waits for it and exits with its exit
//!   code (the shell reads the player's score there);
//! * the pages as Internet Explorer read them: an `<object>` in a page's `<head>` (its HTML Help
//!   "close" control, the shell's control) or text between its head and its body (the broken
//!   style block of the attract pages) starts the body there for Wine's HTML parser, and the
//!   page's own `<body onload=...>` then never registers its handler (the shell's whole logic
//!   starts there). The pages are served with their body tag right after the head, these objects
//!   and that text after it (urlmon's file reads); with the other differences of Wine's browser
//!   their scripts meet (see [`fix_page`]).

use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::{iat, log};
use windows_sys::Win32::Foundation::HINSTANCE;
use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, LoadLibraryW};
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};

static ORIG_OLE_INITIALIZE: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_FILE: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_FILE2: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_PROCESS: AtomicUsize = AtomicUsize::new(0);
/// The payload's module (its folder holds `wal-loader.exe`).
static PAYLOAD: AtomicUsize = AtomicUsize::new(0);

type CreateFileW = unsafe extern "system" fn(*const u16, u32, u32, usize, u32, u32, usize) -> usize;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn wide_str(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
}

/// The page as Internet Explorer built it: its `<body ...>` tag right after `</head>`, followed
/// by the `<object>` elements of its head and what came between the head and the body; `None`
/// when nothing precedes the body tag but its head without objects. The body tag is searched
/// after `</head>` (PGA TOUR's first Game Length page has a `// <body ...>` comment in its head's
/// script).
fn fix_body(page: &[u8]) -> Option<Vec<u8>> {
    let lower = page.to_ascii_lowercase();
    let find = |from: usize, what: &[u8]| lower[from..].windows(what.len()).position(|w| w == what).map(|p| p + from);
    let body = find(find(0, b"</head>").unwrap_or(0), b"<body")?;
    let body_end = find(body, b">")? + 1;
    let head_end = find(0, b"</head>").filter(|&h| h < body);
    let head_stop = head_end.unwrap_or(body);
    let mut head = Vec::new();
    let mut objects = Vec::new();
    let mut at = 0;
    while let Some(start) = find(at, b"<object").filter(|&s| s < head_stop) {
        let end = find(start, b"</object>")? + b"</object>".len();
        if end > head_stop {
            return None;
        }
        head.extend_from_slice(&page[at..start]);
        objects.extend_from_slice(&page[start..end]);
        at = end;
    }
    let between = head_end.map_or(&[][..], |h| &page[h + b"</head>".len()..body]);
    if objects.is_empty() && between.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    head.extend_from_slice(&page[at..head_stop]);
    let mut out = head;
    if head_end.is_some() {
        out.extend_from_slice(b"</head>");
    }
    out.extend_from_slice(&page[body..body_end]);
    out.extend_from_slice(&objects);
    out.extend_from_slice(between);
    out.extend_from_slice(&page[body_end..]);
    Some(out)
}

/// A page script's global `var name`: Internet Explorer made it a script variable over the
/// window's `name`, Wine's script engine assigns the window's (a string): the High Score page's
/// `name[i]` were all undefined. Renamed `nAme`.
fn rename_name(page: &[u8]) -> Option<Vec<u8>> {
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    // the identifier `name` at `i`: not part of a longer word nor a property (`x.name`), and what
    // follows it
    let identifier = |i: usize| -> Option<&[u8]> {
        let before_ok = i == 0 || !(is_word(page[i - 1]) || page[i - 1] == b'.');
        let after = &page[i + 4..];
        (page[i..].starts_with(b"name") && before_ok && after.first().is_none_or(|&b| !is_word(b)))
            .then(|| &after[after.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(after.len())..])
    };
    let declared = (4..page.len().saturating_sub(4)).any(|i| {
        identifier(i).is_some() && page[..i].trim_ascii_end().ends_with(b"var") && page[i - 1].is_ascii_whitespace()
    });
    if !declared {
        return None;
    }
    let mut out = page.to_vec();
    for i in 0..page.len().saturating_sub(4) {
        // an indexing, or an assignment (not an HTML attribute `name="..."` nor a comparison)
        let renamed = match identifier(i) {
            Some([b'[', ..]) => true,
            Some([b'=', next, ..]) => !matches!(next, b'"' | b'\'' | b'='),
            _ => false,
        };
        if renamed {
            out[i + 1] = b'A';
        }
    }
    Some(out)
}

/// Page texts changed:
/// * Beach Head 2000's operator menu frames its navigation fills
///   (`frames.menu.navigate("machine.html")`): empty, Wine resolves that page against their
///   `about:blank` (Internet Explorer against the frame set's page) and shows "machine.html".
///   Given their first page as their source.
/// * Beach Head 2002's operator menu frames: its heading frame is also named "nav", the pages'
///   `window.parent.frames.nav` (the navigation frame, their scripts' shell) is the first of the
///   two for Wine's browser. Renamed "heading". Its help frame is empty as Beach Head 2000's (given
///   the stand-up cabinet's help page), whose page there, `helpSX.html`, is missing from the game:
///   its `helpPup.html`.
/// * Beach Head 2002's black screen page, which starts the game from its update timer then goes
///   to the high score page: Internet Explorer stopped its timers there, Wine's run once more
///   before the next page (the game started again). It starts the game once.
/// * Beach Head 2002's and Desert War's difficulty page, which picks its row from the
///   trackball's position since the page opened (a band of 30 per row, Easy first): the virtual
///   stick's steps (the shell's [`crate::turret`]) overshoot it. A step moves one row, kept on
///   the rows.
const TEXT_FIXES: &[(&[u8], &[u8])] = &[
    (b"<FRAME\t\t\t\t\t\tNAME=\"menu\"", b"<FRAME SRC=\"machine.html\" NAME=\"menu\""),
    (b"<FRAME\t\t\t\t\t\tNAME=\"help\"", b"<FRAME SRC=\"help.html\" NAME=\"help\""),
    (b"<FRAME SRC=\"heading.html\" NAME=\"nav\" ID=\"nav\"", b"<FRAME SRC=\"heading.html\" NAME=\"heading\" ID=\"heading\""),
    (b"<FRAME            NAME=\"help\"", b"<FRAME SRC=\"helpPup.html\" NAME=\"help\""),
    (b"help.navigate(\"helpSX.html\")", b"help.navigate(\"helpPup.html\")"),
    (b"var larsdelayed= 0;", b"var larsdelayed= 0, walStarted = 0;"),
    (b"\tif(larsdelayed==1)\r\n", b"\tif(larsdelayed==1 && !walStarted++)\r\n"),
    (
        b"function customPostUpdate()\r\n{\r\n  var item;\r\n  var itemu;\r\n\tif((menuMouseY > 0) && (menuMouseY<30))",
        b"var walY = 0;\r\nfunction customPostUpdate()\r\n{\r\n  var item;\r\n  var itemu;\r\n\
          \tif(menuMouseY != walY) {\r\n\
          \t\tNewMenu = Math.max(0, Math.min(MaxDiff - 1, NewMenu + (menuMouseY > walY ? 1 : -1)));\r\n\
          \t\tmenuMouseY = walY = NewMenu * 30 + 15;\r\n\
          \t}\r\n\
          \tif((menuMouseY > 0) && (menuMouseY<30))",
    ),
];

fn replace_text(page: &[u8]) -> Option<Vec<u8>> {
    replace_texts(page, TEXT_FIXES)
}

/// Native Windows: the black screen page's game start once ([`TEXT_FIXES`]'), Windows' browser
/// also ran its timer once more (the game started twice, 80 ms apart).
fn start_once(page: &[u8]) -> Option<Vec<u8>> {
    replace_texts(page, &TEXT_FIXES[5..7])
}

fn replace_texts(page: &[u8], fixes: &[(&[u8], &[u8])]) -> Option<Vec<u8>> {
    let mut out = page.to_vec();
    let mut changed = false;
    for (from, to) in fixes {
        if let Some(at) = out.windows(from.len()).position(|w| w == *from) {
            out.splice(at..at + from.len(), to.iter().copied());
            changed = true;
        }
    }
    changed.then_some(out)
}

/// The attract pages' `delete movieElem;` (a global `var`, once their movie stopped): Internet
/// Explorer kept the variable, Wine's script engine removes it, the pages' update timer then
/// fails on it ("undefined") and never leaves the page (a coin dropped in the attract movie).
/// Made a plain statement.
fn keep_movie(page: &[u8]) -> Option<Vec<u8>> {
    const FROM: &[u8] = b"delete movieElem;";
    const TO: &[u8] = b"movieElem;";
    let mut out = Vec::with_capacity(page.len());
    let mut rest = page;
    while let Some(at) = rest.windows(FROM.len()).position(|w| w == FROM) {
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(TO);
        rest = &rest[at + FROM.len()..];
    }
    (!out.is_empty()).then(|| [out.as_slice(), rest].concat())
}

/// A statement ending without its semicolon before a line starting with `++` / `--` (PGA TOUR's
/// first `custommenu.js`: `x = y` then `++n;`): JavaScript inserts the semicolon there, Wine's
/// script engine fails to parse the whole file. The semicolon added to the previous code line
/// (blank and `//` comment lines skipped).
fn restricted_increments(page: &[u8]) -> Option<Vec<u8>> {
    let mut lines: Vec<Vec<u8>> = page.split_inclusive(|&c| c == b'\n').map(<[u8]>::to_vec).collect();
    let trim = |l: &[u8]| -> Vec<u8> {
        let l = l.iter().copied().skip_while(|c| c.is_ascii_whitespace()).collect::<Vec<u8>>();
        let end = l.iter().rposition(|c| !c.is_ascii_whitespace()).map_or(0, |e| e + 1);
        l[..end].to_vec()
    };
    let mut changed = false;
    for i in 1..lines.len() {
        let line = trim(&lines[i]);
        if !(line.starts_with(b"++") || line.starts_with(b"--")) {
            continue;
        }
        let Some(prev) = (0..i).rev().find(|&j| {
            let t = trim(&lines[j]);
            !t.is_empty() && !t.starts_with(b"//")
        }) else {
            continue;
        };
        let code = trim(&lines[prev]);
        if code.last().is_some_and(|c| b";{}(,:".contains(c)) {
            continue;
        }
        // the semicolon before the line's end (and its \r)
        let at = lines[prev].iter().rposition(|c| !c.is_ascii_whitespace()).map_or(0, |e| e + 1);
        lines[prev].insert(at, b';');
        changed = true;
    }
    changed.then(|| lines.concat())
}

/// The pages' sounds, `<EMBED SRC="x.wav" NAME="sound_button">` played with
/// `document.sound_button.play();`: Internet Explorer's media plug-in, none in Wine's browser (the
/// call throws, PGA TOUR's first menus stopped their update before reading the buttons). The calls
/// made `try { document.x.play(); } catch (e) {}` (no sound).
fn guard_sounds(page: &[u8]) -> Option<Vec<u8>> {
    const START: &[u8] = b"document.";
    const END: &[u8] = b".play();";
    let mut out = Vec::with_capacity(page.len());
    let mut rest = page;
    let mut changed = false;
    while let Some(at) = rest.windows(START.len()).position(|w| w == START) {
        let name_len = rest[at + START.len()..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_').count();
        let after = at + START.len() + name_len;
        if name_len > 0 && rest[after..].starts_with(END) {
            out.extend_from_slice(&rest[..at]);
            out.extend_from_slice(b"try { ");
            out.extend_from_slice(&rest[at..after + END.len()]);
            out.extend_from_slice(b" } catch (e) {}");
            rest = &rest[after + END.len()..];
            changed = true;
        } else {
            out.extend_from_slice(&rest[..at + START.len()]);
            rest = &rest[at + START.len()..];
        }
    }
    out.extend_from_slice(rest);
    changed.then_some(out)
}

/// A script fixed for Wine's browser: [`keep_movie`], [`restricted_increments`], [`guard_sounds`].
fn fix_script(page: &[u8]) -> Option<Vec<u8>> {
    let mut fixed: Option<Vec<u8>> = None;
    for fix in [keep_movie, restricted_increments, guard_sounds] {
        if let Some(f) = fix(fixed.as_deref().unwrap_or(page)) {
            fixed = Some(f);
        }
    }
    fixed
}

/// The page fixed for Wine's browser: [`fix_body`], [`rename_name`], [`replace_text`],
/// [`keep_movie`], [`restricted_increments`], [`guard_sounds`].
fn fix_page(page: &[u8]) -> Option<Vec<u8>> {
    let mut fixed: Option<Vec<u8>> = None;
    for fix in [fix_body, rename_name, replace_text, keep_movie, restricted_increments, guard_sounds] {
        if let Some(f) = fix(fixed.as_deref().unwrap_or(page)) {
            fixed = Some(f);
        }
    }
    fixed
}

/// Native Windows: the shell's 640x480 pages zoomed to the window (gamescope scaled the whole
/// 640x480 window on Linux): a style block before the head's end, the page's background black.
/// `None` when the zoom is 1 or less.
fn zoom_page(page: &[u8], zoom: f32) -> Option<Vec<u8>> {
    if zoom <= 1.0 {
        return None;
    }
    // (no scroll bars: the zoomed page and its margin a little larger than the window)
    let style = format!("<style>html{{background:#000;overflow:hidden}} body{{zoom:{:.0}%;overflow:hidden}}</style>", zoom * 100.0);
    let lower = page.to_ascii_lowercase();
    let at = lower.windows(7).position(|w| w == b"</head>").or_else(|| lower.windows(5).position(|w| w == b"<body"))?;
    let mut fixed = page[..at].to_vec();
    fixed.extend_from_slice(style.as_bytes());
    fixed.extend_from_slice(&page[at..]);
    Some(fixed)
}

/// The zoom of the shell's 640x480 pages in its window: the window sizing's picture (the
/// `aspect` window of the launcher's gamescope rule), else the screen.
fn shell_zoom() -> f32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN) as f32, GetSystemMetrics(SM_CYSCREEN) as f32) };
    (sw / 640.0).min(sh / 480.0)
}

/// Native Windows' page fix: [`zoom_page`] at [`shell_zoom`].
fn zoom_shell_page(page: &[u8]) -> Option<Vec<u8>> {
    zoom_page(page, shell_zoom())
}

/// Native Windows: the pages' absolute paths to the cabinet's `C:` folders
/// (`"C:\\MULTIGAME_shell\\shell\\"`, `"c:/bh2002_shell/"`: Beach Head 2002's difficulty and
/// game pages) given as the folders `redirect` gives them (the image's `\\mount\z\...`), in the
/// separators the text used. Wine's `C:` holds these folders; Windows' browser reads its pages
/// itself, "Can't reach this page" there.
fn windows_paths_with(page: &[u8], redirect: &dyn Fn(&str) -> Option<String>) -> Option<Vec<u8>> {
    let is_name = |c: u8| c.is_ascii_alphanumeric() || b"_-.".contains(&c);
    let mut out = Vec::with_capacity(page.len());
    let mut changed = false;
    let mut i = 0;
    while i < page.len() {
        let drive = (page[i] | 0x20) == b'c' && page.get(i + 1) == Some(&b':') && (i == 0 || !is_name(page[i - 1]));
        // the separator: an escaped backslash (a script's string), a slash or a backslash
        let sep: &[u8] = match &page[(i + 2).min(page.len())..] {
            _ if !drive => b"",
            [b'\\', b'\\', ..] => b"\\\\",
            [b'/', ..] => b"/",
            [b'\\', ..] => b"\\",
            _ => b"",
        };
        if !sep.is_empty() {
            let start = i + 2 + sep.len();
            let len = page[start..].iter().take_while(|&&c| is_name(c)).count();
            let folder = std::str::from_utf8(&page[start..start + len]).unwrap_or("");
            if let Some(target) = (len > 0).then(|| redirect(&format!("C:\\{folder}"))).flatten() {
                let target = match sep {
                    b"/" => target.replace('\\', "/"),
                    b"\\\\" => target.replace('\\', "\\\\"),
                    _ => target,
                };
                out.extend_from_slice(target.as_bytes());
                i = start + len;
                changed = true;
                continue;
            }
        }
        out.push(page[i]);
        i += 1;
    }
    changed.then_some(out)
}

/// [`windows_paths_with`] the payload's drive redirect (a folder it moves to another path).
fn windows_paths(page: &[u8]) -> Option<Vec<u8>> {
    windows_paths_with(page, &|folder| {
        let to = wal_payload_common::drive::redirected(folder);
        (!to.eq_ignore_ascii_case(folder)).then_some(to)
    })
}

/// Native Windows' page or script fixes: [`guard_sounds`] (no media plug-in for the pages'
/// `<EMBED>` sounds: PGA TOUR's menus stopped on "Object doesn't support property or method
/// 'play'"), [`windows_paths`], and for a page [`start_once`] and [`zoom_shell_page`].
fn fix_windows(page: &[u8], html: bool) -> Option<Vec<u8>> {
    let mut fixed: Option<Vec<u8>> = None;
    let fixes: &[fn(&[u8]) -> Option<Vec<u8>>] = if html { &[guard_sounds, windows_paths, start_once, zoom_shell_page] } else { &[guard_sounds, windows_paths] };
    for fix in fixes {
        if let Some(f) = fix(fixed.as_deref().unwrap_or(page)) {
            fixed = Some(f);
        }
    }
    fixed
}

fn fix_windows_page(page: &[u8]) -> Option<Vec<u8>> {
    fix_windows(page, true)
}

fn fix_windows_script(page: &[u8]) -> Option<Vec<u8>> {
    fix_windows(page, false)
}

/// urlmon's `CreateFileW`: a shell page [`fix_page`] changes, or script [`fix_script`] changes, is
/// served from a fixed copy (native Windows: a page [`zoom_shell_page`] zooms).
unsafe extern "system" fn create_file(name: *const u16, access: u32, share: u32, sa: usize, disposition: u32, flags: u32, template: usize) -> usize {
    let orig: CreateFileW = unsafe { std::mem::transmute(ORIG_CREATE_FILE.load(Ordering::Relaxed)) };
    if let Some(copy) = fixed_copy(&wide_str(name)) {
        const FILE_SHARE_DELETE: u32 = 4;
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        return unsafe {
            orig(copy.as_ptr(), access, share | FILE_SHARE_DELETE, sa, disposition, flags | FILE_FLAG_DELETE_ON_CLOSE, template)
        };
    }
    if let Some(unc) = on_unc_host(&wide_str(name)) {
        if let Some(copy) = fixed_copy(&unc) {
            const FILE_SHARE_DELETE: u32 = 4;
            const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
            return unsafe {
                orig(copy.as_ptr(), access, share | FILE_SHARE_DELETE, sa, disposition, flags | FILE_FLAG_DELETE_ON_CLOSE, template)
            };
        }
        return unsafe { orig(wide(&unc).as_ptr(), access, share, sa, disposition, flags, template) };
    }
    let h = unsafe { orig(name, access, share, sa, disposition, flags, template) };
    if h == usize::MAX {
        log_failed_open(name);
    }
    h
}

/// The UNC host of the image the shell's pages come from (`\\mount`), from their first fixed
/// copy.
static UNC_HOST: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Native Windows: a path rooted without its drive nor host (`/z/MULTIGAME_shell/shell/menu.js`),
/// as the browser makes a page's `..\..\..\MULTIGAME_shell\shell\menu.js` climbing out of its
/// `\\mount\z\BH2002_SHELL\shell\...` folder (the cabinet's `C:\`): on [`UNC_HOST`].
fn on_unc_host(path: &str) -> Option<String> {
    let b = path.as_bytes();
    let rooted = matches!(b.first(), Some(b'/' | b'\\')) && !matches!(b.get(1), Some(b'/' | b'\\'));
    if !rooted || wal_payload_common::registry::under_wine() {
        return None;
    }
    let unc = format!("{}{}", UNC_HOST.get()?, path.replace('/', "\\"));
    log_once(&format!("beachhead: {path} read as {unc}"));
    Some(unc)
}

fn log_once(line: &str) {
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap();
    if !seen.iter().any(|s| s == line) {
        log!("{line}");
        seen.push(line.to_string());
    }
}

/// A file the browser could not open (a page "Can't reach this page"), logged once per path.
fn log_failed_open(name: *const u16) {
    let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
    let path = wide_str(name);
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap();
    if !seen.contains(&path) {
        log!("beachhead: the browser could not open {path} (error {error})");
        seen.push(path);
    }
    drop(seen);
    unsafe { windows_sys::Win32::Foundation::SetLastError(error) };
}

/// urlmon's `CreateFile2` (Windows 10/11's file protocol): [`create_file`]'s copies, opened
/// with `CreateFileW` (deleted once read).
unsafe extern "system" fn create_file2(name: *const u16, access: u32, share: u32, disposition: u32, params: usize) -> usize {
    let orig: unsafe extern "system" fn(*const u16, u32, u32, u32, usize) -> usize =
        unsafe { std::mem::transmute(ORIG_CREATE_FILE2.load(Ordering::Relaxed)) };
    let unc = on_unc_host(&wide_str(name)).map(|u| wide(&u));
    let name = unc.as_ref().map_or(name, |w| w.as_ptr());
    if let Some(copy) = fixed_copy(&wide_str(name)) {
        const FILE_SHARE_DELETE: u32 = 4;
        const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        return unsafe {
            windows_sys::Win32::Storage::FileSystem::CreateFileW(
                copy.as_ptr(),
                access,
                share | FILE_SHARE_DELETE,
                std::ptr::null(),
                disposition,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_DELETE_ON_CLOSE,
                std::ptr::null_mut(),
            )
        } as usize;
    }
    let h = unsafe { orig(name, access, share, disposition, params) };
    if h == usize::MAX {
        log_failed_open(name);
    }
    h
}

/// A shell page [`fix_page`] changes, or script [`fix_script`] changes (native Windows: a page
/// [`zoom_shell_page`] zooms): the path of its fixed copy (NUL-terminated).
fn fixed_copy(path: &str) -> Option<Vec<u16>> {
    let lower = path.to_ascii_lowercase();
    // (a fixed copy itself, opened by another of the browser's modules)
    if lower.rsplit(['\\', '/']).next().is_some_and(|f| f.starts_with("wal-shell-")) {
        return None;
    }
    let wine = wal_payload_common::registry::under_wine();
    let fix: fn(&[u8]) -> Option<Vec<u8>> = if lower.ends_with(".html") || lower.ends_with(".htm") {
        if wine { fix_page } else { fix_windows_page }
    } else if lower.ends_with(".js") {
        if wine { fix_script } else { fix_windows_script }
    } else {
        return None;
    };
    if let Some(host) = path.strip_prefix("\\\\").and_then(|p| p.split(['\\', '/']).next()) {
        let _ = UNC_HOST.set(format!("\\\\{host}"));
    }
    let fixed = fix(&std::fs::read(path).ok()?)?;
    // a copy per read (the browser reads a page twice, the first copy still open), deleted
    // once read
    static COPIES: AtomicUsize = AtomicUsize::new(0);
    let file = path.rsplit(['\\', '/']).next().unwrap_or("page.html");
    let n = COPIES.fetch_add(1, Ordering::Relaxed);
    let copy = std::env::temp_dir().join(format!("wal-shell-{}-{n}-{file}", std::process::id()));
    std::fs::write(&copy, fixed).ok()?;
    log!("beachhead: {path}: fixed");
    Some(wide(&copy.to_string_lossy()))
}

fn c_str(p: *const u8) -> String {
    if p.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(p.cast()) }.to_string_lossy().into_owned() }
}

/// The payload's own path.
pub(crate) fn payload_path() -> String {
    let mut buf = [0u16; 260];
    let n = unsafe { GetModuleFileNameW(PAYLOAD.load(Ordering::Relaxed) as HINSTANCE, buf.as_mut_ptr(), 260) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// The game's command line through `wal-loader`, from the shell's `CreateProcessA(app, cmd)`:
/// `None` for another program.
pub(crate) fn loader_command(app: &str, cmd: &str, payload: &str) -> Option<String> {
    let exe = if app.is_empty() { cmd.split_whitespace().next().unwrap_or("").trim_matches('"') } else { app };
    let lower = exe.to_ascii_lowercase();
    if !["beach16.exe", "bh2.exe", "desertwar.exe", "sin.exe", "hgx.exe", "vpinball.exe", "pga_tour_golf.exe", "tw2002.exe"].iter().any(|game| lower.ends_with(game)) {
        return None;
    }
    // the arguments: the command line without the program when it starts with it
    let args = cmd.trim_start();
    let args = match args.strip_prefix('"') {
        Some(quoted) if quoted.to_ascii_lowercase().starts_with(&exe.to_ascii_lowercase()) => quoted[exe.len()..].trim_start_matches('"'),
        _ if args.to_ascii_lowercase().starts_with(&exe.to_ascii_lowercase()) => &args[exe.len()..],
        _ => args,
    };
    let dir = payload.rsplit_once('\\').map_or("", |(d, _)| d);
    Some(format!("\"{dir}\\wal-loader.exe\" \"{payload}\" \"{}\" {}", on_windows_drive(&exe.replace('/', "\\")), args.trim()))
}

/// Native Windows: `path` through the drive redirect (`wal-loader` and the game's start get no
/// redirect: Beach Head 2002's `C:/Orion/bh2002/BH2.exe` from the shell's registry, its folder
/// `c:\orion\bh2002`). Wine has these folders on its `C:`.
fn on_windows_drive(path: &str) -> String {
    if wal_payload_common::registry::under_wine() {
        return path.to_string();
    }
    wal_payload_common::drive::redirected(path)
}

/// The shell control's `CreateProcessA`: the game started through `wal-loader`, in its own folder.
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn create_process(
    app: *const u8,
    cmd: *mut u8,
    pa: usize,
    ta: usize,
    inherit: i32,
    flags: u32,
    env: usize,
    dir: *const u8,
    si: usize,
    pi: usize,
) -> i32 {
    type CreateProcessA = unsafe extern "system" fn(*const u8, *mut u8, usize, usize, i32, u32, usize, *const u8, usize, usize) -> i32;
    let orig: CreateProcessA = unsafe { std::mem::transmute(ORIG_CREATE_PROCESS.load(Ordering::Relaxed)) };
    let (app_s, cmd_s, dir_s) = (c_str(app), c_str(cmd), c_str(dir));
    log!("beachhead: the shell starts {app_s:?} {cmd_s:?} in {dir_s:?}");
    let Some(mut command) = loader_command(&app_s, &cmd_s, &payload_path()) else {
        return unsafe { orig(app, cmd, pa, ta, inherit, flags, env, dir, si, pi) };
    };
    // the VR pods' games and PGA TOUR's first edition: the loader (a console program) without a
    // console window over the frontend; SiN with its renderer's library
    let flags = match crate::sin::pod_game(&app_s, &cmd_s) {
        Some(game) => {
            if game == "sin.exe" {
                command.push_str(crate::sin::EXTRA_ARGS);
            }
            flags | windows_sys::Win32::System::Threading::CREATE_NO_WINDOW
        }
        None if command.to_ascii_lowercase().contains("tw2002.exe") => flags | windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
        None => flags,
    };
    let exe = if app_s.is_empty() { cmd_s.split_whitespace().next().unwrap_or("").trim_matches('"').to_string() } else { app_s };
    let folder = if dir_s.is_empty() { exe.replace('/', "\\").rsplit_once('\\').map_or(String::new(), |(d, _)| d.to_string()) } else { dir_s };
    let folder = on_windows_drive(&folder);
    log!("beachhead: {command} (in {folder})");
    let mut command = std::ffi::CString::new(command).unwrap_or_default().into_bytes_with_nul();
    let folder = std::ffi::CString::new(folder).unwrap_or_default();
    let ok = unsafe { orig(std::ptr::null(), command.as_mut_ptr(), pa, ta, inherit, flags, env, folder.as_ptr().cast(), si, pi) };
    if ok == 0 {
        log!("beachhead: the game did not start (error {})", unsafe { windows_sys::Win32::Foundation::GetLastError() });
    }
    ok
}

/// The multigame shell control's license check, `int check(const char *game)` (`MgWtf`, the
/// script's, returns it; `ExecDir` runs the game only when it is 1, else disables it): 1,
/// `MC_MATCHED` (the game's code found and matching the dongle).
unsafe extern "C" fn license(game: *const u8) -> i32 {
    static LOGGED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let game = c_str(game);
    if let Ok(mut logged) = LOGGED.lock()
        && !logged.contains(&game)
    {
        log!("beachhead: license of {game:?} valid");
        logged.push(game);
    }
    1
}

/// The address an incremental linking thunk (`jmp rel32`) at `at` jumps to, `at` when not one.
fn follow_jump(at: usize) -> usize {
    if unsafe { *(at as *const u8) } == 0xE9 { at + 5 + unsafe { ((at + 1) as *const i32).read_unaligned() } as usize } else { at }
}

/// The license check of the shell control `module`: the function its `MgWtf` dispatch method
/// (found in its MFC dispatch map: name, DISPID_UNKNOWN, parameters, return type, function)
/// calls first, through its thunk. `None` without one (Beach Head 2000's control).
fn license_thunk(module: usize) -> Option<usize> {
    let size = unsafe {
        let nt = module + ((module + 0x3c) as *const u32).read_unaligned() as usize;
        ((nt + 0x50) as *const u32).read_unaligned() as usize
    };
    let image = unsafe { std::slice::from_raw_parts(module as *const u8, size) };
    let name = image.windows(6).position(|w| w == b"MgWtf\0")?;
    let word = |i: usize| u32::from_le_bytes([image[i], image[i + 1], image[i + 2], image[i + 3]]) as usize;
    let entry = (0..size.saturating_sub(20)).step_by(4).find(|&i| word(i) == module + name && word(i + 4) == u32::MAX as usize)?;
    let method = follow_jump(word(entry + 16));
    // its first call to a thunk (the prologue only fills its frame)
    (method..method + 0x60).find_map(|at| {
        if unsafe { *(at as *const u8) } != 0xE8 {
            return None;
        }
        let target = at + 5 + unsafe { ((at + 1) as *const i32).read_unaligned() } as usize;
        (target > module && target < module + size && unsafe { *(target as *const u8) } == 0xE9).then_some(target)
    })
}

/// The thunk at `at` made a jump to `function`.
fn patch_jump(at: usize, function: usize) {
    unsafe {
        let mut old = 0;
        VirtualProtect(at as _, 5, PAGE_EXECUTE_READWRITE, &mut old);
        ((at + 1) as *mut i32).write_unaligned(function.wrapping_sub(at + 5) as i32);
        VirtualProtect(at as _, 5, old, &mut old);
    }
}

/// `OleInitialize`: the frontend's OLE, then the pages' controls and their reads, the shell
/// control's controls and game start.
unsafe extern "system" fn ole_initialize(reserved: usize) -> i32 {
    let orig: unsafe extern "system" fn(usize) -> i32 = unsafe { std::mem::transmute(ORIG_OLE_INITIALIZE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(reserved) };
    crate::beachhead_save::init();
    crate::amovie::register();
    crate::gvrnet::register();
    // urlmon's file reads (Windows 10/11's urlmon imports them from the api set)
    let urlmon = unsafe { LoadLibraryW(wide("urlmon.dll").as_ptr()) } as usize;
    if urlmon != 0
        && let Some(o) = ["kernel32.dll", "api-ms-win-core-file-l1-1-0.dll"]
            .into_iter()
            .find_map(|dll| unsafe { iat::hook_module(urlmon, dll, "CreateFileW", create_file as *const () as usize) })
    {
        ORIG_CREATE_FILE.store(o, Ordering::Relaxed);
    }
    // (and its CreateFile2: Windows 10/11's file protocol, the pages never zoomed otherwise)
    if urlmon != 0
        && let Some(o) = unsafe { iat::hook_module(urlmon, "api-ms-win-core-file-l1-2-0.dll", "CreateFile2", create_file2 as *const () as usize) }
    {
        ORIG_CREATE_FILE2.store(o, Ordering::Relaxed);
    }
    // native Windows: the browser's other modules read the pages' scripts again (mshtml, its
    // script engines, the cache: PGA TOUR's menus ran the unfixed menu.js)
    if !wal_payload_common::registry::under_wine() {
        for name in ["wininet.dll", "iertutil.dll", "ieframe.dll", "mshtml.dll", "jscript.dll", "jscript9.dll"] {
            let module = unsafe { LoadLibraryW(wide(name).as_ptr()) } as usize;
            if module == 0 {
                continue;
            }
            for dll in ["kernel32.dll", "api-ms-win-core-file-l1-1-0.dll"] {
                if let Some(o) = unsafe { iat::hook_module(module, dll, "CreateFileW", create_file as *const () as usize) }
                    && o != create_file as *const () as usize
                    && ORIG_CREATE_FILE.load(Ordering::Relaxed) == 0
                {
                    ORIG_CREATE_FILE.store(o, Ordering::Relaxed);
                }
            }
            for dll in ["kernel32.dll", "api-ms-win-core-file-l1-2-0.dll"] {
                if let Some(o) = unsafe { iat::hook_module(module, dll, "CreateFile2", create_file2 as *const () as usize) }
                    && o != create_file2 as *const () as usize
                    && ORIG_CREATE_FILE2.load(Ordering::Relaxed) == 0
                {
                    ORIG_CREATE_FILE2.store(o, Ordering::Relaxed);
                }
            }
        }
    }
    // the control the pages create later (the same module)
    let control = unsafe { LoadLibraryW(wide(&wal_payload_common::drive::redirected("C:\\Orion\\ShellControl.ocx")).as_ptr()) } as usize;
    if control == 0 {
        log!("beachhead: no C:\\Orion\\ShellControl.ocx");
        return hr;
    }
    // native Windows: the game's hooks in it too (its registry calls redirected); Wine runs it
    // as before
    if !wal_payload_common::registry::under_wine() {
        wal_payload_common::late_hooks::adopt(control);
    }
    crate::beachhead_io::hook(control);
    crate::pga::hook_control(control);
    if let Some(thunk) = license_thunk(control) {
        patch_jump(thunk, license as *const () as usize);
        log!("beachhead: multigame shell licenses (check at {thunk:#x})");
    }
    if let Some(o) = unsafe { iat::hook_module(control, "kernel32.dll", "CreateProcessA", create_process as *const () as usize) } {
        ORIG_CREATE_PROCESS.store(o, Ordering::Relaxed);
    }
    hr
}

/// The game started with the payload by the frontend `module`'s `CreateProcessA` (SiN's
/// frontend, `sin.rs`).
pub(crate) fn hook_game_start(module: usize) {
    if let Some(o) = unsafe { iat::hook_module(module, "kernel32.dll", "CreateProcessA", create_process as *const () as usize) } {
        ORIG_CREATE_PROCESS.store(o, Ordering::Relaxed);
    }
}

pub(crate) fn init(module: HINSTANCE) {
    PAYLOAD.store(module as usize, Ordering::Relaxed);
    match crate::frontend_fit::exe_name().as_str() {
        "univershell.exe" => {
            if let Some(o) = unsafe { iat::hook("ole32.dll", "OleInitialize", ole_initialize as *const () as usize) } {
                ORIG_OLE_INITIALIZE.store(o, Ordering::Relaxed);
            }
            crate::beachhead_io::filter_messages();
            crate::beachhead_io::watch_coins();
            if !wal_payload_common::registry::under_wine() {
                std::thread::spawn(fit_browser);
                // the 4:3 window's sides black, not the desktop (gamescope's on Linux)
                wal_payload_common::bezel::black_strips();
            }
            log!("beachhead: frontend");
        }
        "beach16.exe" | "bh2.exe" | "desertwar.exe" => {
            let exe = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
            crate::beachhead_io::hook(exe);
            crate::beachhead_io::filter_messages();
            log!("beachhead: game");
        }
        _ => {}
    }
}

/// Native Windows: the shell's browser (its `Shell Embedding`, `Shell DocObject View` and
/// `Internet Explorer_Server` windows) kept over its window's whole client area, made
/// screen-sized: it stayed at the shell's own size, the zoomed pages ([`zoom_shell_page`]) in
/// it with scroll bars (Beach Head, PGA TOUR's course movies).
fn fit_browser() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, EnumWindows, GetClassNameW, GetClientRect, GetParent, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
        SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
    };
    unsafe extern "system" fn child(hwnd: HWND, top: LPARAM) -> i32 {
        let mut class = [0u16; 64];
        let n = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
        let class = String::from_utf16_lossy(&class[..n]);
        if !matches!(class.as_str(), "Shell Embedding" | "Shell DocObject View" | "Internet Explorer_Server") {
            return 1;
        }
        // its parent's client: the top-level window's, then the embedding's own
        let parent = unsafe { GetParent(hwnd) };
        let parent = if parent.is_null() { top as HWND } else { parent };
        let (mut area, mut now) = (RECT { left: 0, top: 0, right: 0, bottom: 0 }, RECT { left: 0, top: 0, right: 0, bottom: 0 });
        unsafe {
            GetClientRect(parent, &mut area);
            GetWindowRect(hwnd, &mut now);
        }
        let (w, h) = (area.right, area.bottom);
        if w > 0 && h > 0 && (now.right - now.left != w || now.bottom - now.top != h) {
            unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
            log!("beachhead: browser window {class} {}x{} -> {w}x{h}", now.right - now.left, now.bottom - now.top);
        }
        1
    }
    unsafe extern "system" fn top(hwnd: HWND, _: LPARAM) -> i32 {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == std::process::id() && unsafe { IsWindowVisible(hwnd) } != 0 {
            unsafe { EnumChildWindows(hwnd, Some(child), hwnd as LPARAM) };
        }
        1
    }
    loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        unsafe { EnumWindows(Some(top), 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_name_renamed() {
        let page = b"<script>var\tname = new Array();\nname[0] = x.name; f(name[1]);</script><input name=\"a\">";
        let fixed = String::from_utf8(rename_name(page).unwrap()).unwrap();
        assert_eq!(fixed, "<script>var\tnAme = new Array();\nnAme[0] = x.name; f(nAme[1]);</script><input name=\"a\">");
        assert!(rename_name(b"<input name=\"a\"> var x = y.name;").is_none());
    }

    #[test]
    fn game_through_loader() {
        let payload = "C:\\Orion\\USBIOExtreme.dll";
        let expected = "\"C:\\Orion\\wal-loader.exe\" \"C:\\Orion\\USBIOExtreme.dll\" \"C:\\Orion\\BH2K\\Beach16.exe\" console conval 0";
        assert_eq!(loader_command("C:/Orion/BH2K/Beach16.exe", "console conval 0", payload).unwrap(), expected);
        assert_eq!(loader_command("", "\"C:/Orion/BH2K/Beach16.exe\" console conval 0", payload).unwrap(), expected);
        assert_eq!(loader_command("C:/Orion/BH2K/Beach16.exe", "C:/Orion/BH2K/Beach16.exe console conval 0", payload).unwrap(), expected);
        assert_eq!(
            loader_command("C:/Orion/bh2002/BH2.exe", "-console -freeplay", payload).unwrap(),
            "\"C:\\Orion\\wal-loader.exe\" \"C:\\Orion\\USBIOExtreme.dll\" \"C:\\Orion\\bh2002\\BH2.exe\" -console -freeplay"
        );
        assert!(loader_command("C:/Windows/notepad.exe", "", payload).is_none());
    }

    #[test]
    fn body_after_head() {
        let page = b"<head><script>// <body onload='x()'>\n</script><object id=a></object></head><style></style><body onload='y()'>z";
        let fixed = String::from_utf8(fix_body(page).unwrap()).unwrap();
        assert_eq!(fixed, "<head><script>// <body onload='x()'>\n</script></head><body onload='y()'><object id=a></object><style></style>z");
    }

    #[test]
    fn body_start_fixed() {
        let fix_page = fix_body;
        let page = b"<html><head><object id=a><param></object>\n<script>x</script></head>\n<style>s</style>\n-->\n<body onload='f()'>text</body>";
        let fixed = String::from_utf8(fix_page(page).unwrap()).unwrap();
        assert_eq!(
            fixed,
            "<html><head>\n<script>x</script></head><body onload='f()'><object id=a><param></object>\n<style>s</style>\n-->\ntext</body>"
        );
        assert!(fix_page(b"<html><head><title>t</title></head>\n<body><object></object></body>").is_none());
    }

    #[test]
    fn black_screen_starts_once() {
        assert!(TEXT_FIXES[5].0.starts_with(b"var larsdelayed") && TEXT_FIXES[6].0.starts_with(b"\tif(larsdelayed"));
        let fixed = start_once(b"var larsdelayed= 0;\r\n\tif(larsdelayed==1)\r\n").unwrap();
        assert_eq!(fixed, b"var larsdelayed= 0, walStarted = 0;\r\n\tif(larsdelayed==1 && !walStarted++)\r\n");
    }

    #[test]
    fn cabinet_paths_through_the_redirect() {
        let redirect = |f: &str| f.eq_ignore_ascii_case("C:\\MULTIGAME_shell").then(|| "\\\\mount\\z\\MULTIGAME_SHELL".to_string());
        let fix = |s: &str| windows_paths_with(s.as_bytes(), &redirect).map(|v| String::from_utf8(v).unwrap());
        assert_eq!(
            fix(r#"var B = "C:\\MULTIGAME_shell\\shell\\";"#).unwrap(),
            r#"var B = "\\\\mount\\z\\MULTIGAME_SHELL\\shell\\";"#
        );
        assert_eq!(fix("x = 'c:/multigame_shell/a.html'").unwrap(), "x = '//mount/z/MULTIGAME_SHELL/a.html'");
        assert_eq!(fix(r"<img src=C:\MULTIGAME_shell\a.jpg>").unwrap(), r"<img src=\\mount\z\MULTIGAME_SHELL\a.jpg>");
        assert!(fix("c:/other_shell/x.html").is_none());
        assert!(fix("abc:/MULTIGAME_shell").is_none());
    }

    #[test]
    fn shell_pages_zoomed() {
        let page = b"<html><head><title>t</title></head><body>x</body></html>";
        let z = String::from_utf8(zoom_page(page, 2.25).unwrap()).unwrap();
        assert_eq!(z, "<html><head><title>t</title><style>html{background:#000;overflow:hidden} body{zoom:225%;overflow:hidden}</style></head><body>x</body></html>");
        let z = String::from_utf8(zoom_page(b"<BODY>x</BODY>", 1.5).unwrap()).unwrap();
        assert!(z.starts_with("<style>") && z.ends_with("<BODY>x</BODY>"));
        assert!(zoom_page(page, 1.0).is_none());
        assert!(zoom_page(b"no tags", 2.0).is_none());
    }

    #[test]
    fn movie_kept() {
        let fixed = restricted_increments(b"\tx = y\r\n\t// c\r\n\r\n\t++n;\r\n\ta = b;\r\n\t++m;\r\n").unwrap();
        assert_eq!(fixed, b"\tx = y;\r\n\t// c\r\n\r\n\t++n;\r\n\ta = b;\r\n\t++m;\r\n");
        assert!(restricted_increments(b"i = 0;\n++i;\n").is_none());
        let fixed = guard_sounds(b"if(document.sound_button)\r\n\t\tdocument.sound_button.play();\r\n").unwrap();
        assert_eq!(fixed, b"if(document.sound_button)\r\n\t\ttry { document.sound_button.play(); } catch (e) {}\r\n");
        let fixed = keep_movie(b"delete movieElem;\r\n\tif(x)\r\n\t\tdelete movieElem;").unwrap();
        assert_eq!(fixed, b"movieElem;\r\n\tif(x)\r\n\t\tmovieElem;");
        assert!(keep_movie(b"movieElem.Stop();").is_none());
    }
}
