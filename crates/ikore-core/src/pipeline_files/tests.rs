#![allow(
    clippy::unwrap_used,
    reason = "Strict reader tests parse fixed files and assert exact problems."
)]

use super::*;
use ikore_contracts::validation::{MAX_LIST_ITEMS, MAX_PIPELINE_FILE_BYTES, MAX_TEXT_BYTES};

/// A valid two-agent pipeline; line numbers below refer to this layout.
const VALID: &str = "\
schemaVersion: 1
name: Review docs
agents:
  - id: writer
    instructions: Update the docs.
    agent:
      transport: cli
      backend: codex
      model: gpt-5
    permissions:
      readFiles:
        folders: [docs]
      writeFiles:
        folders: [docs]
        extensions: [md]
  - id: reviewer
    instructions: Review the docs.
    agent:
      transport: cli
      backend: claude
      model: sonnet
links:
  - from: writer
    to: reviewer
    kind: forward
input:
  delivery: [writer]
  trigger:
    kind: manual
";

fn problems(input: &str) -> Vec<PipelineFileProblem> {
    parse_pipeline_file(input.as_bytes()).unwrap_err()
}

fn only(input: &str) -> PipelineFileProblem {
    let mut found = problems(input);
    assert_eq!(found.len(), 1, "{found:#?}");
    found.remove(0)
}

#[test]
fn a_valid_file_parses_and_pins_its_bytes() {
    let parsed = parse_pipeline_file(VALID.as_bytes()).unwrap();
    assert_eq!(parsed.file.agents.len(), 2);
    assert_eq!(
        parsed.file.agents[0].permissions.write_files.extensions,
        ["md"]
    );
    assert_eq!(
        parsed.content_sha256,
        ContentSha256::of(VALID.as_bytes()).as_str()
    );
}

#[test]
fn a_repeated_permissions_key_refuses_the_file_on_the_line_of_the_second() {
    // I20's own test: `permissions` twice in one agent.
    let input = VALID.replacen(
        "      model: gpt-5\n",
        "      model: gpt-5\n    permissions:\n      internet: true\n",
        1,
    );
    let found = only(&input);
    assert_eq!(found.code, "pipeline_file.duplicate_key");
    assert_eq!(found.path, "agents[0].permissions");
    assert_eq!(found.line, Some(12), "{}", found.display());
    assert!(
        found.message.contains("first on line 10"),
        "{}",
        found.message
    );
    assert_eq!(
        found.display(),
        "Line 12: `permissions` appears twice (first on line 10)."
    );

    // The same key repeated deep inside a JSON schema is still caught.
    let schema = VALID.replacen(
        "agents:\n",
        "artifactTypes:\n  - name: report\n    format: json\n    jsonSchema:\n      type: object\n      properties:\n        a: {type: string}\n        a: {type: number}\nagents:\n",
        1,
    );
    let found = only(&schema);
    assert_eq!(found.code, "pipeline_file.duplicate_key");
    assert_eq!(found.line, Some(10));
    assert_eq!(found.path, "artifactTypes[0].jsonSchema.properties.a");
}

#[test]
fn serde_problems_keep_the_line_of_their_node() {
    let unknown = VALID.replacen(
        "    instructions: Review",
        "    instructons: x\n    instructions: Review",
        1,
    );
    let found = only(&unknown);
    assert_eq!(found.code, "pipeline_file.unknown_field");
    assert_eq!(found.line, Some(17));
    assert_eq!(found.path, "agents[1].instructons");

    let wrong_type = VALID.replacen("schemaVersion: 1", "schemaVersion: one", 1);
    let found = only(&wrong_type);
    assert_eq!(found.code, "pipeline_file.invalid_type");
    assert_eq!(
        (found.line, found.path.as_str()),
        (Some(1), "schemaVersion")
    );

    // A number is not text: the strict reader never guesses.
    let numeric_name = VALID.replacen("name: Review docs", "name: 2024", 1);
    assert_eq!(only(&numeric_name).code, "pipeline_file.invalid_type");

    let missing = VALID.replacen("    instructions: Review the docs.\n", "", 1);
    let found = only(&missing);
    assert_eq!(found.code, "pipeline_file.missing_field");
    assert_eq!(found.line, Some(16), "{}", found.display());

    let variant = VALID.replacen("kind: forward", "kind: sideways", 1);
    let found = only(&variant);
    assert_eq!(found.code, "pipeline_file.unknown_variant");
    assert_eq!(found.line, Some(25));
}

#[test]
fn canvas_positions_never_enter_the_repository_file() {
    // N182: the layout is the developer's own and lives in the app.
    let positioned = VALID.replacen("  - id: reviewer\n", "  - id: reviewer\n    x: 120\n", 1);
    let found = only(&positioned);
    assert_eq!(found.code, "pipeline_file.unknown_field");
    assert_eq!(found.line, Some(17));
}

#[test]
fn semantic_violations_are_all_listed_on_their_lines() {
    let input = VALID
        .replacen("    to: reviewer\n", "    to: ghost\n", 1)
        .replacen("  delivery: [writer]", "  delivery: [nobody]", 1);
    let found = problems(&input);
    let placed: Vec<_> = found
        .iter()
        .map(|problem| (problem.code.as_str(), problem.line))
        .collect();
    assert!(
        placed.contains(&("pipeline_file.link_to_unknown", Some(24))),
        "{placed:?}"
    );
    assert!(
        placed.contains(&("pipeline_file.input_delivery_unknown", Some(27))),
        "{placed:?}"
    );
}

