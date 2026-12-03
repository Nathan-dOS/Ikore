use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::OnceLock;

use tree_sitter::{Language, Node, Parser, Query, QueryCursor, StreamingIterator, Tree};

use super::{ExtractedSymbol, LanguageProfile};

const TYPESCRIPT_DEFINITIONS: &str = r"
  (function_declaration name: (identifier) @name) @definition.function
  (generator_function_declaration name: (identifier) @name) @definition.function
  (class_declaration name: (type_identifier) @name) @definition.class
  (method_definition name: [(property_identifier) (private_property_identifier) (string)] @name) @definition.method
  (variable_declarator name: (identifier) @name
    value: [(arrow_function) (function_expression) (generator_function)]) @definition.function
";

const C_SHARP_DEFINITIONS: &str = r#"
  (namespace_declaration name: (_) @name) @definition.module
  (file_scoped_namespace_declaration name: (_) @name) @definition.module
  [(class_declaration name: (_) @name)
   (struct_declaration name: (_) @name)
   (record_declaration name: (_) @name)
   (interface_declaration name: (_) @name)
   (enum_declaration name: (_) @name)] @definition.class
  [(method_declaration name: (_) @name)
   (constructor_declaration name: (_) @name)] @definition.method
  [(property_declaration name: (_) @name)
   (event_declaration name: (_) @name)
   (indexer_declaration "this" @name)] @definition.member
  (event_field_declaration
    (variable_declaration (variable_declarator name: (_) @name))) @definition.member
"#;

pub(super) struct Grammar {
    pub language: Language,
    tags: Query,
}

pub(super) fn grammar(path: &str, profile: LanguageProfile) -> &'static Grammar {
    static GRAMMARS: [OnceLock<Grammar>; 7] = [const { OnceLock::new() }; 7];
    let tsx = path
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("tsx"));
    let (slot, language, tags, supplement) = match profile {
        LanguageProfile::Rust => (
            0,
            tree_sitter_rust::LANGUAGE,
            tree_sitter_rust::TAGS_QUERY,
            "",
        ),
        LanguageProfile::TypeScript if tsx => (
            1,
            tree_sitter_typescript::LANGUAGE_TSX,
            tree_sitter_typescript::TAGS_QUERY,
            TYPESCRIPT_DEFINITIONS,
        ),
        LanguageProfile::TypeScript => (
            2,
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
            tree_sitter_typescript::TAGS_QUERY,
            TYPESCRIPT_DEFINITIONS,
        ),
        LanguageProfile::JavaScript => (
            3,
            tree_sitter_javascript::LANGUAGE,
            tree_sitter_javascript::TAGS_QUERY,
            "",
        ),
        LanguageProfile::Python => (
            4,
            tree_sitter_python::LANGUAGE,
            tree_sitter_python::TAGS_QUERY,
            "",
        ),
        LanguageProfile::C => (5, tree_sitter_c::LANGUAGE, tree_sitter_c::TAGS_QUERY, ""),
        LanguageProfile::CSharp => (6, tree_sitter_c_sharp::LANGUAGE, C_SHARP_DEFINITIONS, ""),
    };
    GRAMMARS[slot].get_or_init(|| {
        let language = language.into();
        let query = format!("{tags}\n{supplement}");
        let tags = Query::new(&language, &query).expect("statically pinned Coordinates query");
        Grammar { language, tags }
    })
}

pub(super) fn parse(grammar: &Grammar, source: &str) -> Tree {
    let mut parser = Parser::new();
    parser
        .set_language(&grammar.language)
        .expect("statically pinned Coordinates grammar");
    #[cfg(test)]
    super::cache::notify_parse_hook();
    parser
        .parse(source, None)
        .expect("uncancelled Coordinates parse")
}

