//! Files of the demonstration that are not text, written here by hand so the repository keeps
//! no document it cannot read.

use ikore_core::workspace_reading::DatabaseTable;
use ikore_editor::archive::pack;

pub(crate) const EVENTS: &str = "\
{\"at\":\"09:12:03\",\"agent\":\"Ferro\",\"event\":\"run.started\",\"run\":43}\n\
{\"at\":\"09:12:41\",\"agent\":\"Ferro\",\"event\":\"file.written\",\"path\":\"crates/ikore-ui/src/pulsations/lanes.rs\",\"lines\":14}\n\
{\"at\":\"09:13:20\",\"agent\":\"Lince\",\"event\":\"check.passed\",\"checks\":{\"clippy\":true,\"tests\":1116}}\n";

pub(crate) fn tables() -> Vec<DatabaseTable> {
    let table = |name: &str, columns: &[&str], rows: &[&[&str]]| DatabaseTable {
        name: name.into(),
        columns: columns.iter().map(ToString::to_string).collect(),
        rows: rows
            .iter()
            .map(|row| row.iter().map(ToString::to_string).collect())
            .collect(),
        more: false,
    };
    vec![
        table(
            "agents",
            &["id", "name", "cli", "runs"],
            &[
                &["1", "Ferro", "Claude Code", "43"],
                &["2", "Lince", "Codex", "31"],
                &["3", "Quartzo", "Claude Code", "18"],
                &["4", "Vidro", "Antigravity", "9"],
            ],
        ),
        table(
            "runs",
            &["id", "agent_id", "pipeline", "state", "seconds"],
            &[
                &["41", "1", "Implementation", "passed", "812"],
                &["42", "2", "Security review", "failed", "268"],
                &["43", "1", "Implementation", "ok", "967"],
                &["44", "3", "star-repair", "passed", "74"],
            ],
        ),
    ]
}

fn words_xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

pub(crate) fn word() -> Vec<u8> {
    let say = |style: &str, text: &str| {
        format!(
            "<w:p>{}<w:r><w:t>{}</w:t></w:r></w:p>",
            if style.is_empty() {
                String::new()
            } else {
                format!("<w:pPr><w:pStyle w:val=\"{style}\"/></w:pPr>")
            },
            words_xml(text)
        )
    };
    let item = |deep: u8, text: &str| {
        format!(
            "<w:p><w:pPr><w:numPr><w:ilvl w:val=\"{deep}\"/><w:numId w:val=\"1\"/></w:numPr></w:pPr><w:r><w:t>{}</w:t></w:r></w:p>",
            words_xml(text)
        )
    };
    let row = |cells: [&str; 3]| {
        let cells: String = cells
            .iter()
            .map(|cell| format!("<w:tc><w:p><w:r><w:t>{cell}</w:t></w:r></w:p></w:tc>"))
            .collect();
        format!("<w:tr>{cells}</w:tr>")
    };
    let body = [
        say("Title", "Onboarding"),
        say(
            "",
            "What a new teammate reads in the first hour, before the first pull request.",
        ),
        say("Heading1", "Set up the machine"),
        item(0, "Install Rust; the version is in rust-toolchain.toml"),
        item(0, "Open the project folder"),
        item(1, "The Sky charts it a little at a time"),
        item(0, "Run the tests once"),
        say("Heading1", "Who to ask"),
        format!(
            "<w:tbl>{}{}{}</w:tbl>",
            row(["Subject", "Where", "Answer in"]),
            row(["Canvas", "docs/canvas-guide.md", "a day"]),
            row(["Pipelines", "Companion", "an hour"])
        ),
    ]
    .concat();
    let space = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"";
    pack(&[
        (
            "word/document.xml",
            format!("<w:document {space}><w:body>{body}</w:body></w:document>").as_bytes(),
        ),
        (
            "word/styles.xml",
            format!(
                "<w:styles {space}><w:style w:styleId=\"Title\"><w:name w:val=\"Title\"/></w:style>\
                 <w:style w:styleId=\"Heading1\"><w:name w:val=\"heading 2\"/></w:style></w:styles>"
            )
            .as_bytes(),
        ),
        (
            "word/numbering.xml",
            format!(
                "<w:numbering {space}><w:abstractNum w:abstractNumId=\"0\">\
                 <w:lvl w:ilvl=\"0\"><w:numFmt w:val=\"decimal\"/></w:lvl>\
                 <w:lvl w:ilvl=\"1\"><w:numFmt w:val=\"bullet\"/></w:lvl></w:abstractNum>\
                 <w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num></w:numbering>"
            )
            .as_bytes(),
        ),
    ])
}

pub(crate) fn presentation() -> Vec<u8> {
    let slide = |lines: &[(u8, &str)]| {
        let lines: String = lines
            .iter()
            .map(|(deep, text)| {
                format!(
                    "<a:p><a:pPr lvl=\"{deep}\"/><a:r><a:t>{}</a:t></a:r></a:p>",
                    words_xml(text)
                )
            })
            .collect();
        format!("<p:sld xmlns:p=\"p\" xmlns:a=\"a\">{lines}</p:sld>")
    };
    let first = slide(&[
        (0, "Ikore v4"),
        (0, "Agents of several CLIs, in pipelines you draw"),
        (0, "One app, one page"),
        (1, "Every screen is a floor of it"),
    ]);
    let notes = slide(&[(0, "Open with the canvas, then show a run live.")]);
    let second = slide(&[
        (0, "What changes for you"),
        (0, "Read any file without leaving"),
        (0, "Watch an agent write"),
        (0, "Tick the tasks where they are read"),
    ]);
    pack(&[
        ("ppt/slides/slide1.xml", first.as_bytes()),
        ("ppt/slides/slide2.xml", second.as_bytes()),
        ("ppt/notesSlides/notesSlide1.xml", notes.as_bytes()),
    ])
}

