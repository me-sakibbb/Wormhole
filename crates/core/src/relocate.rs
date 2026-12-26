//! Moves a finished download to another folder, which may be on another drive.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::{fs, io};
use wormhole_engine::filename;

/// The original stays in place unless the whole move succeeds.
pub fn relocate(from: &Path, dir: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let name = from.file_name().unwrap_or_default().to_string_lossy();
    move_to(from, dir, &name)
}

/// Moves subtitles next to their video as "<video>.<language>.srt", the way players expect.
pub fn beside(from: &Path, video: &Path) -> io::Result<PathBuf> {
    let name = from.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut ends = name.rsplitn(3, '.');
    let (kind, language) = (ends.next().unwrap_or("srt"), ends.next().unwrap_or(""));
    let name = format!("{}.{language}.{kind}", video.file_stem().unwrap_or_default().to_string_lossy());
    move_to(from, video.parent().unwrap_or(Path::new("")), &name)
}

fn move_to(from: &Path, dir: &Path, name: &str) -> io::Result<PathBuf> {
    match filename::place(from, dir, name) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => copy_over(from, dir, name),
        r => r,
    }
}

/// Copies under a temporary name, so that a half-copied file never looks finished.
fn copy_over(from: &Path, dir: &Path, name: &str) -> io::Result<PathBuf> {
    // Two files with the same name may be on their way at once.
    static COPIES: AtomicU32 = AtomicU32::new(0);
    let half = dir.join(format!("{name}.{}.whmove", COPIES.fetch_add(1, Relaxed)));
    let to = copy(from, &half).and_then(|()| filename::place(&half, dir, name)).inspect_err(|_| {
        let _ = remove(&half);
    })?;
    // The copy is complete; a locked original is only a leftover.
    let _ = remove(from);
    Ok(to)
}

fn copy(from: &Path, to: &Path) -> io::Result<()> {
    if !from.is_dir() {
        // Also copies the mark that the file came from the internet.
        fs::copy(from, to)?;
        return fs::OpenOptions::new().write(true).open(to)?.sync_all();
    }
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)? {
        let e = e?;
        copy(&e.path(), &to.join(e.file_name()))?;
    }
    Ok(())
}

fn remove(p: &Path) -> io::Result<()> {
    if p.is_dir() { fs::remove_dir_all(p) } else { fs::remove_file(p) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copying_moves_files_and_folders() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        fs::create_dir_all(a.join("inner")).unwrap();
        fs::write(a.join("inner/x"), "hello").unwrap();
        copy_over(&a, d.path(), "b").unwrap();
        assert_eq!(fs::read(b.join("inner/x")).unwrap(), b"hello");
        assert!(!a.exists());
        copy_over(&b.join("inner/x"), d.path(), "y").unwrap();
        assert_eq!(fs::read(d.path().join("y")).unwrap(), b"hello");
        assert!(!b.join("inner/x").exists());
        assert!(copy_over(&d.path().join("missing"), d.path(), "z").is_err());
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2);
    }
}
