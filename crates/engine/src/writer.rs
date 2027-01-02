//! Positioned writes into one sparse file, on dedicated threads.
use crate::error::{Error, Result};
use crate::sched::Sched;
use std::alloc::{Layout, alloc, dealloc};
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub const BUF: usize = 1 << 20;
const PAGE: usize = 4096;

/// A page-aligned buffer, as unbuffered disk writes require.
pub struct Buf {
    ptr: *mut u8,
    len: usize,
}
// SAFETY: Buf uniquely owns its allocation.
unsafe impl Send for Buf {}

impl Buf {
    fn layout() -> Layout {
        Layout::from_size_align(BUF, PAGE).unwrap()
    }
    pub fn new() -> Self {
        // SAFETY: the layout has a non-zero size.
        let ptr = unsafe { alloc(Self::layout()) };
        if ptr.is_null() {
            std::alloc::handle_alloc_error(Self::layout());
        }
        Self { ptr, len: 0 }
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// Appends as much of `data` as fits below `limit`; returns the count.
    pub fn push(&mut self, data: &[u8], limit: usize) -> usize {
        let n = data.len().min(limit.min(BUF).saturating_sub(self.len));
        // SAFETY: len + n <= BUF, and `data` cannot alias our private allocation.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), self.ptr.add(self.len), n) };
        self.len += n;
        n
    }
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: the first `len` bytes were initialised by `push`.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}
impl Default for Buf {
    fn default() -> Self {
        Self::new()
    }
}
impl Drop for Buf {
    fn drop(&mut self) {
        // SAFETY: allocated in `new` with the same layout.
        unsafe { dealloc(self.ptr, Self::layout()) }
    }
}

struct Job {
    offset: u64,
    buf: Buf,
    _permit: OwnedSemaphorePermit,
}

pub struct Writer {
    tx: Option<crossbeam_channel::Sender<Job>>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    memory: Arc<Semaphore>,
    pool: Arc<Mutex<Vec<Buf>>>,
    failure: Arc<Mutex<Option<io::Error>>>,
    /// Whatever is still queued after this moment is dropped.
    give_up: Arc<OnceLock<Instant>>,
    /// Data to collect before it is written. The cache takes small amounts well, and data
    /// that is written early is not in the way at the end.
    pub batch: usize,
    pub map: Option<Arc<Mapped>>,
}

fn open(path: &Path, unbuffered: bool) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).read(true);
    #[cfg(windows)]
    if unbuffered {
        use std::os::windows::fs::OpenOptionsExt;
        o.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_NO_BUFFERING);
    }
    #[cfg(not(windows))]
    let _ = unbuffered;
    o.open(path)
}

pub fn write_all_at(f: &File, mut data: &[u8], mut offset: u64) -> io::Result<()> {
    while !data.is_empty() {
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_write(f, data, offset)?;
        #[cfg(unix)]
        let n = std::os::unix::fs::FileExt::write_at(f, data, offset)?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        data = &data[n..];
        offset += n as u64;
    }
    Ok(())
}