pub(super) fn visit_nodes(root: Node<'_>, mut visit: impl FnMut(Node<'_>)) {
    let mut cursor = root.walk();
    loop {
        visit(cursor.node());
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

pub(super) fn error_line_count(root: Node<'_>, physical_lines: usize) -> usize {
    if !root.has_error() || physical_lines == 0 {
        return 0;
    }
    let mut rows = vec![false; physical_lines];
    visit_nodes(root, |node| {
        let start = node.start_position();
        if node.is_missing() {
            if let Some(row) = rows.get_mut(start.row) {
                *row = true;
            }
        } else if node.is_error() {
            let end = node.end_position();
            let end_exclusive =
                end.row + usize::from(end.column > 0 || node.start_byte() == node.end_byte());
            let start = start.row.min(physical_lines);
            let end = end_exclusive.clamp(start, physical_lines);
            rows[start..end].fill(true);
        }
    });
    rows.into_iter().filter(|row| *row).count()
}

#[derive(Debug, Clone)]
pub(super) struct Symbol {
    pub public: ExtractedSymbol,
    pub bytes: Range<usize>,
    pub candidate: Candidate,
}

#[derive(Debug, Clone)]
pub(super) enum Candidate {
    Body(Range<usize>),
    Declaration(Range<usize>),
    None,
}

impl Symbol {
    pub(super) fn has_valid_range(&self) -> bool {
        match &self.candidate {
            Candidate::Body(bytes) | Candidate::Declaration(bytes) => {
                self.bytes.start <= bytes.start
                    && bytes.start <= bytes.end
                    && bytes.end <= self.bytes.end
            }
            Candidate::None => true,
        }
    }

    fn new(locator: String, node: Node<'_>, is_public: bool, candidate: Candidate) -> Self {
        let start = node.start_position();
        let end = node.end_position();
        Self {
            public: ExtractedSymbol {
                locator,
                start_line: line_number(start.row),
                end_line: line_number(if end.row > start.row && end.column == 0 {
                    end.row - 1
                } else {
                    end.row
                }),
                is_public,
            },
            bytes: node.byte_range(),
            candidate,
        }
    }
}

pub(super) fn line_number(row: usize) -> u32 {
    u32::try_from(row.saturating_add(1)).unwrap_or(u32::MAX)
}

fn children(node: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    (0..node.named_child_count()).filter_map(move |index| node.named_child(index as u32))
}

fn ancestors(node: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    std::iter::successors(node.parent(), |parent| parent.parent())
}

pub(super) fn text<'source>(node: Node<'_>, source: &'source str) -> &'source str {
    &source[node.byte_range()]
}

fn field<'source>(node: Node<'_>, name: &str, source: &'source str) -> Option<&'source str> {
    node.child_by_field_name(name)
        .map(|child| text(child, source))
}

fn named<'source>(node: Node<'_>, source: &'source str) -> Option<&'source str> {
    field(node, "name", source)
}

fn body(node: Node<'_>) -> Candidate {
    node.child_by_field_name("body")
        .or_else(|| {
            node.child_by_field_name("value")
                .and_then(|value| value.child_by_field_name("body"))
        })
        .or_else(|| {
            node.child_by_field_name("right")
                .and_then(|value| value.child_by_field_name("body"))
        })
        .map_or(Candidate::None, |node| Candidate::Body(node.byte_range()))
}

pub(super) fn language_symbols(
    path: &str,
    profile: LanguageProfile,
    grammar: &Grammar,
    source: &str,
    root: Node<'_>,
) -> Vec<Symbol> {
    let mut symbols = Vec::new();
    let mut seen = BTreeSet::new();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&grammar.tags, root, source.as_bytes());
    let capture_names = grammar.tags.capture_names();
    while let Some(matched) = matches.next() {
        let Some(name) = matched
            .captures
            .iter()
            .find(|cap| capture_names[cap.index as usize] == "name")
        else {
            continue;
        };
        let Some(definition) = matched
            .captures
            .iter()
            .find(|cap| capture_names[cap.index as usize].starts_with("definition."))
        else {
            continue;
        };
        if definition.node.has_error() || name.node.has_error() {
            continue;
        }
        if let Some(symbol) = tagged_symbol(path, profile, source, root, definition.node, name.node)
        {
            insert_symbol(&mut symbols, &mut seen, symbol);
        }
    }

    visit_nodes(root, |node| {
        if !node.is_named() || node.has_error() {
            return;
        }
        let supplemental = match profile {
            LanguageProfile::Python => python_main(path, source, node),
            LanguageProfile::C => c_supplement(path, source, node),
            LanguageProfile::JavaScript | LanguageProfile::TypeScript => {
                js_supplement(path, profile, source, root, node)
            }
            LanguageProfile::Rust | LanguageProfile::CSharp => None,
        };
        if let Some(symbol) = supplemental {
            insert_symbol(&mut symbols, &mut seen, symbol);
        }
    });
    symbols.sort_by(|a, b| {
        (a.bytes.start, a.bytes.end, &a.public.locator).cmp(&(
            b.bytes.start,
            b.bytes.end,
            &b.public.locator,
        ))
    });
    symbols
}

fn insert_symbol(
    symbols: &mut Vec<Symbol>,
    seen: &mut BTreeSet<(usize, usize, String)>,
    symbol: Symbol,
) {
    if seen.insert((
        symbol.bytes.start,
        symbol.bytes.end,
        symbol.public.locator.clone(),
    )) {
        symbols.push(symbol);
    }
}

fn tagged_symbol(
    path: &str,
    profile: LanguageProfile,
    source: &str,
    root: Node<'_>,
    node: Node<'_>,
    name: Node<'_>,
) -> Option<Symbol> {
    let name = text(name, source);
    let symbol = match profile {
        LanguageProfile::Rust => rust_symbol(path, source, node, name),
        LanguageProfile::Python => python_symbol(path, source, node, name),
        LanguageProfile::TypeScript | LanguageProfile::JavaScript => {
            js_symbol(path, profile, source, root, node, name)
        }
        LanguageProfile::C if node.kind() == "function_declarator" => return None,
        LanguageProfile::C => Symbol::new(
            format!("{path}::{name}"),
            node,
            false,
            Candidate::Declaration(node.byte_range()),
        ),
        LanguageProfile::CSharp => csharp_symbol(source, root, node, name),
    };
    Some(symbol)
}

fn without_extension(path: &str) -> &str {
    path.rsplit_once('.').map_or(path, |(stem, _)| stem)
}

fn rust_module(path: &str) -> String {
    let stem = without_extension(path);
    if matches!(stem, "src/lib" | "src/main" | "lib" | "main" | "mod") {
        return "crate".to_owned();
    }
    let stem = stem.strip_prefix("src/").unwrap_or(stem);
    let stem = stem.strip_suffix("/mod").unwrap_or(stem);
    format!("crate::{}", stem.replace('/', "::"))
}

fn rust_symbol(path: &str, source: &str, node: Node<'_>, name: &str) -> Symbol {
    let mut parts: Vec<_> = ancestors(node)
        .filter_map(|parent| match parent.kind() {
            "mod_item" | "trait_item" | "function_item" => named(parent, source).map(str::to_owned),
            "impl_item" => {
                let owner = field(parent, "type", source)?;
                Some(field(parent, "trait", source).map_or_else(
                    || owner.to_owned(),
                    |implemented| format!("<{owner} as {implemented}>"),
                ))
            }
            _ => None,
        })
        .collect();
    parts.reverse();
    parts.insert(0, rust_module(path));
    let macro_definition = node.kind() == "macro_definition";
    parts.push(if macro_definition {
        format!("{name}!")
    } else {
        name.to_owned()
    });
    let public = children(node)
        .any(|child| child.kind() == "visibility_modifier" && text(child, source) == "pub");
    Symbol::new(parts.join("::"), node, public, body(node))
}

fn python_module(path: &str) -> String {
    let stem = without_extension(path);
    let stem = stem.strip_prefix("src/").unwrap_or(stem);
    stem.strip_suffix("/__init__")
        .unwrap_or(stem)
        .replace('/', ".")
}

fn python_symbol(path: &str, source: &str, node: Node<'_>, name: &str) -> Symbol {
    let mut parts: Vec<_> = ancestors(node)
        .filter(|parent| matches!(parent.kind(), "class_definition" | "function_definition"))
        .filter_map(|parent| named(parent, source))
        .collect();
    parts.reverse();
    parts.push(name);
    let is_public = parts.iter().all(|part| !part.starts_with('_'));
    let decorator = node
        .parent()
        .is_some_and(|parent| parent.kind() == "decorated_definition");
    let candidate = if decorator {
        let end = node
            .child_by_field_name("body")
            .map_or(node.end_byte(), |body| body.start_byte());
        Candidate::Declaration(node.start_byte()..end)
    } else if node.kind() == "assignment" {
        Candidate::Declaration(node.byte_range())
    } else {
        body(node)
    };
    let module = python_module(path);
    Symbol::new(
        format!("{module}.{}", parts.join(".")),
        node,
        is_public,
        candidate,
    )
}

fn python_main(path: &str, source: &str, node: Node<'_>) -> Option<Symbol> {
    if node.kind() != "if_statement" || node.parent()?.kind() != "module" {
        return None;
    }
    let condition = node.child_by_field_name("condition")?;
    if condition.kind() != "comparison_operator" {
        return None;
    }
    let mut operands = children(condition);
    let left = text(operands.next()?, source);
    let right = text(operands.next()?, source);
    let equality = condition.child(1).is_some_and(|node| node.kind() == "==");
    let is_main = |value| matches!(value, "\"__main__\"" | "'__main__'");
    if !equality
        || operands.next().is_some()
        || !(left == "__name__" && is_main(right) || right == "__name__" && is_main(left))
    {
        return None;
    }
    let body = node.child_by_field_name("consequence")?;
    Some(Symbol::new(
        format!("{}:main", python_module(path)),
        node,
        false,
        Candidate::Body(body.byte_range()),
    ))
}

fn parameter_types(node: Node<'_>, source: &str) -> Option<String> {
    let parameters = node.child_by_field_name("parameters")?;
    let types: Option<Vec<_>> = children(parameters)
        .filter(|parameter| parameter.kind() != "comment")
        .map(|parameter| {
            field(parameter, "type", source).map(|kind| kind.trim_start_matches(':').trim())
        })
        .collect();
    types.map(|types| types.join(", "))
}

fn js_symbol(
    path: &str,
    profile: LanguageProfile,
    source: &str,
    root: Node<'_>,
    node: Node<'_>,
    name: &str,
) -> Symbol {
    let owner = ancestors(node).find(|parent| {
        matches!(
            parent.kind(),
            "class" | "class_declaration" | "abstract_class_declaration" | "interface_declaration"
        )
    });
    let owner_name = owner.and_then(|owner| named(owner, source));
    let mut locator = format!("{path}#");
    if let Some(owner_name) = owner_name {
        locator.push_str(owner_name);
        locator.push('.');
    }
    locator.push_str(name);
    let signature = matches!(
        node.kind(),
        "function_signature" | "method_signature" | "abstract_method_signature"
    );
    if profile == LanguageProfile::TypeScript
        && matches!(
            node.kind(),
            "function_signature"
                | "method_signature"
                | "abstract_method_signature"
                | "method_definition"
                | "function_declaration"
        )
        && let Some(types) = parameter_types(node, source)
        && (signature || owner.is_some() || !types.is_empty())
    {
        locator.push_str(&format!("({types})"));
    }
    let export_node = owner.unwrap_or(node);
    let exported = ancestors(export_node)
        .take_while(|parent| {
            matches!(
                parent.kind(),
                "lexical_declaration" | "variable_declaration" | "export_statement"
            )
        })
        .any(|parent| parent.kind() == "export_statement");
    let local_name = owner_name.unwrap_or(name);
    let reexported = children(root)
        .filter(|root| {
            root.kind() == "export_statement" && root.child_by_field_name("source").is_none()
        })
        .any(|export| {
            children(export)
                .filter(|child| child.kind() == "export_clause")
                .any(|clause| children(clause).any(|spec| named(spec, source) == Some(local_name)))
        });
    let is_private = name.starts_with('#')
        || children(node).any(|child| {
            child.kind() == "accessibility_modifier" && text(child, source) == "private"
        });
    let candidate = if signature || node.kind() == "export_statement" || is_module_constant(node) {
        Candidate::Declaration(node.byte_range())
    } else {
        body(node)
    };
    Symbol::new(
        locator,
        node,
        (exported || reexported) && !is_private,
        candidate,
    )
}

fn is_module_constant(node: Node<'_>) -> bool {
    if node.kind() != "variable_declarator"
        || node.child_by_field_name("value").is_some_and(|value| {
            matches!(
                value.kind(),
                "arrow_function" | "function_expression" | "generator_function"
            )
        })
    {
        return false;
    }
    node.parent().is_some_and(|declaration| {
        declaration.kind() == "lexical_declaration"
            && declaration
                .child_by_field_name("kind")
                .is_some_and(|kind| kind.kind() == "const")
            && declaration.parent().is_some_and(|parent| {
                parent.kind() == "program"
                    || parent.kind() == "export_statement"
                        && parent.parent().is_some_and(|root| root.kind() == "program")
            })
    })
}

fn js_supplement(
    path: &str,
    profile: LanguageProfile,
    source: &str,
    root: Node<'_>,
    node: Node<'_>,
) -> Option<Symbol> {
    match node.kind() {
        "variable_declarator" if is_module_constant(node) => {
            let name = node
                .child_by_field_name("name")
                .filter(|name| name.kind() == "identifier")?;
            Some(js_symbol(
                path,
                profile,
                source,
                root,
                node,
                text(name, source),
            ))
        }
        "method_definition" if named(node, source) == Some("constructor") => {
            let owner = ancestors(node)
                .find(|parent| matches!(parent.kind(), "class" | "class_declaration"))?;
            let owner = named(owner, source)?;
            Some(Symbol::new(
                format!("{path}#{owner}.constructor"),
                node,
                ancestors(node).any(|node| node.kind() == "export_statement"),
                body(node),
            ))
        }
        "export_statement"
            if (0..node.child_count()).any(|index| {
                node.child(index as u32)
                    .is_some_and(|child| child.kind() == "default")
            }) =>
        {
            let candidate = node
                .child_by_field_name("declaration")
                .map_or_else(|| Candidate::Declaration(node.byte_range()), body);
            Some(Symbol::new(
                format!("{path}#default"),
                node,
                true,
                candidate,
            ))
        }
        "call_expression" => {
            let mut parts = vec![js_test_label(node, source)?];
            for ancestor in ancestors(node).filter(|parent| parent.kind() == "call_expression") {
                if js_test_function(ancestor, source).is_some() {
                    parts.push(js_test_label(ancestor, source)?);
                }
            }
            parts.reverse();
            let arguments = node.child_by_field_name("arguments")?;
            let candidate = children(arguments)
                .find(|argument| {
                    matches!(argument.kind(), "arrow_function" | "function_expression")
                })
                .map_or(Candidate::None, body);
            Some(Symbol::new(parts.join(" > "), node, false, candidate))
        }
        _ => None,
    }
}

fn js_test_function<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    let function = field(node, "function", source)?;
    matches!(function, "describe" | "it" | "test").then_some(function)
}

