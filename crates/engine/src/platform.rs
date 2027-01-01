//! Small Windows integrations.
use std::fs::File;
use std::io;
use std::path::Path;

/// Prevents sleep while alive.
pub struct KeepAwake(#[allow(dead_code)] std::sync::mpsc::Sender<()>);

impl Default for KeepAwake {
    fn default() -> Self {
        Self::new()
    }
}

impl KeepAwake {
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        // The request lasts as long as the thread that made it.
        std::thread::spawn(move || {
            #[cfg(windows)]
            {
                use windows_sys::Win32::System::Power::*;
                // SAFETY: plain flag argument.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
            }
            let _ = rx.recv();
        });
        Self(tx)
    }
}

/// Memory that programs could still use, in bytes.
pub fn free_memory() -> Option<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: all-zero is valid for this plain structure, and its length is set as required.
        unsafe {
            let mut m: MEMORYSTATUSEX = std::mem::zeroed();
            m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
            (GlobalMemoryStatusEx(&mut m) != 0).then_some(m.ullAvailPhys)
        }
    }
    #[cfg(not(windows))]
    None
}

/// Turns sparse mode on, or off again once every byte is present. Some programs,
/// such as Hyper-V, refuse sparse files.
pub fn set_sparse(f: &File, on: bool) {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_SPARSE};
        let flag = on as u8;
        let mut returned = 0u32;
        // Failure is harmless: FAT drives have no sparse files and simply run slower.
        // SAFETY: valid handle; the input buffer is one BOOLEAN as documented.
        unsafe {
            DeviceIoControl(
                f.as_raw_handle() as _,
                FSCTL_SET_SPARSE,
                (&raw const flag).cast(),
                1,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
    }
    #[cfg(not(windows))]
    let _ = (f, on);
}

pub fn is_sparse(f: &File) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_SPARSE_FILE;
        f.metadata().is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE != 0)
    }
    #[cfg(not(windows))]
    {
        let _ = f;
        false
    }
}

/// Whether the file is on a drive that belongs to this PC. Memory mapped to a network drive or a
/// memory card can lose data without a word.
pub fn on_fixed_drive(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};
        const FIXED: u32 = 3;
        let Ok(path) = std::path::absolute(path) else { return false };
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut root = vec![0u16; wide.len() + 2];
        // SAFETY: both texts end with a zero, and the length given is that of `root`.
        unsafe { GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), root.len() as u32) != 0 && GetDriveTypeW(root.as_ptr()) == FIXED }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

static LATER: std::sync::Mutex<Vec<std::thread::JoinHandle<()>>> = std::sync::Mutex::new(Vec::new());

/// Whether Windows should keep the file in memory while there is room. Counts for handles opened
/// afterwards.
pub fn set_temporary(path: &Path, on: bool) {
    #[cfg(windows)]
    {
        use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
        use windows_sys::Win32::Storage::FileSystem::*;
        let Ok(now) = path.metadata().map(|m| m.file_attributes()) else { return };
        let rest = now & (FILE_ATTRIBUTE_ARCHIVE | FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED);
        let new = if on { rest | FILE_ATTRIBUTE_TEMPORARY } else { rest };
        if (now & FILE_ATTRIBUTE_TEMPORARY != 0) != on {
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            // SAFETY: `wide` is NUL-terminated and outlives the call.
            unsafe { SetFileAttributesW(wide.as_ptr(), if new == 0 { FILE_ATTRIBUTE_NORMAL } else { new }) };
        }
    }
    #[cfg(not(windows))]
    let _ = (path, on);
}

/// Removes the sparse and temporary marks in the background. Windows first writes the whole file to disk for that.
pub fn unmark_later(path: &Path) {
    let path = path.to_path_buf();
    if let Some(files) = POSTPONED.lock().unwrap().as_mut() {
        files.push(path);
        return;
    }
    let work = std::thread::spawn(move || unmark(&path));
    let mut all = LATER.lock().unwrap();
    all.retain(|w| !w.is_finished());
    all.push(work);
}

pub fn unmark(path: &Path) {
    set_temporary(path, false);
    let mut o = std::fs::OpenOptions::new();
    o.write(true);
    // This right is enough, and the user can already start the file meanwhile.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::access_mode(&mut o, {
        use windows_sys::Win32::Storage::FileSystem::{FILE_READ_ATTRIBUTES, FILE_WRITE_ATTRIBUTES};
        FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES
    });
    // Asking for it writes the whole file to disk, even if there is no mark.
    if let Ok(f) = o.open(path)
        && is_sparse(&f)
    {
        set_sparse(&f, false);
    }
}

static POSTPONED: std::sync::Mutex<Option<Vec<std::path::PathBuf>>> = std::sync::Mutex::new(None);

