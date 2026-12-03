use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use toml_edit::ImDocument;

use super::LanguageProfile;

#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub(super) struct Version {
    pub detected: Option<String>,
    pub supported: bool,
}

pub(super) fn detect(root: &Path, path: &str, profile: LanguageProfile) -> Version {
    let relative = Path::new(path);
    let dirs: Vec<_> = relative
        .parent()
        .into_iter()
        .flat_map(Path::ancestors)
        .map(|dir| root.join(dir))
        .collect();
    match profile {
        LanguageProfile::Rust => {
            let edition = rust_edition(root, &dirs);
            let supported = matches!(edition.as_deref(), Some("2021" | "2024"));
            Version {
                detected: edition,
                supported,
            }
        }
        LanguageProfile::TypeScript => {
            let declared = node_version(root, &dirs, true);
            let major = declared.as_deref().and_then(unambiguous_major);
            let target = dirs.iter().find_map(|dir| {
                let json = json_manifest(root, &dir.join("tsconfig.json"))?;
                json.pointer("/compilerOptions/target")?
                    .as_str()
                    .map(str::to_owned)
            });
            let supported = major == Some(5);
            let detected = match (declared, target) {
                (Some(version), Some(target)) => Some(format!("{version} (target {target})")),
                (Some(version), None) => Some(version),
                (None, Some(target)) => Some(format!("target {target}")),
                (None, None) => None,
            };
            Version {
                detected,
                supported,
            }
        }
        LanguageProfile::JavaScript => Version {
            detected: node_version(root, &dirs, false),
            supported: false,
        },
        LanguageProfile::Python => {
            let detected = python_version(root, &dirs);
            let supported = detected.as_deref().is_some_and(supported_python);
            Version {
                detected,
                supported,
            }
        }
        LanguageProfile::C => {
            let detected = c_standard(root, relative, &dirs);
            let supported = matches!(
                detected.as_deref(),
                Some("c11" | "gnu11" | "c17" | "c18" | "gnu17" | "gnu18")
            );
            Version {
                detected,
                supported,
            }
        }
        LanguageProfile::CSharp => {
            let detected = csharp_version(root, &dirs);
            let supported = matches!(detected.as_deref(), Some("12" | "12.0"));
            Version {
                detected,
                supported,
            }
        }
    }
}

fn read_manifest(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let mut current = root.to_owned();
    for name in relative.components() {
        current.push(name);
        let metadata = fs::symlink_metadata(&current).ok()?;
        if super::is_link(&metadata) {
            return None;
        }
    }
    let file = fs::canonicalize(path).ok()?;
    if !file.starts_with(fs::canonicalize(root).ok()?) || !file.is_file() {
        return None;
    }
    fs::read_to_string(file).ok()
}

fn rust_edition(root: &Path, dirs: &[PathBuf]) -> Option<String> {
    for (index, dir) in dirs.iter().enumerate() {
        let Some(source) = read_manifest(root, &dir.join("Cargo.toml")) else {
            continue;
        };
        let document = ImDocument::parse(source).ok()?;
        let Some(package) = document.get("package") else {
            continue;
        };
        let edition = package.get("edition")?;
        if let Some(edition) = edition.as_str() {
            return Some(edition.to_owned());
        }
        if edition.get("workspace").and_then(toml_edit::Item::as_bool) != Some(true) {
            return None;
        }
        return dirs[index..].iter().find_map(|dir| {
            let source = read_manifest(root, &dir.join("Cargo.toml"))?;
            let document = ImDocument::parse(source).ok()?;
            document
                .get("workspace")?
                .get("package")?
                .get("edition")?
                .as_str()
                .map(str::to_owned)
        });
    }
    None
}

fn json_manifest(root: &Path, path: &Path) -> Option<Value> {
    serde_json::from_str(&read_manifest(root, path)?).ok()
}

fn node_version(root: &Path, dirs: &[PathBuf], typescript: bool) -> Option<String> {
    for dir in dirs {
        let Some(json) = json_manifest(root, &dir.join("package.json")) else {
            continue;
        };
        let version = if typescript {
            [
                "/devDependencies/typescript",
                "/dependencies/typescript",
                "/peerDependencies/typescript",
            ]
            .into_iter()
            .find_map(|key| json.pointer(key).and_then(Value::as_str))
        } else {
            json.pointer("/engines/node").and_then(Value::as_str)
        };
        if let Some(version) = version {
            return Some(version.to_owned());
        }
    }
    None
}

fn number_prefix(text: &str) -> Option<(u32, &str)> {
    let n = text.bytes().take_while(u8::is_ascii_digit).count();
    Some((text[..n].parse().ok()?, &text[n..]))
}

fn unambiguous_major(version: &str) -> Option<u32> {
    let version = version.trim();
    if let Some(range) = version.strip_prefix(">=") {
        let (lo, _) = number_prefix(range.trim_start())?;
        let high = range.split_once('<')?.1.trim_start();
        let (hi, rest) = number_prefix(high)?;
        return (hi.checked_sub(1) == Some(lo) && matches!(rest.trim(), "" | ".0" | ".0.0"))
            .then_some(lo);
    }
    let version = version.trim_start_matches(['=', '^', '~', 'v']);
    let (major, rest) = number_prefix(version)?;
    rest.bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b'*' | b'x' | b'X'))
        .then_some(major)
}

