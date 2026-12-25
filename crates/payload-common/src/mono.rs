//! Mono's embedding API (`mono-2.0-bdwgc.dll`'s exports, or the older Unity's `mono.dll`), for
//! the Unity games: classes, fields and methods of the game's managed code, looked up by name;
//! [`Mono::replace`] puts a native function in place of a method's compiled code;
//! [`Mono::il_code`] gives a method's IL, patched before its first call (compiled from it then).
//!
//! Mono's garbage collector (Boehm) does not move objects: an object's address stays valid
//! while it is referenced (a static field, a GC handle, a pointer on an attached thread's
//! stack). Calls are made from managed threads (the game's `DllImport` calls) or from threads
//! attached with [`Mono::attach`], never from `DllMain`.

use std::ffi::{CString, c_char, c_void};
use std::sync::OnceLock;

use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

pub type P = *mut c_void;

/// Mono's exports used here.
pub struct Mono {
    get_root_domain: unsafe extern "C" fn() -> P,
    thread_attach: unsafe extern "C" fn(P) -> P,
    image_loaded: unsafe extern "C" fn(*const c_char) -> P,
    class_from_name: unsafe extern "C" fn(P, *const c_char, *const c_char) -> P,
    class_get_field_from_name: unsafe extern "C" fn(P, *const c_char) -> P,
    class_get_method_from_name: unsafe extern "C" fn(P, *const c_char, i32) -> P,
    class_vtable: unsafe extern "C" fn(P, P) -> P,
    vtable_get_static_field_data: unsafe extern "C" fn(P) -> P,
    field_get_offset: unsafe extern "C" fn(P) -> u32,
    field_static_set_value: unsafe extern "C" fn(P, P, P),
    field_set_value: unsafe extern "C" fn(P, P, P),
    object_new: unsafe extern "C" fn(P, P) -> P,
    object_get_class: unsafe extern "C" fn(P) -> P,
    runtime_object_init: unsafe extern "C" fn(P),
    runtime_invoke: unsafe extern "C" fn(P, P, *mut P, *mut P) -> P,
    gchandle_new: unsafe extern "C" fn(P, i32) -> u32,
    array_new: unsafe extern "C" fn(P, P, usize) -> P,
    get_byte_class: unsafe extern "C" fn() -> P,
    string_new: unsafe extern "C" fn(P, *const c_char) -> P,
    class_get_type: unsafe extern "C" fn(P) -> P,
    type_get_object: unsafe extern "C" fn(P, P) -> P,
    compile_method: unsafe extern "C" fn(P) -> P,
    reflection_type_from_name: unsafe extern "C" fn(*mut c_char, P) -> P,
    class_from_mono_type: unsafe extern "C" fn(P) -> P,
    method_get_header: unsafe extern "C" fn(P) -> P,
    method_header_get_code: unsafe extern "C" fn(P, *mut u32, *mut u32) -> *mut u8,
    ldstr: unsafe extern "C" fn(P, P, u32) -> P,
}

/// Mono, once the game has loaded it.
pub fn mono() -> Option<&'static Mono> {
    static MONO: OnceLock<Mono> = OnceLock::new();
    if let Some(m) = MONO.get() {
        return Some(m);
    }
    let mut module = unsafe { GetModuleHandleW(windows_sys::w!("mono-2.0-bdwgc.dll")) };
    if module.is_null() {
        module = unsafe { GetModuleHandleW(windows_sys::w!("mono.dll")) };
    }
    if module.is_null() {
        return None;
    }
    let get = |name: &str| {
        let name = CString::new(name).unwrap();
        unsafe { GetProcAddress(module, name.as_ptr() as *const u8) }.map(|f| f as usize)
    };
    let m = unsafe {
        Mono {
            get_root_domain: std::mem::transmute(get("mono_get_root_domain")?),
            thread_attach: std::mem::transmute(get("mono_thread_attach")?),
            image_loaded: std::mem::transmute(get("mono_image_loaded")?),
            class_from_name: std::mem::transmute(get("mono_class_from_name")?),
            class_get_field_from_name: std::mem::transmute(get("mono_class_get_field_from_name")?),
            class_get_method_from_name: std::mem::transmute(get("mono_class_get_method_from_name")?),
            class_vtable: std::mem::transmute(get("mono_class_vtable")?),
            vtable_get_static_field_data: std::mem::transmute(get("mono_vtable_get_static_field_data")?),
            field_get_offset: std::mem::transmute(get("mono_field_get_offset")?),
            field_static_set_value: std::mem::transmute(get("mono_field_static_set_value")?),
            field_set_value: std::mem::transmute(get("mono_field_set_value")?),
            object_new: std::mem::transmute(get("mono_object_new")?),
            object_get_class: std::mem::transmute(get("mono_object_get_class")?),
            runtime_object_init: std::mem::transmute(get("mono_runtime_object_init")?),
            runtime_invoke: std::mem::transmute(get("mono_runtime_invoke")?),
            gchandle_new: std::mem::transmute(get("mono_gchandle_new")?),
            array_new: std::mem::transmute(get("mono_array_new")?),
            get_byte_class: std::mem::transmute(get("mono_get_byte_class")?),
            string_new: std::mem::transmute(get("mono_string_new")?),
            class_get_type: std::mem::transmute(get("mono_class_get_type")?),
            type_get_object: std::mem::transmute(get("mono_type_get_object")?),
            compile_method: std::mem::transmute(get("mono_compile_method")?),
            reflection_type_from_name: std::mem::transmute(get("mono_reflection_type_from_name")?),
            class_from_mono_type: std::mem::transmute(get("mono_class_from_mono_type")?),
            method_get_header: std::mem::transmute(get("mono_method_get_header")?),
            method_header_get_code: std::mem::transmute(get("mono_method_header_get_code")?),
            ldstr: std::mem::transmute(get("mono_ldstr")?),
        }
    };
    Some(MONO.get_or_init(|| m))
}

