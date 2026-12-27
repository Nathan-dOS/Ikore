//! A font read for its specimen: its name, its weight, and the outlines of the letters, which
//! the app draws itself. The font is never given to the system, so one that calls itself by the
//! name of another cannot take its place in the app.

use ttf_parser::{Face, OutlineBuilder, name_id};

/// Largest font file inspected for a specimen preview.
const MOST_FONT_BYTES: usize = 32 * 1024 * 1024;
/// Characters drawn per specimen line at most.
const MOST_CHARS: usize = 256;
/// Outline steps emitted per specimen line at most.
const MOST_STEPS: usize = 64_000;

/// One step of an outline, in pixels, down the page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Move(f32, f32),
    Line(f32, f32),
    Quad((f32, f32), (f32, f32)),
    Cubic((f32, f32), (f32, f32), (f32, f32)),
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct About {
    pub family: String,
    pub style: String,
    pub weight: u16,
    pub glyphs: u16,
    pub fixed: bool,
}

/// What a font says of itself, or `None` when these bytes are not one this reads (WOFF is not).
pub fn about(bytes: &[u8]) -> Option<About> {
    if bytes.is_empty() || bytes.len() > MOST_FONT_BYTES {
        return None;
    }
    let face = Face::parse(bytes, 0).ok()?;
    let name = |ids: [u16; 2]| {
        ids.into_iter().find_map(|id| {
            face.names()
                .into_iter()
                .filter(|name| name.name_id == id)
                .find_map(|name| name.to_string())
        })
    };
    Some(About {
        family: name([name_id::TYPOGRAPHIC_FAMILY, name_id::FAMILY]).unwrap_or_default(),
        style: name([name_id::TYPOGRAPHIC_SUBFAMILY, name_id::SUBFAMILY]).unwrap_or_default(),
        weight: face.weight().to_number(),
        glyphs: face.number_of_glyphs(),
        fixed: face.is_monospaced(),
    })
}

struct Pen {
    steps: Vec<Step>,
    scale: f32,
    x: f32,
    base: f32,
}

impl Pen {
    fn at(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let px = self.x + x * self.scale;
        let py = self.base - y * self.scale;
        (px.is_finite() && py.is_finite()).then_some((px, py))
    }

    fn push(&mut self, step: Step) {
        if self.steps.len() < MOST_STEPS {
            self.steps.push(step);
        }
    }
}

impl OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        if let Some((x, y)) = self.at(x, y) {
            self.push(Step::Move(x, y));
        }
    }

    fn line_to(&mut self, x: f32, y: f32) {
        if let Some((x, y)) = self.at(x, y) {
            self.push(Step::Line(x, y));
        }
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        if let (Some(c), Some(to)) = (self.at(x1, y1), self.at(x, y)) {
            self.push(Step::Quad(c, to));
        }
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        if let (Some(c1), Some(c2), Some(to)) = (self.at(x1, y1), self.at(x2, y2), self.at(x, y)) {
            self.push(Step::Cubic(c1, c2, to));
        }
    }

    fn close(&mut self) {
        self.push(Step::Close);
    }
}

/// A line of words in the letters of the font, `size` pixels tall, from the left of a line
/// `size * 1.4` high; and how wide it came. Letters it does not have are left out.
pub fn line(bytes: &[u8], words: &str, size: f32) -> Option<(Vec<Step>, f32)> {
    if bytes.is_empty()
        || bytes.len() > MOST_FONT_BYTES
        || !size.is_finite()
        || size <= 0.0
        || size > 4096.0
    {
        return None;
    }
    let face = Face::parse(bytes, 0).ok()?;
    let scale = size / f32::from(face.units_per_em().max(1));
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let mut pen = Pen {
        steps: Vec::new(),
        scale,
        x: 0.0,
        base: size * 1.05,
    };
    for letter in words.chars().take(MOST_CHARS) {
        if pen.steps.len() >= MOST_STEPS {
            break;
        }
        let Some(glyph) = face.glyph_index(letter) else {
            continue;
        };
        face.outline_glyph(glyph, &mut pen);
        let next_x = pen.x + f32::from(face.glyph_hor_advance(glyph).unwrap_or(0)) * scale;
        if next_x.is_finite() {
            pen.x = next_x;
        }
    }
    Some((pen.steps, pen.x))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_a_font_is_not_read() {
        assert_eq!(about(&[]), None);
        assert_eq!(about(b"wOF2 and the rest"), None);
        assert!(line(&[0; 64], "a", 20.0).is_none());
        // Truncated sfnt header never panics.
        let truncated_sfnt = [0x00, 0x01, 0x00, 0x00, 0x00, 0x08, 0x00, 0x80];
        assert_eq!(about(&truncated_sfnt), None);
        assert!(line(&truncated_sfnt, "abc", 20.0).is_none());
    }

    #[test]
    fn invalid_sizes_are_rejected_without_panicking() {
        let Ok(bytes) = std::fs::read("C:/Windows/Fonts/consola.ttf") else {
            return;
        };
        for bad in [0.0, -12.0, f32::NAN, f32::INFINITY, 10_000.0] {
            assert!(line(&bytes, "abc", bad).is_none(), "size {bad}");
        }
        // Very long strings are bounded by MOST_CHARS and MOST_STEPS.
        let long = "W".repeat(1_000);
        let (steps, wide) = line(&bytes, &long, 20.0).expect("bounded line");
        assert!(steps.len() <= MOST_STEPS);
        assert!(wide.is_finite() && wide > 0.0);
    }

    /// Over a font every Windows has; elsewhere there is none to read.
    #[test]
    fn a_font_tells_its_name_and_draws_its_letters() {
        let Ok(bytes) = std::fs::read("C:/Windows/Fonts/consola.ttf") else {
            return;
        };
        let told = about(&bytes).expect("a font");
        assert_eq!((told.family.as_str(), told.weight), ("Consolas", 400));
        assert!(told.fixed && told.glyphs > 500);
        let (short, narrow) = line(&bytes, "i", 40.0).expect("a line");
        let (long, wide) = line(&bytes, "iiii", 40.0).expect("a line");
        assert!((wide - narrow * 4.0).abs() < 0.01 && long.len() == short.len() * 4);
        assert!(short.iter().any(|step| matches!(step, Step::Close)));
    }
}
