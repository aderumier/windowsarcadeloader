//! Silent Scope: Bone Eater's text with its transparency under Wine. gamendd.dll draws each text
//! into a 32-bit bitmap of its own (`CreateCompatibleBitmap`): the bitmap filled white
//! (`GdipFillRectangle`), then the text's path filled and outlined by GDI+ on the bitmap's DC (`GdipCreateFromHDC`),
//! and its pixels read back (`GetDIBits`) straight into a texture, its alpha as they are. On
//! Windows the pixels GDI+ draws come out opaque and GDI's fill transparent: only the text
//! shows. Wine's GDI+ on a DC leaves every alpha 0: no text at all (an alpha made from the colors
//! cannot tell the white text from the white fill).
//!
//! The game's bitmaps are made DIB sections (32 bits, top-down: their pixels the payload's to
//! reach), and a GDI+ `Graphics` asked for the DC of one draws into a GDI+ bitmap on those very
//! pixels (32bppARGB: GDI's fill is alpha 0, the text drawn over it with its coverage as alpha).

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::{iat, log};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, DIBSECTION, GetCurrentObject, GetObjectW, HBITMAP, HDC, OBJ_BITMAP,
};

type P = *mut c_void;

static CREATE_BITMAP: AtomicUsize = AtomicUsize::new(0);
static CREATE_FROM_HDC: AtomicUsize = AtomicUsize::new(0);
static DELETE_GRAPHICS: AtomicUsize = AtomicUsize::new(0);
static CREATE_BITMAP_SCAN0: AtomicUsize = AtomicUsize::new(0);
static IMAGE_GRAPHICS: AtomicUsize = AtomicUsize::new(0);
static DISPOSE_IMAGE: AtomicUsize = AtomicUsize::new(0);
static FILL_RECTANGLE: AtomicUsize = AtomicUsize::new(0);
static GRAPHICS_CLEAR: AtomicUsize = AtomicUsize::new(0);
/// The `Graphics` made on a GDI+ bitmap of the payload's, with that bitmap (disposed with it)
/// and its size.
static IMAGES: Mutex<Vec<(usize, usize, i32, i32)>> = Mutex::new(Vec::new());

/// PixelFormat32bppARGB.
const ARGB: i32 = 0x26200a;

/// gamendd.dll's copy at `game`: its bitmaps and its GDI+ DC graphics (each copy: the game loads
/// it twice).
pub(crate) fn install(game: usize) {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    let gdiplus = unsafe { GetModuleHandleA(c"gdiplus.dll".as_ptr().cast()) };
    if gdiplus.is_null() {
        log!("ndd text: gdiplus.dll not loaded");
        return;
    }
    for (name, slot) in [(c"GdipCreateBitmapFromScan0", &CREATE_BITMAP_SCAN0), (c"GdipGetImageGraphicsContext", &IMAGE_GRAPHICS), (c"GdipDisposeImage", &DISPOSE_IMAGE), (c"GdipGraphicsClear", &GRAPHICS_CLEAR)] {
        match unsafe { GetProcAddress(gdiplus, name.as_ptr().cast()) } {
            Some(f) => slot.store(f as usize, Ordering::Relaxed),
            None => return,
        }
    }
    let hooks: [(&str, &str, usize, &AtomicUsize); 4] = [
        ("gdiplus.dll", "GdipFillRectangle", fill_rectangle as *const () as usize, &FILL_RECTANGLE),
        ("gdi32.dll", "CreateCompatibleBitmap", create_compatible_bitmap as *const () as usize, &CREATE_BITMAP),
        ("gdiplus.dll", "GdipCreateFromHDC", create_from_hdc as *const () as usize, &CREATE_FROM_HDC),
        ("gdiplus.dll", "GdipDeleteGraphics", delete_graphics as *const () as usize, &DELETE_GRAPHICS),
    ];
    for (dll, name, hook, orig) in hooks {
        match unsafe { iat::hook_module(game, dll, name, hook) } {
            Some(o) => orig.store(o, Ordering::Relaxed),
            None => log!("ndd text: {name} import not found"),
        }
    }
}

/// `CreateCompatibleBitmap`: a 32-bit top-down DIB section of that size.
unsafe extern "system" fn create_compatible_bitmap(dc: HDC, w: i32, h: i32) -> HBITMAP {
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..unsafe { std::mem::zeroed() } };
    let mut bits: P = std::ptr::null_mut();
    let bitmap = unsafe { CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0) };
    if !bitmap.is_null() {
        return bitmap;
    }
    let orig: unsafe extern "system" fn(HDC, i32, i32) -> HBITMAP = unsafe { std::mem::transmute(CREATE_BITMAP.load(Ordering::Relaxed)) };
    unsafe { orig(dc, w, h) }
}