/// Offset of an array's first element (MonoArray: vtable, synchronisation, bounds, length).
pub const ARRAY_DATA: usize = 4 * size_of::<usize>();
/// Offset of a boxed value (vtable, synchronisation).
pub const BOXED: usize = 2 * size_of::<usize>();

fn c(s: &str) -> CString {
    CString::new(s).unwrap()
}

impl Mono {
    /// The root domain (null before Mono's start).
    pub fn domain(&self) -> P {
        unsafe { (self.get_root_domain)() }
    }

    /// Attaches the calling thread to the root domain (a thread of the payload's own).
    pub fn attach(&self) -> bool {
        let domain = self.domain();
        !domain.is_null() && !unsafe { (self.thread_attach)(domain) }.is_null()
    }

    /// The loaded assembly image named `name` (null until the game loads it).
    pub fn image(&self, name: &str) -> P {
        unsafe { (self.image_loaded)(c(name).as_ptr()) }
    }

    /// The class `namespace.name` of `image` (`Outer/Inner` for a nested class).
    pub fn class(&self, image: P, namespace: &str, name: &str) -> P {
        if image.is_null() {
            return image;
        }
        unsafe { (self.class_from_name)(image, c(namespace).as_ptr(), c(name).as_ptr()) }
    }

    /// The class of a full type name looked up from `image`, generic instances included
    /// (``Ns.Singleton`1[[GlobalData, Assembly-CSharp]]``).
    pub fn class_of_type_name(&self, image: P, name: &str) -> P {
        if image.is_null() {
            return image;
        }
        // parsed in place
        let mut name = c(name).into_bytes_with_nul();
        let ty = unsafe { (self.reflection_type_from_name)(name.as_mut_ptr().cast(), image) };
        if ty.is_null() {
            return ty;
        }
        unsafe { (self.class_from_mono_type)(ty) }
    }

    pub fn field(&self, class: P, name: &str) -> P {
        if class.is_null() {
            return class;
        }
        unsafe { (self.class_get_field_from_name)(class, c(name).as_ptr()) }
    }

    /// The method `name` of `class` taking `args` arguments.
    pub fn method(&self, class: P, name: &str, args: i32) -> P {
        if class.is_null() {
            return class;
        }
        unsafe { (self.class_get_method_from_name)(class, c(name).as_ptr(), args) }
    }

    /// `method`'s compiled code (compiled now): to call the original of a method replaced
    /// elsewhere (another overload).
    pub fn compiled(&self, method: P) -> usize {
        if method.is_null() {
            return 0;
        }
        unsafe { (self.compile_method)(method) as usize }
    }