/// A whole file as shared memory.
pub struct Mapped(#[cfg(windows)] windows_sys::Win32::Foundation::HANDLE);
// SAFETY: a section handle may be used from any thread.
unsafe impl Send for Mapped {}
unsafe impl Sync for Mapped {}

impl Mapped {
    /// The file must have its final size.
    pub fn new(path: &Path) -> io::Result<Self> {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::Memory::{CreateFileMappingW, PAGE_READWRITE};
            if !crate::platform::on_fixed_drive(path) {
                return Err(io::ErrorKind::Unsupported.into());
            }
            let f = open(path, false)?;
            // SAFETY: valid handle; the section keeps its own reference to the file.
            let h = unsafe { CreateFileMappingW(f.as_raw_handle(), std::ptr::null(), PAGE_READWRITE, 0, 0, std::ptr::null()) };
            if h.is_null() { Err(io::Error::last_os_error()) } else { Ok(Self(h)) }
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    /// Hands everything written so far to the file system. Flushing the file itself then brings
    /// it to the disk.
    pub fn flush(&self) -> io::Result<()> {
        #[cfg(windows)]
        // SAFETY: a view of the whole file, only used to name the range.
        unsafe {
            use windows_sys::Win32::System::Memory::{FILE_MAP_WRITE, FlushViewOfFile, MapViewOfFile, UnmapViewOfFile};
            let view = MapViewOfFile(self.0, FILE_MAP_WRITE, 0, 0, 0);
            if view.Value.is_null() {
                return Err(io::Error::last_os_error());
            }
            let result = if FlushViewOfFile(view.Value, 0) == 0 { Err(io::Error::last_os_error()) } else { Ok(()) };
            UnmapViewOfFile(view);
            result
        }
        #[cfg(not(windows))]
        Ok(())
    }

    fn write(&self, data: &[u8], offset: u64) -> io::Result<()> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
            use windows_sys::Win32::System::Memory::{FILE_MAP_WRITE, MapViewOfFile, UnmapViewOfFile};
            use windows_sys::Win32::System::Threading::GetCurrentProcess;
            // Views begin at multiples of 64 kB.
            let from = offset & !0xffff;
            let skip = (offset - from) as usize;
            // SAFETY: the view covers exactly the bytes written. If the disk fails, touching a view
            // directly would end the program; WriteProcessMemory reports an error instead.
            unsafe {
                let view = MapViewOfFile(self.0, FILE_MAP_WRITE, (from >> 32) as u32, from as u32, skip + data.len());
                if view.Value.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let mut n = 0;
                let ok = WriteProcessMemory(GetCurrentProcess(), view.Value.byte_add(skip), data.as_ptr().cast(), data.len(), &mut n);
                let result = if ok == 0 { Err(io::Error::last_os_error()) } else if n < data.len() { Err(io::ErrorKind::WriteZero.into()) } else { Ok(()) };
                UnmapViewOfFile(view);
                result
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (data, offset);
            Err(io::ErrorKind::Unsupported.into())
        }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: created in `new`, closed once.
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0)
        };
    }
}

/// Creates (or reopens) the part file at its final size. If it is `sparse`, Windows need not
/// fill the gaps with zeros.
pub fn prepare(path: &Path, len: Option<u64>, sparse: bool) -> io::Result<()> {
    let f = OpenOptions::new().write(true).read(true).create(true).truncate(false).open(path)?;
    if sparse {
        crate::platform::set_sparse(&f, true);
    }
    if let Some(len) = len
        && f.metadata()?.len() != len
    {
        f.set_len(len)?;
    }
    Ok(())
}

pub fn free_space(dir: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        // SAFETY: `wide` is NUL-terminated and outlives the call.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free)
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        None
    }
}

impl Writer {
    pub fn new(path: &Path, sched: Arc<Sched>, threads: usize, memory: usize, unbuffered: bool, mapped: bool) -> Result<Self> {
        let map = if mapped { Mapped::new(path).ok().map(Arc::new) } else { None };
        let (tx, rx) = crossbeam_channel::unbounded::<Job>();
        let pool = Arc::new(Mutex::new(Vec::new()));
        let failure = Arc::new(Mutex::new(None));
        let give_up = Arc::new(OnceLock::new());
        let mut handles = Vec::new();
        for _ in 0..threads.max(1) {
            // Windows serialises writes that share a file handle, so each thread opens its own.
            let normal = open(path, false).map_err(Error::Disk)?;
            let direct = if unbuffered { open(path, true).ok() } else { None };
            let map = map.clone();
            let (rx, pool, failure, give_up, sched) = (rx.clone(), pool.clone(), failure.clone(), give_up.clone(), sched.clone());
            handles.push(std::thread::spawn(move || {
                for Job { offset, mut buf, _permit } in rx {
                    let late = give_up.get().is_some_and(|&t| Instant::now() > t);
                    if late || failure.lock().unwrap().is_some() {
                        continue;
                    }
                    let aligned = buf.len() % PAGE == 0 && offset % PAGE as u64 == 0;
                    let file = direct.as_ref().filter(|_| aligned).unwrap_or(&normal);
                    let written = match &map {
                        Some(m) => m.write(buf.as_slice(), offset),
                        None => write_all_at(file, buf.as_slice(), offset),
                    };
                    match written {
                        Ok(()) => sched.mark_done(offset, offset + buf.len() as u64),
                        Err(e) => {
                            *failure.lock().unwrap() = Some(e);
                            continue;
                        }
                    }
                    buf.len = 0;
                    pool.lock().unwrap().push(buf);
                }
            }));
        }
        Ok(Self {
            tx: Some(tx),
            threads: Mutex::new(handles),
            memory: Arc::new(Semaphore::new((memory / BUF).max(4))),
            pool,
            failure,
            give_up,
            map,
            batch: if unbuffered { BUF } else { 128 << 10 },
        })
    }

