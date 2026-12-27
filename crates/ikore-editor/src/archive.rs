//! What a ZIP holds, and one of its files in memory for its preview. Nothing is written to disk:
//! opening an item of an archive never extracts it (`N210`).

use std::io::Read as _;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub compressed: u64,
    method: u16,
    offset: u64,
}

impl Entry {
    pub fn is_folder(&self) -> bool {
        self.name.ends_with('/')
    }
}

/// How many of the entries are files.
pub fn file_count(entries: &[Entry]) -> usize {
    entries.iter().filter(|entry| !entry.is_folder()).count()
}

/// Entries listed at most.
pub const MOST_ENTRIES: usize = 2_000;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let end = at.checked_add(2)?;
    Some(u16::from_le_bytes(bytes.get(at..end)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    Some(u32::from_le_bytes(bytes.get(at..end)?.try_into().ok()?))
}

/// The central directory, or `None` when the bytes are not a ZIP this reads (no ZIP64).
pub fn entries(bytes: &[u8]) -> Option<Vec<Entry>> {
    let lowest = bytes.len().saturating_sub(22 + u16::MAX as usize);
    let end = (lowest..=bytes.len().checked_sub(22)?).rev().find(|&at| {
        bytes
            .get(at..)
            .is_some_and(|rest| rest.starts_with(b"PK\x05\x06"))
    })?;
    let raw_count = u16_at(bytes, end.checked_add(10)?)?;
    let raw_offset = u32_at(bytes, end.checked_add(16)?)?;
    // ZIP64 archives use all-ones sentinels in the 32-bit EOCD header.
    if raw_count == u16::MAX || raw_offset == u32::MAX {
        return None;
    }
    let count = usize::from(raw_count);
    let mut at = usize::try_from(raw_offset).ok()?;
    let mut out = Vec::new();
    for _ in 0..count.min(MOST_ENTRIES) {
        if !bytes.get(at..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let name_len = usize::from(u16_at(bytes, at.checked_add(28)?)?);
        let extra = usize::from(u16_at(bytes, at.checked_add(30)?)?);
        let comment = usize::from(u16_at(bytes, at.checked_add(32)?)?);
        let name_start = at.checked_add(46)?;
        let name_end = name_start.checked_add(name_len)?;
        out.push(Entry {
            name: String::from_utf8_lossy(bytes.get(name_start..name_end)?).into_owned(),
            method: u16_at(bytes, at.checked_add(10)?)?,
            compressed: u64::from(u32_at(bytes, at.checked_add(20)?)?),
            size: u64::from(u32_at(bytes, at.checked_add(24)?)?),
            offset: u64::from(u32_at(bytes, at.checked_add(42)?)?),
        });
        at = name_end.checked_add(extra)?.checked_add(comment)?;
    }
    Some(out)
}

/// The content of one entry, at most `limit` bytes; a larger one is refused.
pub fn read(bytes: &[u8], entry: &Entry, limit: u64) -> Option<Vec<u8>> {
    if entry.size > limit {
        return None;
    }
    let at = usize::try_from(entry.offset).ok()?;
    if !bytes.get(at..)?.starts_with(b"PK\x03\x04") {
        return None;
    }
    let name = usize::from(u16_at(bytes, at.checked_add(26)?)?);
    let extra = usize::from(u16_at(bytes, at.checked_add(28)?)?);
    let start = at.checked_add(30)?.checked_add(name)?.checked_add(extra)?;
    let compressed = usize::try_from(entry.compressed).ok()?;
    let end = start.checked_add(compressed)?;
    let data = bytes.get(start..end)?;
    match entry.method {
        0 => (data.len() as u64 <= limit).then(|| data.to_vec()),
        8 => {
            let mut out = Vec::new();
            flate2::read::DeflateDecoder::new(data)
                .take(limit.saturating_add(1))
                .read_to_end(&mut out)
                .ok()?;
            (out.len() as u64 <= limit).then_some(out)
        }
        _ => None,
    }
}

/// An archive of these files, not compressed: for tests and the demonstration.
pub fn pack(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut index = Vec::new();
    for (name, content) in files {
        let offset = out.len() as u32;
        let mut crc = flate2::Crc::new();
        crc.update(content);
        let size = content.len() as u32;
        let mut about = vec![20, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        about.extend(crc.sum().to_le_bytes());
        about.extend(size.to_le_bytes());
        about.extend(size.to_le_bytes());
        about.extend((name.len() as u16).to_le_bytes());
        about.extend([0, 0]);
        out.extend(b"PK\x03\x04");
        out.extend(&about);
        out.extend(name.as_bytes());
        out.extend(*content);
        index.extend(b"PK\x01\x02\x14\0");
        index.extend(&about);
        index.extend([0; 10]);
        index.extend(offset.to_le_bytes());
        index.extend(name.as_bytes());
    }
    let (at, size, count) = (
        out.len() as u32,
        index.len() as u32,
        (files.len() as u16).to_le_bytes(),
    );
    out.extend(index);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(count);
    out.extend(count);
    out.extend(size.to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0, 0]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    /// A ZIP of one deflated file, written by hand.
    fn archive(name: &str, content: &[u8]) -> Vec<u8> {
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(content).unwrap();
        let data = encoder.finish().unwrap();
        let mut zip = Vec::new();
        let put16 = |zip: &mut Vec<u8>, v: u16| zip.extend_from_slice(&v.to_le_bytes());
        let put32 = |zip: &mut Vec<u8>, v: u32| zip.extend_from_slice(&v.to_le_bytes());
        zip.extend_from_slice(b"PK\x03\x04");
        for v in [20, 0, 8, 0, 0] {
            put16(&mut zip, v);
        }
        put32(&mut zip, 0);
        put32(&mut zip, data.len() as u32);
        put32(&mut zip, content.len() as u32);
        put16(&mut zip, name.len() as u16);
        put16(&mut zip, 0);
        zip.extend_from_slice(name.as_bytes());
        zip.extend_from_slice(&data);
        let central = zip.len() as u32;
        zip.extend_from_slice(b"PK\x01\x02");
        for v in [20, 20, 0, 8, 0, 0] {
            put16(&mut zip, v);
        }
        put32(&mut zip, 0);
        put32(&mut zip, data.len() as u32);
        put32(&mut zip, content.len() as u32);
        put16(&mut zip, name.len() as u16);
        for _ in 0..4 {
            put16(&mut zip, 0);
        }
        put32(&mut zip, 0);
        put32(&mut zip, 0);
        zip.extend_from_slice(name.as_bytes());
        let size = zip.len() as u32 - central;
        zip.extend_from_slice(b"PK\x05\x06");
        for v in [0, 0, 1, 1] {
            put16(&mut zip, v);
        }
        put32(&mut zip, size);
        put32(&mut zip, central);
        put16(&mut zip, 0);
        zip
    }

    #[test]
    fn an_entry_is_listed_and_read_within_its_limit() {
        let zip = archive("docs/a.txt", b"hello hello hello");
        let found = entries(&zip).unwrap();
        assert_eq!(found[0].name, "docs/a.txt");
        assert_eq!(found[0].size, 17);
        assert_eq!(read(&zip, &found[0], 100).unwrap(), b"hello hello hello");
        assert!(read(&zip, &found[0], 4).is_none());
        assert!(entries(b"not a zip").is_none());
    }

    #[test]
    fn a_folder_of_an_archive_is_not_one_of_its_files() {
        let mut found = entries(&archive("docs/", b"")).unwrap();
        assert_eq!(file_count(&found), 0);
        found.extend(entries(&archive("docs/a.txt", b"hello")).unwrap());
        assert_eq!((found.len(), file_count(&found)), (2, 1));
    }

    #[test]
    fn malformed_truncated_zip64_and_bomb_archives_fail_safely() {
        // Empty and truncated buffers never panic.
        assert!(entries(&[]).is_none());
        let valid = archive("docs/a.txt", b"hello hello hello");
        for cut in 0..valid.len() {
            let _ = entries(&valid[..cut]);
        }

        // ZIP64 EOCD sentinels are rejected cleanly.
        let mut zip64 = vec![0_u8; 22];
        zip64[..4].copy_from_slice(b"PK\x05\x06");
        zip64[10..12].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(entries(&zip64).is_none());

        // Forged stored entry whose declared uncompressed size is tiny but payload exceeds limit.
        let stored = pack(&[("big.bin", &vec![b'x'; 256])]);
        let mut forged = entries(&stored).expect("valid stored archive");
        forged[0].size = 4;
        assert!(read(&stored, &forged[0], 32).is_none());
        assert_eq!(
            read(&stored, &forged[0], 256).expect("within limit").len(),
            256
        );

        // Deflate bomb with forged header size is stopped at limit + 1 without exhausting memory.
        let bomb = archive("bomb.txt", &vec![0_u8; 256 * 1024]);
        let mut bomb_entries = entries(&bomb).expect("valid bomb header");
        bomb_entries[0].size = 8;
        assert!(read(&bomb, &bomb_entries[0], 1_024).is_none());

        // u64::MAX limit never overflows `take(limit + 1)`.
        let small = archive("ok.txt", b"safe");
        let small_entries = entries(&small).expect("valid archive");
        assert_eq!(
            read(&small, &small_entries[0], u64::MAX).as_deref(),
            Some(b"safe".as_slice())
        );

        // Extreme offset or length arithmetic returns None instead of panicking.
        let mut bad_offset = small_entries[0].clone();
        bad_offset.offset = u64::MAX;
        assert!(read(&small, &bad_offset, 1024).is_none());
    }
}