pub(crate) fn workbook() -> Vec<u8> {
    let sheet = |rows: &[&[&str]]| {
        let rows: String = rows
            .iter()
            .map(|row| {
                let cells: String = row
                    .iter()
                    .enumerate()
                    .map(|(at, value)| {
                        let place = (b'A' + at as u8) as char;
                        if value.parse::<f64>().is_ok() {
                            format!("<c r=\"{place}1\"><v>{value}</v></c>")
                        } else {
                            format!("<c r=\"{place}1\" t=\"inlineStr\"><is><t>{value}</t></is></c>")
                        }
                    })
                    .collect();
                format!("<row>{cells}</row>")
            })
            .collect();
        format!("<worksheet><sheetData>{rows}</sheetData></worksheet>")
    };
    let screens = sheet(&[
        &["Screen", "P95 ms", "P99 ms", "Result"],
        &["Pipelines", "8.99", "9.41", "ok"],
        &["Pulsations", "9.58", "10.85", "ok"],
        &["Workspace", "9.75", "10.83", "ok"],
        &["Logs", "10.13", "12.45", "ok"],
        &["Forge", "11.18", "13.43", "ok"],
        &["Review, large diff", "13.46", "14.91", "failed"],
    ]);
    let limits = sheet(&[&["Limit", "ms"], &["P99", "16.67"], &["P95 over idle", "4"]]);
    pack(&[
        (
            "xl/workbook.xml",
            b"<workbook xmlns:r=\"r\"><sheets><sheet name=\"Screens\" r:id=\"a\"/><sheet name=\"Limits\" r:id=\"b\"/></sheets></workbook>",
        ),
        (
            "xl/_rels/workbook.xml.rels",
            b"<Relationships><Relationship Id=\"a\" Target=\"worksheets/sheet1.xml\"/><Relationship Id=\"b\" Target=\"worksheets/sheet2.xml\"/></Relationships>",
        ),
        ("xl/worksheets/sheet1.xml", screens.as_bytes()),
        ("xl/worksheets/sheet2.xml", limits.as_bytes()),
    ])
}

/// A document of three pages: words, a chart and a table, with the fonts every reader has.
pub(crate) fn document() -> Vec<u8> {
    let words = |size: u32, x: f32, y: f32, font: u8, text: &str| {
        let text = text
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        format!("BT /F{font} {size} Tf {x} {y} Td ({text}) Tj ET\n")
    };
    let mut first = String::from("0.13 0.83 0.93 rg 56 742 40 5 re f 0.1 0.12 0.16 rg\n");
    first += &words(26, 56.0, 700.0, 2, "Frame budget");
    first += &words(
        12,
        56.0,
        676.0,
        1,
        "How the canvas of Ikore stays under 16.67 ms",
    );
    for (at, line) in [
        "Every frame has the same time to be drawn. What does not fit is seen as a jump,",
        "so each screen is measured before it lands, over the same machine and window.",
        "",
        "Three rules keep the budget:",
        "  1. Lists draw only the rows in sight.",
        "  2. What costs is made once and kept until its source changes.",
        "  3. Nothing reads the disk on the thread that draws.",
    ]
    .iter()
    .enumerate()
    {
        first += &words(11, 56.0, 636.0 - at as f32 * 18.0, 1, line);
    }
    let mut second = String::from("0.1 0.12 0.16 rg\n");
    second += &words(18, 56.0, 720.0, 2, "P99 by screen, in milliseconds");
    for (at, (name, value)) in [
        ("Pipelines", 9.4),
        ("Pulsations", 10.9),
        ("Workspace", 10.8),
        ("Logs", 12.5),
        ("Forge", 13.4),
    ]
    .iter()
    .enumerate()
    {
        let y = 660.0 - at as f32 * 44.0;
        second += &words(11, 56.0, y + 6.0, 1, name);
        second += &format!(
            "0.13 0.6 0.86 rg 140 {y} {} 20 re f 0.1 0.12 0.16 rg\n",
            value * 22.0
        );
        second += &words(10, 148.0 + value * 22.0, y + 6.0, 1, &format!("{value:.1}"));
    }
    second += "0.86 0.2 0.27 RG 1.2 w 506.7 470 m 506.7 690 l S\n";
    second += &words(9, 452.0, 696.0, 1, "limit 16.67");
    let mut third = String::from("0.1 0.12 0.16 rg\n");
    third += &words(18, 40.0, 520.0, 2, "A wide page, as a slide");
    for row in 0..7 {
        third += &format!(
            "0.8 0.83 0.87 RG 0.8 w 40 {0} m 752 {0} l S\n",
            480 - row * 52
        );
    }
    let pages = [(first, 595, 842), (second, 595, 842), (third, 792, 560)];

    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            (0..pages.len())
                .map(|at| format!("{} 0 R", 5 + at * 2))
                .collect::<Vec<_>>()
                .join(" "),
            pages.len()
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>".to_owned(),
    ];
    for (at, (content, width, height)) in pages.iter().enumerate() {
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Contents {} 0 R \
             /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> >>",
            6 + at * 2
        ));
        objects.push(format!(
            "<< /Length {} >>\nstream\n{content}endstream",
            content.len()
        ));
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut places = Vec::new();
    for (at, object) in objects.iter().enumerate() {
        places.push(out.len());
        out.extend(format!("{} 0 obj\n{object}\nendobj\n", at + 1).bytes());
    }
    let table = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", places.len() + 1).bytes());
    for place in &places {
        out.extend(format!("{place:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n",
            places.len() + 1
        )
        .bytes(),
    );
    out
}