    /// Waits when the memory limit is reached, which slows the network to disk speed.
    pub async fn buffer(&self) -> (Buf, OwnedSemaphorePermit) {
        let permit = self.memory.clone().acquire_owned().await.expect("never closed");
        let buf = self.pool.lock().unwrap().pop().unwrap_or_default();
        (buf, permit)
    }

    pub fn write(&self, offset: u64, buf: Buf, permit: OwnedSemaphorePermit) {
        if !buf.is_empty() {
            let _ = self.tx.as_ref().unwrap().send(Job { offset, buf, _permit: permit });
        }
    }

    pub fn take_error(&self) -> Option<io::Error> {
        self.failure.lock().unwrap().as_ref().map(|e| io::Error::new(e.kind(), e.to_string()))
    }

    /// Drops what cannot be written within this time. It is never marked as done, so
    /// resuming fetches it again.
    pub fn hurry(&self, limit: Duration) {
        let _ = self.give_up.set(Instant::now() + limit);
    }

    /// Writes everything queued and stops the threads.
    pub fn close(mut self) -> Result<()> {
        self.tx.take();
        for t in self.threads.lock().unwrap().drain(..) {
            let _ = t.join();
        }
        self.take_error().map_or(Ok(()), |e| Err(Error::Disk(e)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::Tuning;

    #[cfg(windows)]
    #[test]
    fn mapped_writes_land_where_they_belong() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("m");
        let len = 3 * BUF + 12_345;
        prepare(&path, Some(len as u64), true).unwrap();
        let want: Vec<u8> = (0..len).map(|i| (i * 7 / 5) as u8).collect();
        let m = Mapped::new(&path).unwrap();
        let mut parts: Vec<_> = want.chunks(100_001).enumerate().collect();
        parts.reverse();
        for (i, p) in parts {
            m.write(p, i as u64 * 100_001).unwrap();
        }
        assert!(m.write(&[1; 10], len as u64 + (1 << 20)).is_err(), "past the end");
        m.flush().unwrap();
        drop(m);
        assert!(std::fs::read(&path).unwrap() == want);
    }

    #[tokio::test]
    async fn data_dropped_when_closing_early_is_never_marked_done() {
        for (limit, all) in [(None, true), (Some(Duration::ZERO), false)] {
            let dir = tempfile::TempDir::new().unwrap();
            let (path, len) = (dir.path().join("a"), 64 * BUF as u64);
            prepare(&path, Some(len), true).unwrap();
            let tuning = Tuning { steal: false, hedge: false, recycle: false, thrifty: false, request_cost: None, max_chunk: len };
            let sched = Arc::new(Sched::new(len, Default::default(), tuning));
            let w = Writer::new(&path, sched.clone(), 1, len as usize, true, false).unwrap();
            for i in 0..64 {
                // With half still to come, so that it does not matter how fast the disk is.
                if let Some(d) = limit.filter(|_| i == 32) {
                    w.hurry(d);
                }
                let (mut buf, permit) = w.buffer().await;
                buf.push(&vec![7; BUF], BUF);
                w.write(i * BUF as u64, buf, permit);
            }
            w.close().unwrap();
            let data = std::fs::read(&path).unwrap();
            for (s, e) in sched.done().to_vec() {
                assert!(data[s as usize..e as usize].iter().all(|&b| b == 7));
            }
            assert_eq!(sched.done().total() == len, all);
        }
    }
}