    /// `method`'s IL code, in the loaded image (writable: Mono compiles a method from it at its
    /// first call, so a patch must come before).
    pub fn il_code(&self, method: P) -> Option<&'static mut [u8]> {
        if method.is_null() {
            return None;
        }
        let header = unsafe { (self.method_get_header)(method) };
        if header.is_null() {
            return None;
        }
        let (mut size, mut stack) = (0u32, 0u32);
        let code = unsafe { (self.method_header_get_code)(header, &mut size, &mut stack) };
        if code.is_null() || size == 0 {
            return None;
        }
        use windows_sys::Win32::System::Memory::VirtualProtect;
        let mut old = 0;
        // native Windows: Mono maps the assemblies read-only, copy-on-write (`MapViewOfFile`):
        // no execute right there, read-write or write-copy only (Hot Wheels Kings of the Road's
        // camera check left on); Wine takes the first
        if !IL_PROTECTIONS.iter().any(|&p| unsafe { VirtualProtect(code.cast(), size as usize, p, &mut old) } != 0) {
            return None;
        }
        Some(unsafe { std::slice::from_raw_parts_mut(code, size as usize) })
    }

    /// A field's offset in its object (from the object's start, header included), or in the
    /// class's static data.
    pub fn offset(&self, field: P) -> usize {
        unsafe { (self.field_get_offset)(field) as usize }
    }

    /// The class's vtable in the root domain. Its static constructor is not run here (it may
    /// call Unity, from the main thread only): the game runs it.
    pub fn vtable(&self, class: P) -> P {
        if class.is_null() {
            return class;
        }
        unsafe { (self.class_vtable)(self.domain(), class) }
    }

    /// Address of the static field `field` of `class` (zero until the game sets it).
    pub fn static_addr(&self, class: P, field: P) -> *mut u8 {
        let vtable = self.vtable(class);
        if vtable.is_null() || field.is_null() {
            return std::ptr::null_mut();
        }
        let data = unsafe { (self.vtable_get_static_field_data)(vtable) } as *mut u8;
        if data.is_null() {
            return data;
        }
        unsafe { data.add(self.offset(field)) }
    }

    pub fn static_set(&self, class: P, field: P, value: P) -> bool {
        let vtable = self.vtable(class);
        if vtable.is_null() || field.is_null() {
            return false;
        }
        unsafe { (self.field_static_set_value)(vtable, field, value) };
        true
    }

    /// Stores `value` (an object pointer, or a pointer to a value) in `obj`'s field.
    pub fn set(&self, obj: P, field: P, value: P) {
        unsafe { (self.field_set_value)(obj, field, value) };
    }

    /// A new object of `class`, its default constructor run.
    pub fn new_object(&self, class: P) -> P {
        if class.is_null() {
            return class;
        }
        let obj = unsafe { (self.object_new)(self.domain(), class) };
        if !obj.is_null() {
            unsafe { (self.runtime_object_init)(obj) };
        }
        obj
    }

    pub fn class_of(&self, obj: P) -> P {
        unsafe { (self.object_get_class)(obj) }
    }

    /// Calls `method` on `obj` (null: a static method); `args` point to the values (objects
    /// are passed as the object pointer itself). `None`: the method threw.
    pub fn invoke(&self, method: P, obj: P, args: &mut [P]) -> Option<P> {
        // mono_runtime_invoke dereferences the method: a failed lookup crashes the game
        if method.is_null() {
            return None;
        }
        let mut exc: P = std::ptr::null_mut();
        let r = unsafe { (self.runtime_invoke)(method, obj, args.as_mut_ptr(), &mut exc) };
        exc.is_null().then_some(r)
    }

    /// Keeps `obj` alive (and in place) for the process's life.
    pub fn pin(&self, obj: P) -> P {
        if !obj.is_null() {
            unsafe { (self.gchandle_new)(obj, 1) };
        }
        obj
    }

    /// The text of `image`'s user string `token` (an `ldstr`'s operand, `0x70......`).
    pub fn user_string(&self, image: P, token: u32) -> Option<String> {
        if token >> 24 != 0x70 {
            return None;
        }
        let s = unsafe { (self.ldstr)(self.domain(), image, token & 0x00FF_FFFF) } as *const u8;
        if s.is_null() {
            return None;
        }
        // its length (i32) after the object header, then its UTF-16 characters
        let len = unsafe { read::<i32>(s, 2 * size_of::<usize>()) }.max(0) as usize;
        let chars: Vec<u16> = (0..len).map(|i| unsafe { read::<u16>(s, 2 * size_of::<usize>() + 4 + 2 * i) }).collect();
        Some(String::from_utf16_lossy(&chars))
    }

    /// A new string of `text`.
    pub fn string(&self, text: &str) -> P {
        unsafe { (self.string_new)(self.domain(), c(text).as_ptr()) }
    }

    /// The `System.Type` object of `class`.
    pub fn type_object(&self, class: P) -> P {
        if class.is_null() {
            return class;
        }
        unsafe { (self.type_get_object)(self.domain(), (self.class_get_type)(class)) }
    }

    /// Puts `target` in place of `method`'s code: its compiled code (compiled now) starts with a
    /// jump to it, every caller ends there. `target` takes the method's arguments (`this` first
    /// for an instance method) and returns its value, with the platform's calling convention.
    /// Small methods (property getters...) may be inlined in their callers: only larger ones are
    /// replaced this way.
    pub fn replace(&self, method: P, target: usize) -> bool {
        if method.is_null() {
            return false;
        }
        let code = unsafe { (self.compile_method)(method) } as *mut u8;
        if code.is_null() {
            return false;
        }
        // jmp [rip+0]; the target's address
        #[cfg(target_arch = "x86_64")]
        let jump = {
            let mut jump = [0xFF, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            jump[6..].copy_from_slice(&(target as u64).to_le_bytes());
            jump
        };
        // jmp rel32
        #[cfg(target_arch = "x86")]
        let jump = {
            let mut jump = [0xE9, 0, 0, 0, 0];
            jump[1..].copy_from_slice(&(target as u32).wrapping_sub(code as u32 + 5).to_le_bytes());
            jump
        };
        use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
        use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut old = 0;
        unsafe {
            if VirtualProtect(code.cast(), jump.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
                return false;
            }
            std::ptr::copy_nonoverlapping(jump.as_ptr(), code, jump.len());
            VirtualProtect(code.cast(), jump.len(), old, &mut old);
            FlushInstructionCache(GetCurrentProcess(), code.cast(), jump.len());
        }
        true
    }

    /// Marks `method` `NoInlining` (its implementation flags), before any caller is compiled: a
    /// small method then stays a call, which [`Mono::replace`] reaches. The flags are
    /// `MonoMethod`'s second `u16` (after `flags`), checked against `mono_method_get_flags`
    /// before the write; `false` when they differ or the export is missing.
    pub fn no_inlining(&self, method: P) -> bool {
        if method.is_null() {
            return false;
        }
        let mut module = unsafe { GetModuleHandleW(windows_sys::w!("mono-2.0-bdwgc.dll")) };
        if module.is_null() {
            module = unsafe { GetModuleHandleW(windows_sys::w!("mono.dll")) };
        }
        let Some(get_flags) = (unsafe { GetProcAddress(module, c"mono_method_get_flags".as_ptr().cast()) }) else {
            return false;
        };
        let get_flags: unsafe extern "C" fn(P, *mut u32) -> u32 = unsafe { std::mem::transmute(get_flags) };
        let mut iflags = 0u32;
        let flags = unsafe { get_flags(method, &mut iflags) };
        let at = method as *mut u16;
        if unsafe { (*at as u32, *at.add(1) as u32) } != (flags, iflags) {
            crate::log!("mono: method flags {flags:#x} / {iflags:#x} not where expected: inlining unchanged");
            return false;
        }
        // METHOD_IMPL_ATTRIBUTE_NOINLINING
        unsafe { *at.add(1) |= 0x0008 };
        true
    }

    /// Calls `hook(first argument)` (the instance of an instance method) at each call of
    /// `method`, before its own code, which then runs (Harmony's prefix): the compiled method's
    /// first instructions (Mono's prologue: `push`, `mov rbp, rsp`, `sub rsp`, register saves to
    /// the stack, 14 bytes at least) moved to a trampoline, its arguments' registers (rcx, rdx,
    /// r8, r9, xmm0..3) kept. `false` (the method unchanged) for a prologue of other
    /// instructions (their bytes logged).
    #[cfg(target_arch = "x86_64")]
    pub fn prefix(&self, method: P, hook: extern "C" fn(P)) -> bool {
        if method.is_null() {
            return false;
        }
        let code = unsafe { (self.compile_method)(method) } as *mut u8;
        prefix_at(code, hook as usize)
    }

    /// Loads the assembly at `path` (a Windows path) into the domain: its image, null when Mono
    /// cannot (logged).
    pub fn load_assembly(&self, path: &str) -> P {
        let mut module = unsafe { GetModuleHandleW(windows_sys::w!("mono-2.0-bdwgc.dll")) };
        if module.is_null() {
            module = unsafe { GetModuleHandleW(windows_sys::w!("mono.dll")) };
        }
        let get = |name: &std::ffi::CStr| unsafe { GetProcAddress(module, name.as_ptr().cast()) };
        let (Some(open), Some(image)) = (get(c"mono_domain_assembly_open"), get(c"mono_assembly_get_image")) else {
            return std::ptr::null_mut();
        };
        let open: unsafe extern "C" fn(P, *const i8) -> P = unsafe { std::mem::transmute(open) };
        let image: unsafe extern "C" fn(P) -> P = unsafe { std::mem::transmute(image) };
        let path_c = c(path);
        let assembly = unsafe { open(self.domain(), path_c.as_ptr()) };
        if assembly.is_null() {
            crate::log!("mono: {path} not loaded");
            return std::ptr::null_mut();
        }
        unsafe { image(assembly) }
    }

    /// A new `byte[len]`.
    pub fn byte_array(&self, len: usize) -> P {
        unsafe { (self.array_new)(self.domain(), (self.get_byte_class)(), len) }
    }

    /// A new array of `len` elements of `class` (zeroed; a value type's elements in place, from
    /// [`ARRAY_DATA`]).
    pub fn array(&self, class: P, len: usize) -> P {
        if class.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { (self.array_new)(self.domain(), class, len) }
    }
}

