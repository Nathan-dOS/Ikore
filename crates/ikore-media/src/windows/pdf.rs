//! PDF pages drawn by `Windows.Data.Pdf`, the renderer Windows itself uses.

use std::sync::atomic::{AtomicU32, Ordering};

use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
use windows::Win32::Foundation::{E_FAIL, ERROR_WRONG_PASSWORD};

use super::{storage, stream, told};
use crate::Source;

pub struct Document {
    document: PdfDocument,
    pages: Vec<(f32, f32)>,
    /// How many thousandths of the width asked for the system gives: it multiplies it by the
    /// scale of the screen, which only the first page tells.
    given: AtomicU32,
}

impl Document {
    /// Opens a document and reads the size of each page. One closed by a password is refused.
    pub fn open(source: &Source) -> Result<Self, String> {
        Self::read(&source.clone().settled()).map_err(|error| {
            // The renderer has no words of its own for either.
            if error.code() == ERROR_WRONG_PASSWORD.to_hresult() {
                "it is closed by a password".into()
            } else if error.code() == E_FAIL {
                "it is damaged, or not a PDF".into()
            } else {
                told(&error)
            }
        })
    }

    fn read(source: &Source) -> windows::core::Result<Self> {
        let document = match source {
            Source::File(path) => PdfDocument::LoadFromFileAsync(&storage(path)?)?.get()?,
            Source::Memory { bytes, .. } => {
                PdfDocument::LoadFromStreamAsync(&stream(bytes)?)?.get()?
            }
        };
        let count = document.PageCount()?;
        let mut pages = Vec::with_capacity(count as usize);
        for at in 0..count {
            let page = document.GetPage(at)?;
            let size = page.Size()?;
            pages.push((size.Width.max(1.0), size.Height.max(1.0)));
            page.Close()?;
        }
        Ok(Self {
            document,
            pages,
            given: AtomicU32::new(1000),
        })
    }

    /// The width and height of each page.
    pub fn pages(&self) -> &[(f32, f32)] {
        &self.pages
    }

    /// A page as a PNG about `width` pixels wide.
    pub fn page(&self, at: usize, width: u32) -> Result<Vec<u8>, String> {
        let shape = self.pages.get(at).copied().unwrap_or((1.0, 1.0));
        let width = width.clamp(64, 4_096).min(widest(shape));
        let given = self.given.load(Ordering::Relaxed);
        let asked = (width * 1000 / given.max(1)).max(1);
        let png = self.draw(at, asked).map_err(|error| told(&error))?;
        if given == 1000
            && let Some(real) = png_width(&png)
        {
            self.given.store(real * 1000 / asked, Ordering::Relaxed);
        }
        Ok(png)
    }

    fn draw(&self, at: usize, width: u32) -> windows::core::Result<Vec<u8>> {
        let page = self.document.GetPage(at as u32)?;
        let options = PdfPageRenderOptions::new()?;
        options.SetDestinationWidth(width)?;
        let out = InMemoryRandomAccessStream::new()?;
        page.RenderWithOptionsToStreamAsync(&out, &options)?.get()?;
        page.Close()?;
        let length = out.Size()? as u32;
        let reader = DataReader::CreateDataReader(&out.GetInputStreamAt(0)?)?;
        reader.LoadAsync(length)?.get()?;
        let mut png = vec![0; length as usize];
        reader.ReadBytes(&mut png)?;
        Ok(png)
    }
}

/// The widest a page of this shape is drawn: a long strip would take all of the memory, and
/// more than a graphics card takes in one picture, even drawn larger by the scale of the screen.
fn widest((width, height): (f32, f32)) -> u32 {
    const PIXELS: f32 = 12_000_000.0;
    const TALLEST: f32 = 6_000.0;
    let shape = width / height;
    ((PIXELS * shape).sqrt().min(TALLEST * shape) as u32).max(16)
}

/// The width a PNG says it has, in its header.
fn png_width(png: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(png.get(16..20)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_long_strip_is_drawn_narrow() {
        assert_eq!(super::widest((210.0, 297.0)), 2912);
        assert_eq!(super::widest((595.0, 5_950.0)), 600);
        assert_eq!(super::widest((1.0, 1_000_000.0)), 16);
    }
}