fn js_test_label(node: Node<'_>, source: &str) -> Option<String> {
    let function = js_test_function(node, source)?;
    let args = node.child_by_field_name("arguments")?;
    let literal = children(args).find(|arg| arg.kind() != "comment")?;
    if literal.kind() != "string" {
        return None;
    }
    let value = decode_js_string(text(literal, source))?;
    let quoted = serde_json::to_string(&value).ok()?;
    Some(format!("{function}({quoted})"))
}

fn decode_js_string(raw: &str) -> Option<String> {
    if raw.starts_with('"') {
        return serde_json::from_str(raw).ok();
    }
    let raw = raw.strip_prefix('\'')?.strip_suffix('\'')?;
    let mut json = String::from("\"");
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => json.push_str("\\\""),
            '\\' => match chars.next()? {
                '\'' => json.push('\''),
                next => {
                    json.push('\\');
                    json.push(next);
                }
            },
            _ => json.push(ch),
        }
    }
    json.push('"');
    serde_json::from_str(&json).ok()
}

fn c_supplement(path: &str, source: &str, node: Node<'_>) -> Option<Symbol> {
    if node.kind() == "function_declarator" {
        let declarator = node.child_by_field_name("declarator")?;
        // A parenthesized pointer in this position declares a variable,
        // while a pointer around the function declarator is its return type.
        if !matches!(declarator.kind(), "identifier" | "field_identifier") {
            return None;
        }
        let declaration = ancestors(node).find(|parent| {
            !matches!(
                parent.kind(),
                "pointer_declarator" | "attributed_declarator"
            )
        })?;
        if declaration.kind() != "declaration" {
            return None;
        }
        let name = text(declarator, source);
        let is_public = !children(declaration).any(|child| {
            child.kind() == "storage_class_specifier" && text(child, source) == "static"
        });
        return Some(Symbol::new(
            format!("{path}::{name}"),
            declaration,
            is_public,
            Candidate::Declaration(declaration.byte_range()),
        ));
    }
    let (name, is_public, candidate) = match node.kind() {
        "function_definition" => {
            let declarator = node.child_by_field_name("declarator")?;
            let name = c_function_name(declarator, source)?;
            let is_public = !children(node).any(|child| {
                child.kind() == "storage_class_specifier" && text(child, source) == "static"
            });
            (name, is_public, body(node))
        }
        "preproc_def" | "preproc_function_def" => (
            named(node, source)?,
            false,
            Candidate::Declaration(node.byte_range()),
        ),
        _ => return None,
    };
    Some(Symbol::new(
        format!("{path}::{name}"),
        node,
        is_public,
        candidate,
    ))
}

