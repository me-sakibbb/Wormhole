//! Keeps other accounts on this PC away from the pipe, which carries login cookies.
use std::fs::File;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// Runs `f` with this account's SID.
fn with_user<T>(f: impl FnOnce(PSID) -> io::Result<T>) -> io::Result<T> {
    // u64 elements give the alignment that TOKEN_USER needs.
    let mut buf = [0u64; 32];
    let mut token: HANDLE = null_mut();
    let mut len = 0;
    // SAFETY: the buffer is large enough for any TOKEN_USER (at most 84 bytes) and its
    // size is passed; the token is closed on every path.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), size_of_val(&buf) as u32, &mut len);
        let error = io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 {
            return Err(error);
        }
        f((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

pub fn user_sid() -> io::Result<String> {
    with_user(|sid| {
        let mut text = null_mut();
        // SAFETY: `sid` is valid; the returned NUL-terminated string is freed once.
        unsafe {
            if ConvertSidToStringSidW(sid, &mut text) == 0 {
                return Err(io::Error::last_os_error());
            }
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            Ok(s)
        }
    })
}

/// Security attributes that admit only the current account, and make it the owner.
pub struct OnlyThisUser {
    attributes: SECURITY_ATTRIBUTES,
}

impl OnlyThisUser {
    pub fn new() -> io::Result<Self> {
        let sid = user_sid()?;
        let text: Vec<u16> = format!("O:{sid}D:P(A;;GA;;;{sid})").encode_utf16().chain([0]).collect();
        let mut descriptor = null_mut();
        // SAFETY: `text` is NUL-terminated; the descriptor is freed in Drop.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), SDDL_REVISION_1, &mut descriptor, null_mut())
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let size = size_of::<SECURITY_ATTRIBUTES>() as u32;
        Ok(Self { attributes: SECURITY_ATTRIBUTES { nLength: size, lpSecurityDescriptor: descriptor, bInheritHandle: 0 } })
    }
    pub fn as_ptr(&mut self) -> *mut std::ffi::c_void {
        (&raw mut self.attributes).cast()
    }
}

impl Drop for OnlyThisUser {
    fn drop(&mut self) {
        // SAFETY: allocated by the conversion function, which documents LocalFree.
        unsafe { LocalFree(self.attributes.lpSecurityDescriptor) };
    }
}

pub fn check_owner(pipe: &File) -> io::Result<()> {
    let (mut owner, mut descriptor) = (null_mut(), null_mut());
    // SAFETY: valid handle; `owner` points into `descriptor`, freed after its last use.
    unsafe {
        let code = GetSecurityInfo(
            pipe.as_raw_handle() as _,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        );
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        let mine = with_user(|sid| Ok(EqualSid(sid, owner) != 0));
        LocalFree(descriptor);
        if mine? { Ok(()) } else { Err(io::Error::new(io::ErrorKind::PermissionDenied, "pipe belongs to another account")) }
    }
}
