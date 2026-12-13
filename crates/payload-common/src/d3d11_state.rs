//! `ID3D11Device1::CreateDeviceContextState`'s flags (the overlays drawing in a context state of
//! their own).

/// The flags for a device made with `creation` flags (`ID3D11Device::GetCreationFlags`):
/// Windows wants the context state single-threaded exactly when the device is
/// (`D3D11_CREATE_DEVICE_SINGLETHREADED`), else `E_INVALIDARG`; DXVK takes any.
pub fn context_state_flags(creation: u32) -> u32 {
    creation & 1
}

/// [`context_state_flags`] of `device` (an `ID3D11Device`).
pub fn device_context_state_flags(device: *mut std::ffi::c_void) -> u32 {
    type GetCreationFlags = unsafe extern "system" fn(*mut std::ffi::c_void) -> u32;
    let vtable = unsafe { *(device as *const *const usize) };
    let f: GetCreationFlags = unsafe { std::mem::transmute(*vtable.add(38)) };
    context_state_flags(unsafe { f(device) })
}

#[cfg(test)]
mod tests {
    use super::context_state_flags;

    #[test]
    fn single_threaded_as_the_device() {
        assert_eq!(context_state_flags(0), 0);
        // D3D11_CREATE_DEVICE_SINGLETHREADED | BGRA_SUPPORT
        assert_eq!(context_state_flags(0x21), 1);
        // DEBUG | BGRA_SUPPORT
        assert_eq!(context_state_flags(0x22), 0);
    }
}