/// Calls `hook` (an `extern "C"` function: the code's first arguments rcx, rdx, r8, r9 its own)
/// at each call of the native `code`, before the code's own instructions, which then run (a
/// Harmony prefix): its first instructions (a prologue's: `push`, `mov rbp, rsp`, `lea rbp,
/// [rsp + d]`, `sub rsp`, register saves to the stack, 14 bytes at least) moved to a
/// trampoline, the arguments' registers (rcx, rdx, r8, r9, xmm0..3) kept. `false` (the code
/// unchanged) for a prologue of other instructions (their bytes logged): Mono's compiled
/// methods ([`Mono::prefix`]), IL2CPP's.
#[cfg(target_arch = "x86_64")]
pub fn prefix_at(code: *mut u8, hook: usize) -> bool {
    if code.is_null() || !crate::crash::readable(code as usize, 32) {
        return false;
    }
    let bytes = unsafe { std::slice::from_raw_parts(code, 32) };
    let Some(len) = prologue_length(bytes, 14) else {
        crate::log!("prefix: unknown prologue {:02x?}", &bytes[..16]);
        return false;
    };
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
    let t = unsafe { VirtualAlloc(std::ptr::null(), 256, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as *mut u8;
    if t.is_null() {
        return false;
    }
    let mut c: Vec<u8> = vec![0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x48, 0x83, 0xEC, 0x68];
    // movdqu [rsp + 0x20..0x50], xmm0..3
    for (i, m) in [0x44u8, 0x4C, 0x54, 0x5C].iter().enumerate() {
        c.extend_from_slice(&[0xF3, 0x0F, 0x7F, *m, 0x24, 0x20 + 0x10 * i as u8]);
    }
    c.extend_from_slice(&[0x48, 0xB8]);
    c.extend_from_slice(&(hook as u64).to_le_bytes());
    c.extend_from_slice(&[0xFF, 0xD0]);
    for (i, m) in [0x44u8, 0x4C, 0x54, 0x5C].iter().enumerate() {
        c.extend_from_slice(&[0xF3, 0x0F, 0x6F, *m, 0x24, 0x20 + 0x10 * i as u8]);
    }
    c.extend_from_slice(&[0x48, 0x83, 0xC4, 0x68, 0x41, 0x59, 0x41, 0x58, 0x5A, 0x59]);
    c.extend_from_slice(&bytes[..len]);
    // jmp [rip + 0]; the rest of the method
    c.extend_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    c.extend_from_slice(&(code as u64 + len as u64).to_le_bytes());
    let mut jump = vec![0x90u8; len];
    jump[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    jump[6..14].copy_from_slice(&(t as u64).to_le_bytes());
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::VirtualProtect;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut old = 0;
    unsafe {
        std::ptr::copy_nonoverlapping(c.as_ptr(), t, c.len());
        if VirtualProtect(code.cast(), len, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return false;
        }
        std::ptr::copy_nonoverlapping(jump.as_ptr(), code, len);
        VirtualProtect(code.cast(), len, old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), code.cast(), len);
    }
    true
}

/// Sends every call of the native `code` to `target` (a jump over its first instructions) and
/// returns the original's entry: a trampoline with those instructions (a prologue's, as
/// [`prefix_at`] takes them) then a jump to the rest. `target` takes the same arguments with the
/// same convention (a compiled managed method of the same signature: Harmony's detour), and may
/// call the trampoline for the original. `None` (the code unchanged) for another prologue.
#[cfg(target_arch = "x86_64")]
pub fn detour_at(code: *mut u8, target: usize) -> Option<usize> {
    let (original, len) = trampoline(code)?;
    jump(code, len, target).then_some(original)
}

/// The trampoline of the native `code`'s original: its first instructions (14 bytes at least, a
/// prologue's) then a jump to the rest; with their length.
#[cfg(target_arch = "x86_64")]
fn trampoline(code: *mut u8) -> Option<(usize, usize)> {
    if code.is_null() || !crate::crash::readable(code as usize, 32) {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(code, 32) };
    let Some(len) = prologue_length_in(bytes, 14, true) else {
        crate::log!("detour: unknown prologue {:02x?}", &bytes[..16]);
        return None;
    };
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
    let t = unsafe { VirtualAlloc(std::ptr::null(), 64, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as *mut u8;
    if t.is_null() {
        return None;
    }
    // the original's first instructions (`cmp byte [rip + disp32], imm8` made absolute:
    // push rax; mov rax, address; cmp byte [rax], imm8; pop rax: the flags are the cmp's);
    // jmp [rip + 0]; the rest of the method
    let mut c = Vec::with_capacity(len + 32);
    let mut at = 0;
    while at < len {
        let n = prologue_length_in(&bytes[at..], 1, true)?;
        if bytes[at] == 0x80 && bytes[at + 1] == 0x3D {
            let disp = i32::from_le_bytes(bytes[at + 2..at + 6].try_into().unwrap());
            let address = (code as usize + at + 7).wrapping_add_signed(disp as isize);
            c.extend_from_slice(&[0x50, 0x48, 0xB8]);
            c.extend_from_slice(&(address as u64).to_le_bytes());
            c.extend_from_slice(&[0x80, 0x38, bytes[at + 6], 0x58]);
        } else if bytes[at] == 0x75 {
            // je over; jmp [rip + 0]; the branch's target
            let target = (code as usize + at + 2).wrapping_add_signed(bytes[at + 1] as i8 as isize);
            c.extend_from_slice(&[0x74, 0x0E, 0xFF, 0x25, 0, 0, 0, 0]);
            c.extend_from_slice(&(target as u64).to_le_bytes());
        } else {
            c.extend_from_slice(&bytes[at..at + n]);
        }
        at += n;
    }
    c.extend_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    c.extend_from_slice(&(code as u64 + len as u64).to_le_bytes());
    unsafe { std::ptr::copy_nonoverlapping(c.as_ptr(), t, c.len()) };
    Some((t as usize, len))
}

/// `code`'s first `len` bytes made a jump to `target` (the rest nops).
#[cfg(target_arch = "x86_64")]
fn jump(code: *mut u8, len: usize, target: usize) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut bytes = vec![0x90u8; len];
    bytes[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    bytes[6..14].copy_from_slice(&(target as u64).to_le_bytes());
    let mut old = 0;
    unsafe {
        if VirtualProtect(code.cast(), len, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), code, len);
        VirtualProtect(code.cast(), len, old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), code.cast(), len);
    }
    true
}

/// The address of argument `index` in a [`hook_at`] prefix's frame: the four first (integer
/// registers) below it, the stack ones above (a float register argument: `frame - 48 - 16 *
/// index`).
pub fn hook_arg(frame: usize, index: usize) -> usize {
    if index < 4 { frame - 8 * (index + 1) } else { frame + 0x30 + 8 * (index - 4) }
}

/// What a [`hook_at`] prefix returns to let the original run (any other value: the original is
/// skipped, the value returned in its place).
pub const RUN_ORIGINAL: i64 = i64::MIN;

/// Harmony's prefix and postfix around the native `code` (a compiled managed method), without
/// dynamic code: a stub saves the arguments (rcx, rdx, r8, r9, xmm0..3, `stack_args` more on
/// the stack), calls `prefix` (0: none) with them and one more, the saved arguments' frame (see
/// [`hook_arg`]: the prefix may change them), and returns its value unless it is
/// [`RUN_ORIGINAL`]; then calls the original (its trampoline) with the (changed) arguments, and
/// `postfix` (0: none) with them and the original's result (`rax`) as one more, the postfix's
/// value returned. `args`: the method's argument count, the instance (and a hidden return
/// buffer) included. The hooks are compiled managed methods (or native functions) of those
/// parameters returning an `i64`; they must not throw (no unwind information crosses the stub).
#[cfg(target_arch = "x86_64")]
pub fn hook_at(code: *mut u8, prefix: usize, postfix: usize, args: usize, stack_args: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
    if code.is_null() || (prefix == 0 && postfix == 0) || stack_args > 8 || args != stack_args + 4.min(args) {
        return false;
    }
    let stub = unsafe { VirtualAlloc(std::ptr::null(), 1024, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as *mut u8;
    if stub.is_null() {
        return false;
    }
    let Some((original, len)) = trampoline(code) else { return false };
    // the outgoing area: the shadow space, the stack arguments and the extra one
    let frame = (0x20 + 8 * (stack_args + 1) + 112).div_ceil(16) * 16;
    let mut c: Vec<u8> = vec![0x55, 0x48, 0x89, 0xE5, 0x48, 0x81, 0xEC];
    c.extend_from_slice(&(frame as u32).to_le_bytes());
    // the arguments kept below rbp: rcx -8, rdx -16, r8 -24, r9 -32, xmm0..3 -48..-96
    c.extend_from_slice(&[0x48, 0x89, 0x4D, 0xF8, 0x48, 0x89, 0x55, 0xF0, 0x4C, 0x89, 0x45, 0xE8, 0x4C, 0x89, 0x4D, 0xE0]);
    for disp in [0xD0u8, 0xC0, 0xB0, 0xA0] {
        let reg = (0xD0 - disp) / 0x10;
        c.extend_from_slice(&[0xF3, 0x0F, 0x7F, 0x45 | (reg << 3), disp]);
    }
    // restores the registers and copies the stack arguments to the outgoing area
    let restore = |c: &mut Vec<u8>| {
        for i in 0..stack_args as u32 {
            c.extend_from_slice(&[0x48, 0x8B, 0x85]);
            c.extend_from_slice(&(0x30 + 8 * i).to_le_bytes());
            c.extend_from_slice(&[0x48, 0x89, 0x84, 0x24]);
            c.extend_from_slice(&(0x20 + 8 * i).to_le_bytes());
        }
        c.extend_from_slice(&[0x48, 0x8B, 0x4D, 0xF8, 0x48, 0x8B, 0x55, 0xF0, 0x4C, 0x8B, 0x45, 0xE8, 0x4C, 0x8B, 0x4D, 0xE0]);
        for disp in [0xD0u8, 0xC0, 0xB0, 0xA0] {
            let reg = (0xD0 - disp) / 0x10;
            c.extend_from_slice(&[0xF3, 0x0F, 0x6F, 0x45 | (reg << 3), disp]);
        }
    };
    let call = |c: &mut Vec<u8>, f: usize| {
        c.extend_from_slice(&[0x48, 0xB8]);
        c.extend_from_slice(&(f as u64).to_le_bytes());
        c.extend_from_slice(&[0xFF, 0xD0]);
    };
    // mov [rbp - 104], rax / mov rax, [rbp - 104]; mov rsp, rbp; pop rbp; ret
    let store = [0x48, 0x89, 0x45, 0x98];
    let leave = [0x48, 0x89, 0xEC, 0x5D, 0xC3];
    if prefix != 0 {
        restore(&mut c);
        // the frame (rbp) as the argument after the method's own
        match args {
            0 => c.extend_from_slice(&[0x48, 0x89, 0xE9]),
            1 => c.extend_from_slice(&[0x48, 0x89, 0xEA]),
            2 => c.extend_from_slice(&[0x49, 0x89, 0xE8]),
            3 => c.extend_from_slice(&[0x49, 0x89, 0xE9]),
            n => {
                c.extend_from_slice(&[0x48, 0x89, 0xAC, 0x24]);
                c.extend_from_slice(&(0x20 + 8 * (n as u32 - 4)).to_le_bytes());
            }
        }
        call(&mut c, prefix);
        // mov r10, RUN_ORIGINAL; cmp rax, r10; je +6 (past the leave)
        c.extend_from_slice(&[0x49, 0xBA]);
        c.extend_from_slice(&(RUN_ORIGINAL as u64).to_le_bytes());
        c.extend_from_slice(&[0x4C, 0x39, 0xD0, 0x74, leave.len() as u8]);
        c.extend_from_slice(&leave);
    }
    restore(&mut c);
    call(&mut c, original);
    c.extend_from_slice(&store);
    if postfix != 0 {
        restore(&mut c);
        // the result as the argument after the method's own
        match args {
            0 => c.extend_from_slice(&[0x48, 0x8B, 0x4D, 0x98]),
            1 => c.extend_from_slice(&[0x48, 0x8B, 0x55, 0x98]),
            2 => c.extend_from_slice(&[0x4C, 0x8B, 0x45, 0x98]),
            3 => c.extend_from_slice(&[0x4C, 0x8B, 0x4D, 0x98]),
            n => {
                c.extend_from_slice(&[0x48, 0x8B, 0x45, 0x98, 0x48, 0x89, 0x84, 0x24]);
                c.extend_from_slice(&(0x20 + 8 * (n as u32 - 4)).to_le_bytes());
            }
        }
        call(&mut c, postfix);
        c.extend_from_slice(&store);
    }
    c.extend_from_slice(&[0x48, 0x8B, 0x45, 0x98]);
    c.extend_from_slice(&leave);
    if c.len() > 1024 {
        return false;
    }
    unsafe { std::ptr::copy_nonoverlapping(c.as_ptr(), stub, c.len()) };
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    unsafe { FlushInstructionCache(GetCurrentProcess(), stub.cast(), c.len()) };
    // the stub complete before any call reaches it
    jump(code, len, stub as usize)
}

/// Reads the `T` at `offset` of the object (or static data) at `base`.
///
/// # Safety
/// `base + offset` must hold a `T`.
/// The length of the whole instructions at the start of `code` covering `at_least` bytes, when
/// each is one of Mono's or MSVC's x86-64 prologue instructions (position independent): push reg, mov rbp,
/// rsp, sub rsp imm8 / imm32, mov [rsp (+ disp8 / disp32)], reg, mov reg, reg, mov [rbp +
/// disp8], reg / imm32; `None` otherwise.
#[cfg(target_arch = "x86_64")]
fn prologue_length(code: &[u8], at_least: usize) -> Option<usize> {
    prologue_length_in(code, at_least, false)
}

/// [`prologue_length`]; with `rip`, also `cmp byte [rip + disp32], imm8` and its `jne` (IL2CPP's
/// class initialisation check at the start of its methods), which [`trampoline`] relocates.
#[cfg(target_arch = "x86_64")]
fn prologue_length_in(code: &[u8], at_least: usize, rip: bool) -> Option<usize> {
    let mut i = 0;
    while i < at_least {
        let c = &code[i..];
        let n = match c {
            [0x80, 0x3D, _, _, _, _, _, ..] if rip => 7,
            // the check's jne (its target after the bytes the hook writes over: always so for
            // a check, it skips the initialisation that follows)
            [0x75, 0x0E..=0x7F, ..] if rip => 2,
            [0x50..=0x57, ..] => 1,
            [0x40 | 0x41, 0x50..=0x57, ..] => 2,
            // lea rbp, [rsp + disp8 / disp32]
            [0x48, 0x8D, 0x6C, 0x24, ..] => 5,
            [0x48, 0x8D, 0xAC, 0x24, ..] => 8,
            [0x48, 0x8B, 0xEC, ..] | [0x48, 0x89, 0xE5, ..] => 3,
            [0x48, 0x83, 0xEC, _, ..] => 4,
            [0x48, 0x81, 0xEC, ..] => 7,
            // mov [rsp + ..], reg (rex.w, r: 0x48 / 0x4C), sib 0x24
            [0x48 | 0x4C, 0x89, modrm, 0x24, ..] if modrm & 7 == 4 => match modrm >> 6 {
                0 => 4,
                1 => 5,
                2 => 8,
                _ => return None,
            },
            // mov reg, reg (rex.w)
            [0x48 | 0x49 | 0x4C | 0x4D, 0x89 | 0x8B, modrm, ..] if modrm >> 6 == 3 => 3,
            // mov [rbp + disp8], reg; mov qword [rbp + disp8], imm32
            [0x48 | 0x4C, 0x89, modrm, _, ..] if modrm >> 6 == 1 && modrm & 7 == 5 => 4,
            [0x48, 0xC7, modrm, _, ..] if modrm >> 6 == 1 && modrm & 7 == 5 => 8,
            // mov byte [reg + disp8 / disp32], imm8 (no SIB)
            [0xC6, modrm, ..] if modrm >> 6 == 1 && modrm & 7 != 4 => 4,
            [0xC6, modrm, ..] if modrm >> 6 == 2 && modrm & 7 != 4 => 7,
            // mov r32, imm32
            [0xB8..=0xBF, ..] => 5,
            // lea rsp, [rsp + disp8] (Mono's padding)
            [0x48, 0x8D, 0x64, 0x24, ..] => 5,
            // nops
            [0x90, ..] => 1,
            [0x66, 0x90, ..] => 2,
            [0x0F, 0x1F, 0x40, ..] => 4,
            [0x0F, 0x1F, 0x44, 0x00, ..] => 5,
            _ => return None,
        };
        i += n;
    }
    (i + 8 <= code.len()).then_some(i)
}

/// A managed array's elements (its object references): the length after the object header and
/// the bounds pointer, the elements after it; empty for a null array.
///
/// # Safety
/// `array` must be a managed array of references, or null.
pub unsafe fn array_items(array: *const u8) -> Vec<*const u8> {
    if array.is_null() {
        return Vec::new();
    }
    let ptr = size_of::<usize>();
    let len = unsafe { read::<usize>(array, 3 * ptr) }.min(4096);
    (0..len).map(|i| unsafe { read::<*const u8>(array, 4 * ptr + i * ptr) }).collect()
}

pub unsafe fn read<T: Copy>(base: *const u8, offset: usize) -> T {
    unsafe { (base.add(offset) as *const T).read_unaligned() }
}

/// Writes `value` at `offset` of the object at `base`.
///
/// # Safety
/// `base + offset` must hold a `T`.
pub unsafe fn write<T: Copy>(base: *mut u8, offset: usize, value: T) {
    unsafe { (base.add(offset) as *mut T).write_unaligned(value) }
}


/// The protections tried to write a method's IL, in order: `PAGE_EXECUTE_READWRITE`,
/// `PAGE_READWRITE`, `PAGE_WRITECOPY`.
const IL_PROTECTIONS: [u32; 3] = [0x40, 0x04, 0x08];

#[cfg(all(test, target_arch = "x86_64"))]
mod trampoline_tests {
    use super::{prologue_length, prologue_length_in, trampoline};

    /// Prologues the hooks took before IL2CPP's `cmp byte [rip + disp32], imm8` was known (the
    /// Mono games'): same length, and a trampoline holding the same bytes, then the jump back.
    const OLD: &[&[u8]] = &[
        &[
            0x55, 0x48, 0x8B, 0xEC, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x89, 0x75, 0xF8, 0x48, 0x89,
            0x7D, 0xF0,
        ],
        &[
            0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x8B, 0xD9, 0x48, 0x8B, 0xF1, 0x48, 0x8B,
            0xC2, 0x90,
        ],
        &[
            0x48, 0x89, 0x5C, 0x24, 0x08, 0x57, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x8B, 0xF9, 0x90,
            0x90, 0x90,
        ],
    ];

    fn padded(code: &[u8]) -> Vec<u8> {
        let mut v = code.to_vec();
        v.resize(64, 0xCC);
        v
    }

    #[test]
    fn old_prologues_unchanged() {
        for code in OLD {
            let code = padded(code);
            let len = prologue_length(&code, 14).expect("an old prologue");
            assert_eq!(prologue_length_in(&code, 14, true), Some(len));
            let (t, n) = trampoline(code.as_ptr() as *mut u8).expect("a trampoline");
            assert_eq!(n, len);
            let made = unsafe { std::slice::from_raw_parts(t as *const u8, len + 14) };
            assert_eq!(
                &made[..len],
                &code[..len],
                "the original's bytes, as they were"
            );
            assert_eq!(&made[len..len + 6], &[0xFF, 0x25, 0, 0, 0, 0]);
            assert_eq!(
                u64::from_le_bytes(made[len + 6..len + 14].try_into().unwrap()),
                code.as_ptr() as u64 + len as u64
            );
        }
    }

    #[test]
    fn rip_compare_only_in_trampolines() {
        // Speedstorm's: push rbx; sub rsp, 0x20; cmp byte [rip + 0x43b9851], 0; mov rbx, rcx
        let code = padded(&[
            0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x80, 0x3D, 0x51, 0x98, 0x3B, 0x04, 0x00, 0x48,
            0x8B, 0xD9,
        ]);
        assert_eq!(
            prologue_length(&code, 14),
            None,
            "the other hooks: as before"
        );
        assert_eq!(prologue_length_in(&code, 14, true), Some(16));
        let (t, n) = trampoline(code.as_ptr() as *mut u8).expect("a trampoline");
        assert_eq!(n, 16);
        let made = unsafe { std::slice::from_raw_parts(t as *const u8, 40) };
        let target = code.as_ptr() as u64 + 13 + 0x043B_9851;
        let mut want = vec![0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x50, 0x48, 0xB8];
        want.extend_from_slice(&target.to_le_bytes());
        want.extend_from_slice(&[
            0x80, 0x38, 0x00, 0x58, 0x48, 0x8B, 0xD9, 0xFF, 0x25, 0, 0, 0, 0,
        ]);
        want.extend_from_slice(&(code.as_ptr() as u64 + 16).to_le_bytes());
        assert_eq!(&made[..want.len()], &want[..]);
    }

    #[test]
    fn check_branch_relocated() {
        // OperatorUtil.get_CreditsPerSession: push rbx; sub rsp, 0x20; cmp byte [rip + ..], 0;
        // jne +0x1F
        let code = padded(&[
            0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x80, 0x3D, 0x57, 0x3F, 0x11, 0x04, 0x00, 0x75,
            0x1F, 0x48,
        ]);
        assert_eq!(prologue_length(&code, 14), None);
        let (t, n) = trampoline(code.as_ptr() as *mut u8).expect("a trampoline");
        assert_eq!(n, 15);
        // 6 bytes, the check (15), then the branch
        let made = unsafe { std::slice::from_raw_parts((t as *const u8).add(21), 30) };
        let mut want = vec![0x74, 0x0E, 0xFF, 0x25, 0, 0, 0, 0];
        want.extend_from_slice(&(code.as_ptr() as u64 + 15 + 0x1F).to_le_bytes());
        want.extend_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
        want.extend_from_slice(&(code.as_ptr() as u64 + 15).to_le_bytes());
        assert_eq!(made, &want[..]);
    }
}

#[cfg(test)]
mod il_protection_tests {
    use super::IL_PROTECTIONS;

    #[test]
    fn writable_without_execute_tried() {
        // a read-only file view takes read-write or write-copy, never execute
        assert_eq!(IL_PROTECTIONS[0], windows_sys::Win32::System::Memory::PAGE_EXECUTE_READWRITE);
        assert!(IL_PROTECTIONS.contains(&windows_sys::Win32::System::Memory::PAGE_READWRITE));
        assert!(IL_PROTECTIONS.contains(&windows_sys::Win32::System::Memory::PAGE_WRITECOPY));
    }
}