#[test]
fn each_ceiling_accepts_its_value_and_refuses_the_next() {
    // Lists: 256 folders pass, 257 are refused on the 257th item.
    let folders = |count: usize| {
        let list: Vec<String> = (0..count)
            .map(|index| format!("        - d{index}"))
            .collect();
        VALID.replacen(
            "        folders: [docs]\n      writeFiles:",
            &format!("        folders:\n{}\n      writeFiles:", list.join("\n")),
            1,
        )
    };
    assert!(parse_pipeline_file(folders(MAX_LIST_ITEMS).as_bytes()).is_ok());
    let found = only(&folders(MAX_LIST_ITEMS + 1));
    assert_eq!(found.code, "pipeline_file.list_too_large");
    assert_eq!(found.line, Some(12 + MAX_LIST_ITEMS as u32 + 1));

    // Texts: exactly 64 KiB passes, one more byte is refused.
    let text = |bytes: usize| {
        VALID.replacen(
            "instructions: Update the docs.",
            &format!("instructions: {}", "i".repeat(bytes)),
            1,
        )
    };
    assert!(parse_pipeline_file(text(MAX_TEXT_BYTES).as_bytes()).is_ok());
    let found = only(&text(MAX_TEXT_BYTES + 1));
    assert_eq!(
        (found.code.as_str(), found.line),
        ("pipeline_file.text_too_long", Some(5))
    );

    // Aliases: 100 expansions pass, the 101st is refused where it is written.
    let aliases = |count: usize| {
        let refs = vec!["*folder"; count].join(", ");
        VALID
            .replacen(
                "        folders: [docs]\n      writeFiles:",
                "        folders: [&folder docs]\n      writeFiles:",
                1,
            )
            .replacen(
                "input:\n",
                &format!("artifactTypes:\n  - name: r\n    format: json\n    jsonSchema:\n      enum: [{refs}]\ninput:\n"),
                1,
            )
    };
    assert!(parse_pipeline_file(aliases(MAX_ALIAS_EXPANSIONS).as_bytes()).is_ok());
    let found = only(&aliases(MAX_ALIAS_EXPANSIONS + 1));
    assert_eq!(found.code, "pipeline_file.yaml_alias_limit");

    // The raw file: exactly 256 KiB passes the size check, one byte more is refused unread.
    let padded = |total: usize| {
        let mut text = VALID.to_owned();
        while text.len() + 80 < total {
            text.push_str(&format!("# {}\n", "p".repeat(77)));
        }
        text.push('#');
        while text.len() < total - 1 {
            text.push('p');
        }
        text.push('\n');
        text
    };
    let exact = padded(MAX_PIPELINE_FILE_BYTES);
    assert_eq!(exact.len(), MAX_PIPELINE_FILE_BYTES);
    assert!(parse_pipeline_file(exact.as_bytes()).is_ok());
    let over = padded(MAX_PIPELINE_FILE_BYTES + 1);
    let found = only(&over);
    assert_eq!(found.code, "pipeline_file.raw_too_large");
    assert_eq!(found.line, None);
}

#[test]
fn malformed_yaml_and_a_non_mapping_root_are_refused_with_a_line() {
    let broken = VALID.replacen("  delivery: [writer]", "  delivery: [writer", 1);
    let found = only(&broken);
    assert_eq!(found.code, "pipeline_file.yaml_invalid");
    assert!(found.line.is_some());

    let found = only("- schemaVersion: 1\n");
    assert_eq!(
        (found.code.as_str(), found.line),
        ("pipeline_file.root_not_mapping", Some(1))
    );
}

#[test]
fn definition_folder_is_recognised_by_any_spelling() {
    let dir = tempfile::tempdir().unwrap();
    let pipelines = dir.path().join(".ikore").join("pipelines");
    std::fs::create_dir_all(&pipelines).unwrap();
    std::fs::write(pipelines.join("review.yaml"), "schemaVersion: 1\n").unwrap();
    let root = dir.path();
    assert!(resolves_to_definition(root, ".ikore/pipelines/review.yaml"));
    assert!(resolves_to_definition(root, ".IKORE\\Pipelines/new.yaml"));
    assert!(resolves_to_definition(root, "./.ikore/pipelines"));
    assert!(!resolves_to_definition(root, ".ikore/other.yaml"));
    assert!(!resolves_to_definition(root, "docs/pipelines/review.yaml"));
    #[cfg(windows)]
    {
        // The 8.3 short names of `.ikore` and `pipelines`, when the volume creates them.
        let segment = |path: &std::path::Path| {
            short_name(path).and_then(|short| {
                std::path::Path::new(&short)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
        };
        if let (Some(ikore), Some(folder)) =
            (segment(pipelines.parent().unwrap()), segment(&pipelines))
            && ikore != ".ikore"
        {
            let relative = format!("{ikore}\\{folder}");
            assert!(
                resolves_to_definition(root, &format!("{relative}\\review.yaml")),
                "{relative}"
            );
            assert!(resolves_to_definition(
                root,
                &format!("{relative}\\fresh.yaml")
            ));
        }
    }
}

#[cfg(windows)]
fn short_name(path: &std::path::Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    let long = path.canonicalize().ok()?;
    let text = long
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_owned();
    let wide: Vec<u16> = std::ffi::OsStr::new(&text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut buffer = vec![0u16; 1024];
    // SAFETY: `wide` is NUL-terminated and `buffer` holds the length passed.
    let length = unsafe { GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), 1024) };
    if length == 0 || length >= 1024 {
        return None;
    }
    Some(String::from_utf16_lossy(&buffer[..length as usize]))
}