fn c_function_name<'source>(node: Node<'_>, source: &'source str) -> Option<&'source str> {
    if matches!(node.kind(), "identifier" | "field_identifier") {
        return Some(text(node, source));
    }
    let next = node
        .child_by_field_name("declarator")
        .or_else(|| children(node).next())?;
    c_function_name(next, source)
}

fn csharp_symbol(source: &str, root: Node<'_>, node: Node<'_>, name: &str) -> Symbol {
    let mut parts: Vec<_> = ancestors(node)
        .filter(|parent| {
            matches!(
                parent.kind(),
                "namespace_declaration"
                    | "class_declaration"
                    | "struct_declaration"
                    | "record_declaration"
                    | "interface_declaration"
            )
        })
        .filter_map(|parent| named(parent, source))
        .map(str::to_owned)
        .collect();
    if node.kind() != "file_scoped_namespace_declaration"
        && let Some(namespace) = children(root)
            .find(|child| child.kind() == "file_scoped_namespace_declaration")
            .and_then(|child| named(child, source))
    {
        parts.push(namespace.to_owned());
    }
    parts.reverse();
    let mut member = name.to_owned();
    if node.kind() == "indexer_declaration" {
        member.push_str("[]");
    } else if let Some(types) = parameter_types(node, source) {
        member.push_str(&format!("({types})"));
    }
    parts.push(member);
    let public = children(node).any(|child| {
        child.kind() == "modifier" && matches!(text(child, source), "public" | "protected")
    });
    let candidate = if matches!(
        node.kind(),
        "method_declaration" | "constructor_declaration"
    ) {
        let header_end = node
            .child_by_field_name("body")
            .map_or(node.end_byte(), |body| body.start_byte());
        Candidate::Declaration(node.start_byte()..header_end)
    } else if matches!(
        node.kind(),
        "property_declaration"
            | "event_declaration"
            | "event_field_declaration"
            | "indexer_declaration"
    ) {
        Candidate::Declaration(node.byte_range())
    } else {
        Candidate::None
    };
    Symbol::new(parts.join("."), node, public, candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_each_physical_error_row_once() {
        let source = "fn valid() {}\nfn bad( { @@@\nfn also_bad( { @@@\n";
        let tree = parse(grammar("lib.rs", LanguageProfile::Rust), source);
        assert_eq!(
            error_line_count(tree.root_node(), source.lines().count()),
            2
        );

        let source = "fn valid() {}\nfn missing() { let x = 1 }\n";
        let tree = parse(grammar("lib.rs", LanguageProfile::Rust), source);
        assert_eq!(
            error_line_count(tree.root_node(), source.lines().count()),
            1
        );
    }

    #[test]
    fn c_header_prototypes_and_js_module_constants_have_their_own_locators() {
        for (path, profile, source, locator) in [
            (
                "include/order.h",
                LanguageProfile::C,
                "int order_total(void);\n",
                "include/order.h::order_total",
            ),
            (
                "src/orders.ts",
                LanguageProfile::TypeScript,
                "export const MAX_TOTAL = 125;\n",
                "src/orders.ts#MAX_TOTAL",
            ),
        ] {
            let grammar = grammar(path, profile);
            let tree = parse(grammar, source);
            let symbols = language_symbols(path, profile, grammar, source, tree.root_node());
            assert!(
                symbols
                    .iter()
                    .any(|symbol| symbol.public.locator == locator && symbol.public.is_public),
                "{symbols:?}"
            );
        }
    }
}