fn python_version(root: &Path, dirs: &[PathBuf]) -> Option<String> {
    for dir in dirs {
        if let Some(source) = read_manifest(root, &dir.join("pyproject.toml"))
            && let Ok(document) = ImDocument::parse(source)
            && let Some(version) = document
                .get("project")
                .and_then(|project| project.get("requires-python"))
                .and_then(toml_edit::Item::as_str)
        {
            return Some(version.to_owned());
        }
        if let Some(version) = read_manifest(root, &dir.join(".python-version")) {
            let version = version.trim();
            if !version.is_empty() {
                return Some(version.to_owned());
            }
        }
    }
    None
}

fn supported_python(declaration: &str) -> bool {
    declaration.split(',').map(str::trim).any(|part| {
        if part.starts_with(['<', '!']) {
            return false;
        }
        let part = part.trim_start_matches(['>', '=', '~', 'v']).trim_start();
        let Some((major, minor)) = number_prefix(part) else {
            return false;
        };
        let Some((minor, _)) = minor.strip_prefix('.').and_then(number_prefix) else {
            return false;
        };
        (major, minor) >= (3, 10)
    })
}

fn standard_flag(token: &str) -> Option<String> {
    let option = token
        .trim_matches(['"', '\'', ')', ';'])
        .strip_prefix("-std=")?;
    (!option.is_empty() && option.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .then(|| option.to_ascii_lowercase())
}

fn unique(mut values: impl Iterator<Item = String>) -> Option<String> {
    let first = values.next()?;
    values.all(|other| other == first).then_some(first)
}

fn c_standard(root: &Path, relative: &Path, dirs: &[PathBuf]) -> Option<String> {
    let target = fs::canonicalize(root.join(relative)).ok();
    for dir in dirs {
        if let Some(Value::Array(commands)) =
            json_manifest(root, &dir.join("compile_commands.json"))
        {
            let matches: Vec<_> = commands
                .iter()
                .filter(|entry| {
                    let Some(file) = entry.get("file").and_then(Value::as_str) else {
                        return false;
                    };
                    let base = entry
                        .get("directory")
                        .and_then(Value::as_str)
                        .map_or_else(|| dir.to_owned(), |value| dir.join(value));
                    let file = base.join(file);
                    target.as_ref().is_some_and(|target| {
                        fs::canonicalize(file).is_ok_and(|file| file == *target)
                    })
                })
                .collect();
            if !matches.is_empty() {
                let standards: Option<Vec<_>> = matches
                    .into_iter()
                    .map(|command| {
                        if let Some(arguments) = command.get("arguments").and_then(Value::as_array)
                        {
                            arguments
                                .iter()
                                .filter_map(Value::as_str)
                                .filter_map(standard_flag)
                                .next_back()
                        } else {
                            command
                                .get("command")
                                .and_then(Value::as_str)?
                                .split_ascii_whitespace()
                                .filter_map(standard_flag)
                                .next_back()
                        }
                    })
                    .collect();
                if let Some(standards) = standards {
                    return unique(standards.into_iter());
                }
            }
        }
        if let Some(cmake) = read_manifest(root, &dir.join("CMakeLists.txt")) {
            let file = relative.file_name()?.to_str()?;
            let targets: Vec<_> = cmake
                .split(')')
                .filter_map(|statement| {
                    let (command, args) = statement.split_once('(')?;
                    let mut args = args.split_ascii_whitespace();
                    let target = args.next()?;
                    (matches!(
                        command.trim(),
                        "add_library" | "add_executable" | "target_sources"
                    ) && args.any(|arg| {
                        Path::new(arg.trim_matches('"'))
                            .file_name()
                            .and_then(|name| name.to_str())
                            == Some(file)
                    }))
                    .then_some(target)
                })
                .collect();
            let flags = cmake
                .split(')')
                .filter_map(|statement| {
                    let (command, args) = statement.split_once('(')?;
                    let mut args = args.split_ascii_whitespace();
                    (command.trim() == "target_compile_options" && targets.contains(&args.next()?))
                        .then_some(args)
                })
                .flatten()
                .filter_map(standard_flag);
            if let Some(standard) = unique(flags) {
                return Some(standard);
            }
        }
        if let Some(makefile) = read_manifest(root, &dir.join("Makefile"))
            && let Some(standard) = unique(
                makefile
                    .lines()
                    .filter(|line| line.trim_start().starts_with("CFLAGS"))
                    .flat_map(str::split_ascii_whitespace)
                    .filter_map(standard_flag),
            )
        {
            return Some(standard);
        }
    }
    None
}

fn xml_element<'a>(source: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let value = source.split_once(&open)?.1.split_once(&close)?.0.trim();
    (!value.is_empty()
        && source.match_indices(&open).count() == 1
        && !value.contains(['$', '<', ';']))
    .then_some(value)
}

fn csharp_version(root: &Path, dirs: &[PathBuf]) -> Option<String> {
    for dir in dirs {
        let Ok(metadata) = fs::symlink_metadata(dir) else {
            continue;
        };
        if super::is_link(&metadata) {
            continue;
        }
        let projects: Vec<_> = fs::read_dir(dir)
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("csproj"))
            })
            .collect();
        if projects.is_empty() {
            continue;
        }
        let [project] = projects.as_slice() else {
            return None;
        };
        let mut xml = read_manifest(root, project)?;
        while let Some(start) = xml.find("<!--") {
            let end = xml[start..].find("-->")? + start + 3;
            xml.replace_range(start..end, "");
        }
        if xml.contains("<LangVersion") {
            return xml_element(&xml, "LangVersion").map(str::to_owned);
        }
        return match xml_element(&xml, "TargetFramework")? {
            "net8.0" => Some("12".to_owned()),
            "net7.0" => Some("11".to_owned()),
            "net6.0" => Some("10".to_owned()),
            _ => None,
        };
    }
    None
}
