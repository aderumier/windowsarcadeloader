//! Drive letter redirection for path arguments of hooked file APIs.

/// A path argument, rewritten when it points to the redirected drive.
pub struct Redirected<T> {
    pub(crate) original: *const T,
    pub(crate) replaced: Option<Vec<T>>,
}

impl<T> Redirected<T> {
    /// Pointer to pass to the original API (valid while `self` lives).
    pub fn ptr(&self) -> *const T {
        self.replaced.as_ref().map_or(self.original, |v| v.as_ptr())
    }

    /// The path was rewritten.
    pub fn is_replaced(&self) -> bool {
        self.replaced.is_some()
    }

    /// A replacement path; `path` must end with a NUL.
    pub fn replaced(path: Vec<T>) -> Self {
        Redirected { original: std::ptr::null(), replaced: Some(path) }
    }
}

/// Rewrites `X:\rest` (or `X:/rest`, `X:`) to `target\rest`, for narrow (u8) or wide
/// (u16) NUL terminated strings. Other paths, including drive-relative `X:file`, are kept.
///
/// # Safety
/// `path` must be null or a valid NUL terminated string.
pub unsafe fn rewrite_drive<T>(path: *const T, drive: u8, target: &[T]) -> Redirected<T>
where
    T: Copy + Into<u32> + From<u8>,
{
    let mut out = Redirected { original: path, replaced: None };
    if path.is_null() {
        return out;
    }
    let mut len = 0;
    while unsafe { (*path.add(len)).into() } != 0 {
        len += 1;
    }
    let s = unsafe { std::slice::from_raw_parts(path, len) };
    let c = |i: usize| s.get(i).map_or(0, |v| (*v).into());
    let on_drive = c(0) == drive.to_ascii_uppercase() as u32 || c(0) == drive.to_ascii_lowercase() as u32;
    if !on_drive || c(1) != b':' as u32 || !matches!(c(2), 0 | 0x5C | 0x2F) {
        return out;
    }
    let mut new: Vec<T> = target.to_vec();
    if len > 3 {
        new.push(T::from(b'\\'));
        new.extend_from_slice(&s[3..]);
    }
    new.push(T::from(0));
    out.replaced = Some(new);
    out
}

/// Rewrites a path in the folder `prefix` (`C:\\Gvr`: ASCII letters compared without case, `/`
/// taken for `\\`, given lower case with `\\` separators and no trailing one) to `target\\rest`.
/// Other paths, including `C:\\Gvr2`, are kept.
///
/// # Safety
/// `path` must be null or a valid NUL terminated string.
pub unsafe fn rewrite_folder<T>(path: *const T, prefix: &[u16], target: &[T]) -> Redirected<T>
where
    T: Copy + Into<u32> + From<u8>,
{
    let mut out = Redirected { original: path, replaced: None };
    if path.is_null() || prefix.is_empty() {
        return out;
    }
    let mut len = 0;
    while unsafe { (*path.add(len)).into() } != 0 {
        len += 1;
    }
    let s = unsafe { std::slice::from_raw_parts(path, len) };
    if len < prefix.len() {
        return out;
    }
    let norm = |c: u32| match c {
        0x2F => 0x5C,
        0x41..=0x5A => c + 0x20,
        _ => c,
    };
    if !s.iter().zip(prefix).all(|(c, p)| norm((*c).into()) == *p as u32) {
        return out;
    }
    if !matches!(s.get(prefix.len()).map(|c| (*c).into()), None | Some(0x5C | 0x2F)) {
        return out;
    }
    let mut new: Vec<T> = target.to_vec();
    new.extend_from_slice(&s[prefix.len()..]);
    new.push(T::from(0));
    out.replaced = Some(new);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(path: &str) -> String {
        let p: Vec<u8> = path.bytes().chain([0]).collect();
        let r = unsafe { rewrite_drive(p.as_ptr(), b'D', b"C:\\game\\WindowsLoader") };
        let out = unsafe { std::ffi::CStr::from_ptr(r.ptr().cast()) };
        out.to_string_lossy().into_owned()
    }

    #[test]
    fn redirects_drive() {
        assert_eq!(run("D:\\AH21\\save.bin"), "C:\\game\\WindowsLoader\\AH21\\save.bin");
        assert_eq!(run("d:/x"), "C:\\game\\WindowsLoader\\x");
        assert_eq!(run("D:\\"), "C:\\game\\WindowsLoader");
        assert_eq!(run("D:"), "C:\\game\\WindowsLoader");
        assert_eq!(run("C:\\D:\\x"), "C:\\D:\\x");
        assert_eq!(run("Data.bin"), "Data.bin");
        assert_eq!(run("D:file"), "D:file");
    }

    fn folder(path: &str) -> String {
        let p: Vec<u8> = path.bytes().chain([0]).collect();
        let prefix: Vec<u16> = "c:\\gvr".encode_utf16().collect();
        let r = unsafe { rewrite_folder(p.as_ptr(), &prefix, b"E:\\run\\Gvr") };
        let out = unsafe { std::ffi::CStr::from_ptr(r.ptr().cast()) };
        out.to_string_lossy().into_owned()
    }

    #[test]
    fn redirects_folder() {
        assert_eq!(folder("C:\\Gvr\\save.dat"), "E:\\run\\Gvr\\save.dat");
        assert_eq!(folder("c:/GVR/a/b"), "E:\\run\\Gvr/a/b");
        assert_eq!(folder("C:\\Gvr"), "E:\\run\\Gvr");
        assert_eq!(folder("C:\\Gvr\\"), "E:\\run\\Gvr\\");
        assert_eq!(folder("C:\\Gvr2\\x"), "C:\\Gvr2\\x");
        assert_eq!(folder("C:\\Gv"), "C:\\Gv");
        assert_eq!(folder("D:\\Gvr\\x"), "D:\\Gvr\\x");
    }

    #[test]
    fn wide() {
        let p: Vec<u16> = "D:\\a".encode_utf16().chain([0]).collect();
        let t: Vec<u16> = "E:\\t".encode_utf16().collect();
        let r = unsafe { rewrite_drive(p.as_ptr(), b'D', &t) };
        let out = unsafe { std::slice::from_raw_parts(r.ptr(), 7) };
        assert_eq!(String::from_utf16_lossy(out), "E:\\t\\a\0");
    }
}
