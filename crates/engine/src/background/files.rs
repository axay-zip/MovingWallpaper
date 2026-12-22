//! Our own files: copies, stills, and what can be told from their names.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Folder and start of the name of our stills. Both together tell them from
/// the person's pictures, even if the app's folder has changed since.
pub const STILLS: (&str, &str) = ("stills", "live-still-");
/// The same for the copies of the person's pictures.
pub const ORIGINALS: (&str, &str) = ("originals", "own-background-");

/// Called after every change of a file, so that tests can stop right there.
pub fn step() {
    #[cfg(test)]
    super::steps::step("file");
}

fn lower(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// Neither Windows nor a Mac, as it is set up, cares about upper and lower case.
pub fn same(a: Option<&Path>, b: Option<&Path>) -> bool {
    a.map(lower) == b.map(lower)
}

/// Enough for our own files, whose names are unique: paths can be written in
/// many ways.
pub fn same_name(a: &Path, b: &Path) -> bool {
    same(a.file_name().map(Path::new), b.file_name().map(Path::new))
}

pub fn name_starts_with(path: &Path, start: &str) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().to_lowercase().starts_with(start))
}

pub fn is_in(path: &Path, (folder, start): (&str, &str)) -> bool {
    let parent = path.parent().and_then(Path::file_name);
    parent.is_some_and(|p| p.eq_ignore_ascii_case(folder)) && name_starts_with(path, start)
}

pub fn is_still(path: &Path) -> bool {
    is_in(path, STILLS)
}

/// False as well if one of them cannot be read.
pub fn same_content(a: &Path, b: &Path) -> bool {
    compare(a, b).unwrap_or(false)
}

fn compare(a: &Path, b: &Path) -> io::Result<bool> {
    const PART: usize = 64 * 1024;
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let mut left = a.metadata()?.len();
    if left != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut from_a, mut from_b) = (vec![0; PART], vec![0; PART]);
    while left > 0 {
        let part = left.min(PART as u64) as usize;
        a.read_exact(&mut from_a[..part])?;
        b.read_exact(&mut from_b[..part])?;
        if from_a[..part] != from_b[..part] {
            return Ok(false);
        }
        left -= part as u64;
    }
    Ok(true)
}

/// Copies a picture into one of our folders, under a new name. Without an
/// extension it gets the one that its content asks for, as Windows may need it.
pub fn copy(dir: &Path, picture: &Path, kind: (&str, &str)) -> io::Result<PathBuf> {
    let mut file = File::open(picture)?;
    let mut start = Vec::new();
    (&mut file).take(12).read_to_end(&mut start)?;
    let extension = picture.extension();
    let extension = extension.or_else(|| extension_for(&start).map(OsStr::new));
    write_new(dir, kind, extension, &mut start.as_slice().chain(file))
}

/// From the first bytes of a picture that Windows can show.
fn extension_for(start: &[u8]) -> Option<&'static str> {
    Some(match start {
        [0xFF, 0xD8, 0xFF, ..] => "jpg",
        [0x89, b'P', b'N', b'G', ..] => "png",
        [b'G', b'I', b'F', b'8', ..] => "gif",
        [b'B', b'M', ..] => "bmp",
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => "tif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P'] => "webp",
        [_, _, _, _, b'f', b't', b'y', b'p', b'a', b'v', b'i', _] => "avif",
        [_, _, _, _, b'f', b't', b'y', b'p', b'h' | b'm', ..] => "heic",
        _ => return None,
    })
}

/// The file is on the disk when this returns, or not there at all.
pub fn write_new(
    dir: &Path,
    (folder, start): (&str, &str),
    extension: Option<&OsStr>,
    content: &mut dyn Read,
) -> io::Result<PathBuf> {
    let folder = dir.join(folder);
    fs::create_dir_all(&folder)?;
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    let mut number = time.map_or(0, |t| t.as_nanos());
    let (mut file, path) = loop {
        let mut path = folder.join(format!("{start}{number}"));
        if let Some(extension) = extension {
            path.set_extension(extension);
        }
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => break (file, path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => number += 1,
            Err(e) => return Err(e),
        }
    };
    step();
    let written = io::copy(content, &mut file).and_then(|_| file.sync_all());
    drop(file);
    if let Err(e) = written {
        let _ = fs::remove_file(&path);
        return Err(e);
    }
    step();
    Ok(path)
}

/// Writes a temporary file and renames it, so there is never half a file. It
/// is on the disk when this returns, for the power may fail next.
pub fn replace(file: &Path, content: &[u8]) -> io::Result<()> {
    let temporary = file.with_extension("json.tmp");
    let result = (|| {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut f = File::create(&temporary)?;
        step();
        f.write_all(content)?;
        f.sync_all()?;
        drop(f);
        step();
        fs::rename(&temporary, file)?;
        step();
        // Once more under the new name, so that the new name is on the disk
        // as well.
        OpenOptions::new().write(true).open(file)?.sync_all()
    })();
    if result.is_err() && temporary.is_file() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Deletes a file that may be missing.
pub fn delete(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => {
            step();
            result
        }
    }
}

/// What is in a folder. Nothing if it cannot be read.
pub fn list(folder: &Path) -> Vec<PathBuf> {
    let list = fs::read_dir(folder).into_iter().flatten().flatten();
    list.map(|entry| entry.path()).collect()
}

/// A small BMP file in one colour, given as a `COLORREF`: 0x00BBGGRR.
pub fn bitmap(colour: u32) -> Vec<u8> {
    const SIDE: u32 = 8;
    const HEADERS: u32 = 54;
    let [red, green, blue, _] = colour.to_le_bytes();
    let pixels = [blue, green, red].repeat((SIDE * SIDE) as usize);
    let number = |n: u32| n.to_le_bytes();
    let mut file = b"BM".to_vec();
    // File header: size, reserved, where the pixels start.
    for n in [HEADERS + pixels.len() as u32, 0, HEADERS] {
        file.extend(number(n));
    }
    // Picture header: its size, width, height, one plane of 24 bits. The rest
    // may be zero. Rows of 8 pixels need no padding.
    for n in [40, SIDE, SIDE, 24 << 16 | 1, 0, 0, 0, 0, 0, 0] {
        file.extend(number(n));
    }
    file.extend(pixels);
    file
}
