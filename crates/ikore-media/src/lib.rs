//! Audio, video and PDF for the reading room of Ikore, by what Windows already has: its media
//! player, its decoders and its PDF renderer. Nothing is shipped with the app, nothing is
//! fetched, and a system without them (another platform, a Windows without the media features)
//! answers with an error the reader shows as a card.
//!
//! Everything here may block, so it is called away from the thread that draws; [`Player`] is
//! the exception, whose controls return at once.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::{pdf::Document, peaks::peaks, player::Player};

#[cfg(not(windows))]
mod nowhere;
#[cfg(not(windows))]
pub use self::nowhere::{Document, Player, peaks};

/// What is played or read.
#[derive(Clone)]
pub enum Source {
    /// A file of this disk, read as it plays.
    File(PathBuf),
    /// The bytes of a file that is not on the disk, and its name, which says its type.
    Memory { bytes: Arc<Vec<u8>>, name: String },
}

/// Files up to this size are read whole, so what is open here can be written again meanwhile.
const HELD: u64 = 64 * 1024 * 1024;

impl Source {
    /// The bytes of a file that is not too large, in its place: a player that reads from the
    /// disk keeps others from writing the file for as long as it is open.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn settled(self) -> Self {
        let Self::File(path) = &self else {
            return self;
        };
        let small = std::fs::metadata(path).is_ok_and(|about| about.len() <= HELD);
        match small.then(|| std::fs::read(path)) {
            Some(Ok(bytes)) => Self::Memory {
                bytes: Arc::new(bytes),
                name: path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            },
            _ => self,
        }
    }
}

/// Where the playing is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// The file was understood, and what follows is known.
    pub opened: bool,
    pub playing: bool,
    pub ended: bool,
    pub position: Duration,
    pub length: Duration,
    /// The size of the picture, when there is one.
    pub picture: Option<(u32, u32)>,
    pub error: Option<String>,
}

/// One picture of a video: rows of BGRA, with no room between them.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// The largest picture taken from a video. Past it the eye gains nothing in a reading pane and
/// each frame costs more to bring.
pub const LARGEST_PICTURE: (u32, u32) = (1280, 720);

/// `(w, h)` as large as it fits in `room`, never larger than it is.
pub fn fit((w, h): (u32, u32), room: (u32, u32)) -> (u32, u32) {
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let scale = (room.0 as f32 / w).min(room.1 as f32 / h).min(1.0);
    // Even sides, which every decoder takes.
    let side = |side: f32| ((side * scale / 2.0).round() as u32 * 2).max(2);
    (side(w), side(h))
}

/// The type the system is told, by the end of the name.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn mime(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map_or_else(String::new, |(_, ext)| ext.to_ascii_lowercase());
    match ext.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/avi",
        "wmv" => "video/x-ms-wmv",
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wma" => "audio/x-ms-wma",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_keeps_its_shape_and_never_grows() {
        assert_eq!(fit((1920, 1080), (1280, 720)), (1280, 720));
        assert_eq!(fit((640, 360), (1280, 720)), (640, 360));
        assert_eq!(fit((1080, 1920), (1280, 720)), (406, 720));
        assert_eq!(fit((1, 1), (1280, 720)), (2, 2));
        assert_eq!(mime("a/B.MP3"), "audio/mpeg");
        assert_eq!(mime("noise"), "application/octet-stream");
    }
}
