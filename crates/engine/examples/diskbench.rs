//! Compares ways of writing one sparse file the way a download does: 1 MiB blocks, 16 pieces at once.
//! usage: diskbench <folder> <MiB> <rounds> [pause in ms]
//! SSDs stall when their fast cache is full, so keep the size small and the pause long.
#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    use std::time::Instant;
    let a: Vec<String> = std::env::args().collect();
    let (dir, blocks, rounds) = (std::path::PathBuf::from(&a[1]), a[2].parse::<u64>().unwrap(), a[3].parse::<usize>().unwrap());
    let pause = a.get(4).map_or(2000, |p| p.parse().unwrap());
    let blocks = blocks / 16 * 16;
    let order: Vec<u64> = (0..blocks).map(|i| (i % 16) * (blocks / 16) + i / 16).collect();
    let mut buf = win::Block::new();
    let mut x = 1u64;
    for b in buf.0.iter_mut() {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *b = (x >> 56) as u8;
    }
    type Run<'a> = Box<dyn Fn(&std::path::Path) + 'a>;
    let (order, buf) = (&order, &buf.0);
    let modes: Vec<(&str, Run)> = vec![
        ("buffered, 4 threads", Box::new(|p| win::threads(p, order, buf, 4, false))),
        ("unbuffered, 4 threads", Box::new(|p| win::threads(p, order, buf, 4, true))),
        ("unbuffered, 8 threads", Box::new(|p| win::threads(p, order, buf, 8, true))),
        ("IoRing, 4 at once", Box::new(|p| win::ring(p, order, buf, 4))),
        ("IoRing, 16 at once", Box::new(|p| win::ring(p, order, buf, 16))),
    ];
    let mut got = vec![vec![]; modes.len()];
    for round in 0..rounds {
        for i in 0..modes.len() {
            let m = (i + round) % modes.len();
            let path = dir.join(format!("diskbench-{}.tmp", std::process::id()));
            wormhole_engine::writer::prepare(&path, Some(blocks << 20), true).unwrap();
            let t = Instant::now();
            modes[m].1(&path);
            let written = t.elapsed().as_secs_f64();
            std::fs::OpenOptions::new().write(true).open(&path).unwrap().sync_all().unwrap();
            got[m].push((t.elapsed().as_secs_f64(), written));
            if round == 0 {
                let data = std::fs::read(&path).unwrap();
                assert!(data.chunks(1 << 20).all(|c| c == &buf[..]), "{} wrote wrong data", modes[m].0);
            }
            std::fs::remove_file(&path).unwrap();
            // Let the drive empty its fast cache a little.
            std::thread::sleep(std::time::Duration::from_millis(pause));
        }
    }
    for (m, mut v) in modes.iter().zip(got) {
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        let speed = |s: f64| (blocks << 20) as f64 / 1e6 / s;
        let (mid, best, worst) = (v[v.len() / 2], v[0], v[v.len() - 1]);
        println!("{:22} median {:5.0} MB/s with flush (range {:.0}-{:.0})", m.0, speed(mid.0), speed(worst.0), speed(best.0));
    }
}

#[cfg(windows)]
mod win {
    use std::fs::{File, OpenOptions};
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use windows_sys::Win32::Storage::FileSystem::*;

    #[repr(align(4096))]
    pub struct Block(pub [u8; 1 << 20]);
    impl Block {
        pub fn new() -> Box<Self> {
            // SAFETY: all-zero bytes are a valid byte array, and the box has the type's layout.
            unsafe { Box::new_zeroed().assume_init() }
        }
    }

    fn open(p: &Path, direct: bool) -> File {
        OpenOptions::new().read(true).write(true).custom_flags(if direct { FILE_FLAG_NO_BUFFERING } else { 0 }).open(p).unwrap()
    }

    pub fn threads(p: &Path, order: &[u64], buf: &[u8], n: usize, direct: bool) {
        let next = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..n {
                s.spawn(|| {
                    let f = open(p, direct);
                    while let Some(b) = order.get(next.fetch_add(1, Relaxed)) {
                        wormhole_engine::writer::write_all_at(&f, buf, b << 20).unwrap();
                    }
                });
            }
        });
    }

    pub fn ring(p: &Path, order: &[u64], buf: &[u8], depth: usize) {
        let f = OpenOptions::new().read(true).write(true).custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_OVERLAPPED).open(p).unwrap();
        let ok = |what: &str, r: i32| assert!(r >= 0, "{what}: {r:#x}");
        // SAFETY: the file and the buffer outlive the ring, and every write finishes before it is closed.
        unsafe {
            let mut ring = std::mem::zeroed();
            ok("create", CreateIoRing(IORING_VERSION_3, std::mem::zeroed(), 64, 128, &mut ring));
            let (mut next, mut live, mut done) = (0, 0, 0);
            while done < order.len() {
                while live < depth && next < order.len() {
                    let file = IORING_HANDLE_REF { Kind: IORING_REF_RAW, Handle: IORING_HANDLE_REF_0 { Handle: f.as_raw_handle() } };
                    let data = IORING_BUFFER_REF { Kind: IORING_REF_RAW, Buffer: IORING_BUFFER_REF_0 { Address: buf.as_ptr() as *mut _ } };
                    ok("build", BuildIoRingWriteFile(ring, file, data, buf.len() as u32, order[next] << 20, FILE_WRITE_FLAGS_NONE, next, 0));
                    next += 1;
                    live += 1;
                }
                ok("submit", SubmitIoRing(ring, 1, u32::MAX, std::ptr::null_mut()));
                let mut c: IORING_CQE = std::mem::zeroed();
                while PopIoRingCompletion(ring, &mut c) == 0 {
                    ok("write", c.ResultCode);
                    assert_eq!(c.Information, buf.len());
                    live -= 1;
                    done += 1;
                }
            }
            CloseIoRing(ring);
        }
    }
}
