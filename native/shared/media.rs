use std::io::{Cursor, Read};
use std::path::Path;
use zip::ZipArchive;

pub const MAX_MEDIA_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_FRAMES: usize = 120;

pub fn frame_bytes(data: &[u8], frame: usize) -> Option<Vec<u8>> {
    if data.len() > MAX_MEDIA_BYTES {
        return None;
    }
    let mut archive = ZipArchive::new(Cursor::new(data)).ok()?;
    if archive.is_empty() || archive.len() > MAX_FRAMES {
        return None;
    }
    let count = archive.len();
    let entry = archive.by_index(frame % count).ok()?;
    if entry.is_dir() || entry.size() > 4 * 1024 * 1024 {
        return None;
    }
    let name = entry.name();
    if !name.ends_with(".jpg") && !name.ends_with(".png") {
        return None;
    }
    let mut bytes = Vec::new();
    entry
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= 4 * 1024 * 1024).then_some(bytes)
}

pub fn frame_count(data: &[u8]) -> Option<usize> {
    if data.len() > MAX_MEDIA_BYTES {
        return None;
    }
    let mut archive = ZipArchive::new(Cursor::new(data)).ok()?;
    if archive.is_empty() || archive.len() > MAX_FRAMES {
        return None;
    }
    let mut total = 0u64;
    for index in 0..archive.len() {
        let entry = archive.by_index(index).ok()?;
        if entry.is_dir()
            || entry.size() > 4 * 1024 * 1024
            || !entry.name().starts_with("frame-")
            || !(entry.name().ends_with(".jpg") || entry.name().ends_with(".png"))
            || entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return None;
        }
        total += entry.size();
        if total > MAX_MEDIA_BYTES as u64 {
            return None;
        }
    }
    Some(archive.len())
}

pub fn frame_from_file(path: &Path, frame: usize) -> Option<Vec<u8>> {
    let mut archive = ZipArchive::new(std::fs::File::open(path).ok()?).ok()?;
    if archive.is_empty() || archive.len() > MAX_FRAMES {
        return None;
    }
    let count = archive.len();
    let entry = archive.by_index(frame % count).ok()?;
    if entry.is_dir() || entry.size() > 4 * 1024 * 1024 {
        return None;
    }
    let mut bytes = Vec::new();
    entry
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= 4 * 1024 * 1024).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn selects_frames_from_one_media_asset() {
        let cursor = Cursor::new(Vec::new());
        let mut writer = zip::ZipWriter::new(cursor);
        for (name, bytes) in [
            ("frame-0001.jpg", b"first".as_slice()),
            ("frame-0002.jpg", b"second".as_slice()),
        ] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        let data = writer.finish().unwrap().into_inner();
        assert_eq!(frame_count(&data), Some(2));
        assert_eq!(frame_bytes(&data, 0).as_deref(), Some(b"first".as_slice()));
        assert_eq!(frame_bytes(&data, 1).as_deref(), Some(b"second".as_slice()));
    }
}
