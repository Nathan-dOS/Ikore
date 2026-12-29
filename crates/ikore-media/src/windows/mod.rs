//! The Windows side: `Windows.Media.Playback`, `Windows.Data.Pdf` and the source reader of
//! Media Foundation, which is loaded only when it is asked for, so the app starts on a Windows
//! that does not have it.

pub(crate) mod pdf;
pub(crate) mod peaks;
pub(crate) mod player;

use std::path::Path;

use windows::Storage::StorageFile;
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
use windows::core::HSTRING;

/// The words of an error, without its code when it has words.
pub(crate) fn told(error: &windows::core::Error) -> String {
    let words = error.message();
    if words.trim().is_empty() {
        format!("Windows answered {}", error.code())
    } else {
        words.trim().to_owned()
    }
}

/// A file as the runtime opens it: a full path, without the `\\?\` a canonical path carries.
pub(crate) fn storage(path: &Path) -> windows::core::Result<StorageFile> {
    let words = path.to_string_lossy().replace('/', "\\");
    let plain = words
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .or_else(|| words.strip_prefix(r"\\?\").map(str::to_owned))
        .unwrap_or(words);
    StorageFile::GetFileFromPathAsync(&HSTRING::from(plain))?.get()
}

/// Bytes as a stream the runtime reads.
pub(crate) fn stream(bytes: &[u8]) -> windows::core::Result<InMemoryRandomAccessStream> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(bytes)?;
    writer.StoreAsync()?.get()?;
    writer.FlushAsync()?.get()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    Ok(stream)
}
