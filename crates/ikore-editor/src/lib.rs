pub mod archive;
mod buffer;
pub mod data;
pub mod decode;
mod diff;
pub mod font;
pub mod highlight;
mod markdown;
pub mod merge;
pub mod mermaid;
pub mod office;
pub mod outline;
pub mod rich;
mod syntax;
pub mod tables;

pub use buffer::{EditorBuffer, EditorError, EditorSelection, EditorSnapshot, TextPosition};
pub use diff::{
    ChatContentPart, DiffMark, DiffRow, DiffSide, DiffStats, MiniLine, build_diff_rows, diff_stats,
    mini_diff, parse_chat_content,
};
pub use markdown::{
    InlineKind, InlineMark, MarkdownBlock, parse_markdown, parse_markdown_marked,
    sanitize_link_destination,
};
pub use syntax::{MarkdownSyntax, MarkdownSyntaxSnapshot};
