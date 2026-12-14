//! Decode only completed command output lines, so chunk boundaries cannot
//! switch a valid UTF-8 line to the local OEM fallback.
#[derive(Default)]
pub struct Lines(Vec<u8>);
impl Lines {
    pub fn feed(&mut self, bytes: &[u8]) -> String {
        self.0.extend_from_slice(bytes);
        let mut emitted = String::new();
        let mut start = 0;
        for (end, &b) in self.0.iter().enumerate() {
            if b == b'\n' {
                emitted.push_str(&line(&self.0[start..=end]));
                start = end + 1;
            }
        }
        self.0.drain(..start);
        emitted
    }
    pub fn finish(self) -> String {
        line(&self.0)
    }
}
pub fn output(bytes: &[u8]) -> String {
    let mut lines = Lines::default();
    let mut text = lines.feed(bytes);
    text.push_str(&lines.finish());
    text
}
fn line(bytes: &[u8]) -> String {
    if let Ok(valid) = std::str::from_utf8(bytes) {
        return valid.to_owned();
    }
    #[cfg(windows)]
    if let Ok(len) = i32::try_from(bytes.len()) {
        use windows_sys::Win32::Globalization::{GetOEMCP, MultiByteToWideChar};
        let mut out = vec![0u16; bytes.len()];
        // SAFETY: input and output are non-overlapping slices of the indicated lengths.
        let count = unsafe {
            MultiByteToWideChar(GetOEMCP(), 0, bytes.as_ptr(), len, out.as_mut_ptr(), len)
        };
        if count > 0 {
            return String::from_utf16_lossy(&out[..count as usize]);
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf8_across_chunks() {
        let mut d = Lines::default();
        assert_eq!(d.feed(b"abc\ncaf\xc3"), "abc\n");
        assert_eq!(d.feed(b"\xa9\r\nlast"), "café\r\n");
        assert_eq!(d.finish(), "last");
    }
    #[test]
    fn oem_fallback_per_line() {
        let bytes = b"caf\x82\ncaf\xc3\xa9\n";
        let actual = output(bytes);
        assert!(actual.ends_with("\ncafé\n"));
        #[cfg(windows)]
        if matches!(
            // SAFETY: GetOEMCP only reads the system code page and accepts no pointers.
            unsafe { windows_sys::Win32::Globalization::GetOEMCP() },
            437 | 850 | 858
        ) {
            assert_eq!(actual, "café\ncafé\n");
        }
    }
}
