//! Read the format field before SQLite is allowed to open the WAL or
//! reconstruct its shared-memory index. Follow SQLite's walDecodeFrame
//! rules, including checksum byte order, salt and commit boundaries.
use super::Error;
use std::{
    fs::File,
    io::{self, BufReader, Read},
    path::Path,
};

fn be(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().expect("fixed-width WAL word"))
}

fn checksum(bytes: &[u8], big: bool, sums: &mut [u32; 2]) {
    let word = |s: &[u8]| if big { be(s) } else { be(s).swap_bytes() };
    for pair in bytes.as_chunks::<8>().0 {
        sums[0] = sums[0].wrapping_add(word(pair)).wrapping_add(sums[1]);
        sums[1] = sums[1].wrapping_add(word(&pair[4..])).wrapping_add(sums[0]);
    }
}

fn complete(input: &mut impl Read, bytes: &mut [u8]) -> io::Result<bool> {
    match input.read_exact(bytes) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

/// Only committed page one can supersede the main file's `user_version`.
/// A partial frame or an old tail after a WAL restart ends the valid prefix.
pub(super) fn committed_version(path: &Path) -> Result<Option<i64>, Error> {
    let mut input = BufReader::new(File::open(path)?);
    let mut header = [0; 32];
    if !complete(&mut input, &mut header)? {
        return Ok(None);
    }
    let big = match be(&header) {
        0x377f_0682 => false,
        0x377f_0683 => true,
        _ => return Ok(None),
    };
    let size = be(&header[8..]);
    let mut sums = [0, 0];
    checksum(&header[..24], big, &mut sums);
    if sums != [be(&header[24..]), be(&header[28..])]
        || !(512..=65536).contains(&size)
        || !size.is_power_of_two()
    {
        return Ok(None);
    }
    if be(&header[4..]) != 3_007_000 {
        return Err(Error::Validation("Unsupported history WAL format.".into()));
    }
    let mut page = vec![0; size as usize];
    let mut frame = [0; 24];
    let mut pending = None;
    let mut committed = None;
    while complete(&mut input, &mut frame)? {
        let number = be(&frame);
        if number == 0 || frame[8..16] != header[16..24] || !complete(&mut input, &mut page)? {
            break;
        }
        checksum(&frame[..8], big, &mut sums);
        checksum(&page, big, &mut sums);
        if sums != [be(&frame[16..]), be(&frame[20..])] {
            break;
        }
        if number == 1 {
            pending = Some(i64::from(be(&page[60..]) as i32));
        }
        if be(&frame[4..]) != 0 {
            committed = pending;
        }
    }
    Ok(committed)
}