/// From now on `unmark_later` only collects the files, for a program that ends right away: a
/// process cannot end while one of its threads waits for the disk.
pub fn postpone() {
    POSTPONED.lock().unwrap().get_or_insert_default();
}

/// The files collected since `postpone`.
pub fn postponed() -> Vec<std::path::PathBuf> {
    POSTPONED.lock().unwrap().as_mut().map(std::mem::take).unwrap_or_default()
}

/// Programs started from now on do not hold on to this one's output. Whoever reads it would
/// otherwise wait for them too.
#[cfg(windows)]
pub fn keep_output_to_itself() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    for h in [std::io::stdin().as_raw_handle(), std::io::stdout().as_raw_handle(), std::io::stderr().as_raw_handle()] {
        // SAFETY: an invalid handle only makes the call fail.
        unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0) };
    }
}

/// Lets the work of `unmark_later` end. For a program that is about to close.
pub fn finish_later_work() {
    let all = std::mem::take(&mut *LATER.lock().unwrap());
    all.into_iter().for_each(|w| drop(w.join()));
}

/// Windows and Hyper-V refuse to open disc images that are marked as sparse.
pub fn is_disc_image(path: &Path) -> bool {
    let kind = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    matches!(&kind[..], "iso" | "img" | "vhd" | "vhdx" | "avhd" | "avhdx" | "vhds" | "vmdk" | "vdi" | "qcow2")
}

/// Marks the file as coming from the internet so SmartScreen still checks it.
pub fn mark_of_the_web(path: &Path, url: &url::Url) {
    if cfg!(windows) {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        // Only the site is recorded; full links can contain private tokens.
        let origin = url.origin();
        let host = if origin.is_tuple() { format!("HostUrl={}/\r\n", origin.ascii_serialization()) } else { String::new() };
        let _ = std::fs::write(stream, format!("[ZoneTransfer]\r\nZoneId=3\r\n{host}"));
    }
}

/// Opens a file so that `rename_open` works on it. Without the right to write, because Windows
/// refuses to start a program that somebody has open for writing.
pub fn open_to_rename(path: &Path) -> io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true).write(true);
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::*;
        std::os::windows::fs::OpenOptionsExt::access_mode(&mut o, DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES);
    }
    o.open(path)
}

/// Renames an open file, without opening it again. Never replaces another file.
pub fn rename_open(f: &File, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::*;
        let to: Vec<u16> = std::path::absolute(to)?.as_os_str().encode_wide().collect();
        let size = size_of::<FILE_RENAME_INFO>() + to.len() * 2;
        // Of u64, for the alignment.
        let mut room = vec![0u64; size.div_ceil(8)];
        let info = room.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        // SAFETY: `room` holds the structure, the name after it, and a final zero.
        let ok = unsafe {
            (*info).FileNameLength = (to.len() * 2) as u32;
            std::ptr::copy_nonoverlapping(to.as_ptr(), (&raw mut (*info).FileName).cast(), to.len());
            SetFileInformationByHandle(f.as_raw_handle(), FileRenameInfo, info.cast(), size as u32)
        };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }
    #[cfg(not(windows))]
    {
        let _ = (f, to);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Renames, retrying briefly because virus scanners may hold new files open.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Err(e) if tries < 20 && e.kind() == io::ErrorKind::PermissionDenied => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            r => return r,
        }
    }
}

/// Keeps downloads moving while other programs are busy.
pub fn raise_priority() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::*;
        // SAFETY: the pseudo-handle for this process is always valid.
        unsafe { SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS) };
    }
}

pub const LARGEST_ON_FAT32: u64 = u32::MAX as u64;

/// Old USB sticks use this format. Its files cannot be larger than 4 GB.
pub fn is_fat32(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
        let Ok(path) = std::path::absolute(path) else { return false };
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let (mut root, mut format) = ([0u16; 512], [0u16; 32]);
        let none = std::ptr::null_mut();
        // SAFETY: the path ends with a zero, and both buffers are passed with their true sizes.
        let ok = unsafe {
            GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), 512) != 0
                && GetVolumeInformationW(root.as_ptr(), none, 0, none.cast(), none.cast(), none.cast(), format.as_mut_ptr(), 32) != 0
        };
        ok && String::from_utf16_lossy(&format).starts_with("FAT")
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

/// A plain Windows message, for when there is no window to show it in. Waits for the user.
pub fn message(title: &str, text: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_SETFOREGROUND, MessageBoxW};
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (title, text) = (wide(title), wide(text));
        // SAFETY: both texts end with a zero and outlive the call.
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_ICONERROR | MB_SETFOREGROUND) };
    }
    #[cfg(not(windows))]
    eprintln!("{title}: {text}");
}
