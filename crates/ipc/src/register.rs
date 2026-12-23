//! Tells Chrome and Edge where to find the relay program.
use std::io;
use std::path::Path;
use std::ptr::null_mut;
use windows_sys::Win32::System::Registry::*;

pub const HOST_NAME: &str = "app.wormhole.host";
/// Derived from the public key in extension/manifest.json.
pub const EXTENSION_ID: &str = "fmadlehgpjklofhbimecedencjgdfcip";

/// Writes the relay's description into `data` and registers it for this account.
/// Safe to repeat: it runs at every start, so moving the app repairs itself.
pub fn register(host_exe: &Path, data: &Path) -> io::Result<()> {
    let file = data.join(format!("{HOST_NAME}.json"));
    let manifest = serde_json::json!({
        "name": HOST_NAME,
        "description": "Wormhole download manager",
        "path": host_exe,
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{EXTENSION_ID}/")],
    });
    std::fs::write(&file, serde_json::to_vec_pretty(&manifest)?)?;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let value = wide(&file.to_string_lossy());
    for browser in ["Google\\Chrome", "Microsoft\\Edge"] {
        let key = wide(&format!("Software\\{browser}\\NativeMessagingHosts\\{HOST_NAME}"));
        // SAFETY: NUL-terminated strings; the byte count includes the terminator.
        let code = unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), null_mut(), REG_SZ, value.as_ptr().cast(), (value.len() * 2) as u32)
        };
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code as i32));
        }
    }
    Ok(())
}
