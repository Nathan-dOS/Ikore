//! A line of text whose `code` stands in the letters of a terminal. A highlight cannot change
//! the font, and only what is around a text knows its size, weight and colour, so its runs are
//! made as it is laid out.

use std::ops::Range;

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, HighlightStyle,
    InspectorElementId, IntoElement, LayoutId, Pixels, StyledText, TextRun, TextStyle, Window,
};

use crate::theme;

type Styles = Vec<(Range<usize>, HighlightStyle)>;
type Finish = Box<dyn FnOnce(StyledText) -> AnyElement>;

/// The ground of `code`, seen through so it reads on a screen and on a sheet alike.
pub(crate) fn code_ground() -> gpui::Hsla {
    gpui::Hsla::from(theme::text()).opacity(0.075)
}

pub(crate) struct CodedText {
    /// The text and what it becomes once dressed, until it is laid out.
    made_of: Option<(StyledText, Finish)>,
    length: usize,
    styles: Styles,
    code: Vec<Range<usize>>,
}

impl CodedText {
    /// `styles` are in order and do not overlap; `finish` turns the dressed text into what is
    /// drawn, such as a text whose links answer.
    pub(crate) fn new(
        text: StyledText,
        length: usize,
        styles: Styles,
        code: Vec<Range<usize>>,
        finish: impl FnOnce(StyledText) -> AnyElement + 'static,
    ) -> Self {
        Self {
            made_of: Some((text, Box::new(finish))),
            length,
            styles,
            code,
        }
    }

    /// Words with the parts between back quotes as code.
    pub(crate) fn quoted(line: &str) -> Self {
        let mut text = String::with_capacity(line.len());
        let mut code = Vec::new();
        let quotes = line.matches('`').count();
        for (at, part) in line.split('`').enumerate() {
            // The last quote of an odd number of them closes nothing: it is a letter.
            let alone = at == quotes && quotes % 2 == 1;
            if alone {
                text.push('`');
            }
            let start = text.len();
            text.push_str(part);
            if at % 2 == 1 && !alone && !part.is_empty() {
                code.push(start..text.len());
            }
        }
        let styles = code
            .iter()
            .map(|range| {
                let style = HighlightStyle {
                    background_color: Some(code_ground()),
                    ..Default::default()
                };
                (range.clone(), style)
            })
            .collect();
        let length = text.len();
        Self::new(StyledText::new(text), length, styles, code, |text| {
            text.into_any_element()
        })
    }
}

fn runs(style: &TextStyle, length: usize, styles: &Styles, code: &[Range<usize>]) -> Vec<TextRun> {
    let mut out = Vec::with_capacity(styles.len() * 2 + 1);
    let mut push = |range: Range<usize>, highlight: Option<HighlightStyle>| {
        if range.start >= range.end {
            return;
        }
        let style = match highlight {
            Some(highlight) => style.clone().highlight(highlight),
            None => style.clone(),
        };
        let mut run = style.to_run(range.len());
        if code
            .iter()
            .any(|code| code.start <= range.start && range.end <= code.end)
        {
            run.font.family = theme::code_font().into();
        }
        out.push(run);
    };
    let mut at = 0;
    for (range, highlight) in styles {
        push(at..range.start, None);
        push(range.clone(), Some(*highlight));
        at = range.end;
    }
    push(at..length, None);
    out
}

impl IntoElement for CodedText {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for CodedText {
    type RequestLayoutState = Option<AnyElement>;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Option<AnyElement>) {
        let Some((text, finish)) = self.made_of.take() else {
            return (window.request_layout(Default::default(), [], cx), None);
        };
        let runs = runs(&window.text_style(), self.length, &self.styles, &self.code);
        let mut drawn = finish(text.with_runs(runs));
        (drawn.request_layout(window, cx), Some(drawn))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        drawn: &mut Option<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(drawn) = drawn {
            drawn.prepaint(window, cx);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        drawn: &mut Option<AnyElement>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(drawn) = drawn {
            drawn.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_changes_its_letters_and_keeps_the_length() {
        let style = TextStyle::default();
        let bold = HighlightStyle {
            font_weight: Some(gpui::FontWeight::BOLD),
            ..Default::default()
        };
        let code = HighlightStyle::default();
        let quoted = [2..2, 5..9];
        let made = runs(&style, 20, &vec![(2..5, bold), (5..9, code)], &quoted);
        assert_eq!(
            made.iter().map(|run| run.len).collect::<Vec<_>>(),
            [2, 3, 4, 11]
        );
        assert_eq!(made[2].font.family, theme::code_font());
        assert_ne!(made[1].font.family, theme::code_font());
        assert_eq!(made[1].font.weight, gpui::FontWeight::BOLD);
        assert_eq!(runs(&style, 0, &Vec::new(), &[]).len(), 0);
    }

    #[test]
    fn back_quotes_become_code() {
        let text = CodedText::quoted("run `cargo test` twice");
        assert_eq!(text.length, "run cargo test twice".len());
        assert_eq!(text.code, vec![4..14]);
        let odd = CodedText::quoted("`a` and one ` alone");
        assert_eq!(odd.length, "a and one ` alone".len());
        assert_eq!(odd.code, vec![0..1]);
    }
}