/// `GdipCreateFromHDC`: on a DC holding one of those DIB sections, a `Graphics` drawing on its
/// pixels through a GDI+ bitmap; on any other DC, the DC's.
unsafe extern "system" fn create_from_hdc(dc: HDC, graphics: *mut P) -> i32 {
    let orig: unsafe extern "system" fn(HDC, *mut P) -> i32 = unsafe { std::mem::transmute(CREATE_FROM_HDC.load(Ordering::Relaxed)) };
    let bitmap = unsafe { GetCurrentObject(dc, OBJ_BITMAP as u32) };
    let mut dib: DIBSECTION = unsafe { std::mem::zeroed() };
    let is_dib = !bitmap.is_null() && unsafe { GetObjectW(bitmap, size_of::<DIBSECTION>() as i32, (&mut dib as *mut DIBSECTION).cast()) } == size_of::<DIBSECTION>() as i32;
    if is_dib && !dib.dsBm.bmBits.is_null() && dib.dsBm.bmBitsPixel == 32 && !graphics.is_null() {
        type Scan0 = unsafe extern "system" fn(i32, i32, i32, i32, *mut u8, *mut P) -> i32;
        type Context = unsafe extern "system" fn(P, *mut P) -> i32;
        let scan0: Scan0 = unsafe { std::mem::transmute(CREATE_BITMAP_SCAN0.load(Ordering::Relaxed)) };
        let context: Context = unsafe { std::mem::transmute(IMAGE_GRAPHICS.load(Ordering::Relaxed)) };
        // (all made top-down by `create_compatible_bitmap`; Wine's dsBmih height is positive)
        let (w, h) = (dib.dsBm.bmWidth, dib.dsBm.bmHeight.abs());
        let mut image: P = std::ptr::null_mut();
        if unsafe { scan0(w, h, dib.dsBm.bmWidthBytes, ARGB, dib.dsBm.bmBits.cast(), &mut image) } == 0 && !image.is_null() {
            let status = unsafe { context(image, graphics) };
            if status == 0 {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| log!("ndd text: GDI+ text drawn on its bitmaps' pixels (their alpha kept)"));
                IMAGES.lock().unwrap().push((unsafe { *graphics } as usize, image as usize, w, h));
                return 0;
            }
            dispose(image);
        }
    }
    unsafe { orig(dc, graphics) }
}

fn dispose(image: P) {
    let f: unsafe extern "system" fn(P) -> i32 = unsafe { std::mem::transmute(DISPOSE_IMAGE.load(Ordering::Relaxed)) };
    unsafe { f(image) };
}

/// `GdipDeleteGraphics`: a `Graphics` of ours deleted with its GDI+ bitmap.
unsafe extern "system" fn delete_graphics(graphics: P) -> i32 {
    let orig: unsafe extern "system" fn(P) -> i32 = unsafe { std::mem::transmute(DELETE_GRAPHICS.load(Ordering::Relaxed)) };
    let status = unsafe { orig(graphics) };
    let image = {
        let mut images = IMAGES.lock().unwrap();
        images.iter().position(|&(g, ..)| g == graphics as usize).map(|i| images.swap_remove(i).1)
    };
    if let Some(image) = image {
        dispose(image as P);
    }
    status
}

/// `GdipFillRectangle`: the whole bitmap filled (white), the text's background, made a
/// transparent clear on a bitmap of ours (the game draws its texts on it, and never clears it
/// otherwise: a white box behind each).
unsafe extern "system" fn fill_rectangle(graphics: P, brush: P, x: f32, y: f32, w: f32, h: f32) -> i32 {
    let whole = IMAGES.lock().unwrap().iter().any(|&(g, _, iw, ih)| g == graphics as usize && x <= 0.0 && y <= 0.0 && x + w >= iw as f32 && y + h >= ih as f32);
    if whole {
        let clear: unsafe extern "system" fn(P, u32) -> i32 = unsafe { std::mem::transmute(GRAPHICS_CLEAR.load(Ordering::Relaxed)) };
        return unsafe { clear(graphics, 0x00ff_ffff) };
    }
    let orig: unsafe extern "system" fn(P, P, f32, f32, f32, f32) -> i32 = unsafe { std::mem::transmute(FILL_RECTANGLE.load(Ordering::Relaxed)) };
    unsafe { orig(graphics, brush, x, y, w, h) }
}
