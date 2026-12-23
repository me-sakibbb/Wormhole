//! Encrypts cookies and login headers so only this Windows account can read them.

#[cfg(windows)]
fn call(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::*;
    let input = CRYPT_INTEGER_BLOB { cbData: data.len().try_into().ok()?, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let (none, ui) = (std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN);
    // SAFETY: both blobs are valid for the call, and `out` is freed below as documented.
    unsafe {
        let ok = if protect {
            CryptProtectData(&input, std::ptr::null(), none, std::ptr::null(), none.cast(), ui, &mut out)
        } else {
            CryptUnprotectData(&input, std::ptr::null_mut(), none, std::ptr::null(), none.cast(), ui, &mut out)
        };
        if ok == 0 {
            return None;
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Some(v)
    }
}

#[cfg(not(windows))]
fn call(_: &[u8], _: bool) -> Option<Vec<u8>> {
    None // Without system encryption, secrets are not stored at all.
}

pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
    call(data, true)
}

pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    call(data, false)
}
