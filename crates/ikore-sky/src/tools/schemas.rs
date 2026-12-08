//! Closed, grant-aware input schemas shared by Sky tool transports (ST-R02, 4-Q68).

use serde_json::{Map, Value, json};

use crate::coordinates::{CoordinatesConfig, default_coordinates_config};
use crate::observatory::StarKind;
use crate::search::SearchQueryType;

use super::{
    ExecutorSkyPolicy, SkyCapability, TOOL_PROPOSE_CONSTELLATION, TOOL_PROPOSE_STARS,
    TOOL_READ_STAR, TOOL_SEARCH,
};

fn string() -> Value {
    json!({"type": "string", "minLength": 1})
}

fn object(required: &[&str], properties: Value) -> Value {
    json!({
        "type": "object",
        "required": required,
        "properties": properties,
        "additionalProperties": false,
    })
}

fn search_branch(kind: SearchQueryType) -> (Value, Value) {
    let mut properties = Map::from_iter([("type".to_owned(), json!({"const": kind}))]);
    let mut example = Map::from_iter([("type".to_owned(), json!(kind))]);
    let mut required = vec!["type"];
    let mut field = |name: &'static str, schema, value| {
        required.push(name);
        properties.insert(name.to_owned(), schema);
        example.insert(name.to_owned(), value);
    };
    match kind {
        SearchQueryType::Symbol => field(
            "symbol",
            string(),
            json!("crate::billing::order::Order::total"),
        ),
        SearchQueryType::Path => field("path", string(), json!("src/billing/order.rs")),
        _ => {
            field("query", string(), json!("shipping in the order total"));
            match kind {
                SearchQueryType::Kind => field(
                    "kinds",
                    json!({
                        "type": "array", "minItems": 1, "items": {"enum": [
                            StarKind::Behavior, StarKind::Test, StarKind::Contract, StarKind::Invariant,
                            StarKind::Config, StarKind::DataModel, StarKind::Flow, StarKind::Decision,
                            StarKind::Glossary, StarKind::Gotcha
                        ]}
                    }),
                    json!(["behavior"]),
                ),
                SearchQueryType::Language => field(
                    "language",
                    json!({
                        "enum": ["rust", "typescript", "javascript", "python", "c", "csharp"]
                    }),
                    json!("rust"),
                ),
                SearchQueryType::Recent => field(
                    "pulsations",
                    json!({
                        "type": "integer", "minimum": 1, "maximum": u32::MAX
                    }),
                    json!(2),
                ),
                _ => {}
            }
        }
    }
    (
        object(&required, Value::Object(properties)),
        Value::Object(example),
    )
}

fn fp_description(cfg: &CoordinatesConfig) -> String {
    format!(
        "Verbatim single-line UTF-8 substring copied directly from the target source line before LF/CRLF (not a hash; case- and whitespace-sensitive, F1). Shape (F2): {}-{} scalar characters, with at least one identifier of {} or more chars (letter or '_' followed by letters, digits, or '_'), not punctuation-only or a trivial keyword terminator (end, return, pass, break, continue). Uniqueness (F3): must occur exactly once in the declared symbol scope (or in the file when symbol is null). Safety (F4, checked on both fp and the full physical source line): no secrets, no string literal longer than {} chars, no consecutive digit run longer than {} digits, and no credentialed URL. Forbidden files (F5): rejects .env*, *.pem, *.key, secrets.*, sensitive paths, symlinks, and observatory/.",
        cfg.fp_min_chars,
        cfg.fp_max_chars,
        cfg.fp_min_identifier_chars,
        cfg.fp_max_string_chars,
        cfg.fp_max_digit_run,
    )
}

fn symbol_description() -> &'static str {
    "Stage-1 symbol locator or null (when null, fp must be unique in the file). Formats (CO-R02/04/05): Rust crate::<mod>::<Type>::<member> (e.g. crate::billing::order::Order::total, <Order as Display>::fmt, crate::log_event!, #[test] fn via module path); TS/JS <path>#<Symbol> (e.g. src/order.ts#Order.add(number), src/order.js#total, src/order.ts#default, tests describe(\"Order\") > it(\"adds shipping\")); Python <pkg>.<mod>.<Class>.<method> without src/ (main <mod>:main, constant <mod>.MAX_TOTAL, def test_*); C <path>::<name> (e.g. src/order.c::total, include/order.h::MAX_RETRIES); C# <Namespace>.<Type>.<Member> with parameter types on methods (e.g. Billing.Order.Add(int, string), Billing.Order.Reset(), properties Billing.Order.Total, events Billing.Order.Changed, indexers Billing.Order.this[], [Fact]/[Test] via path); Config JSON/YAML/TOML <path>::<key.path> (e.g. appsettings.json::Logging.LogLevel, settings.toml::[\"a.b\"])."
}

fn coordinate(cfg: &CoordinatesConfig) -> Value {
    json!({"oneOf": [
        object(&["kind"], json!({"kind": {"const": "pending"}})),
        object(&["kind", "path", "fp"], json!({
            "kind": {"const": "concrete"},
            "path": {
                "type": "string",
                "minLength": 1,
                "description": "Repository-relative POSIX path to the source file (e.g. \"src/billing/order.rs\" or \"src/Billing/Order.cs\"). Rejects observatory/ and forbidden files (F5).",
            },
            "symbol": {
                "type": ["string", "null"],
                "description": symbol_description(),
            },
            "fp": {
                "type": "string",
                "minLength": 1,
                "description": fp_description(cfg),
            },
        })),
    ]})
}

fn rust_example_item(kind: &StarKind) -> Value {
    json!({
        "op": "upsert", "key": "shipping-total", "constellation": "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A",
        "heading": "Stars", "kind": kind, "text": "Shipping is added to the order total.",
        "coordinates": {
            "kind": "concrete",
            "path": "src/billing/order.rs",
            "symbol": "crate::billing::order::Order::total",
            "fp": "self.subtotal + self.shipping_fee",
        },
        "also": [], "lines": [],
    })
}

fn csharp_example_item(kind: &StarKind) -> Value {
    json!({
        "op": "upsert", "key": "order-add-csharp", "constellation": "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A",
        "heading": "Stars", "kind": kind, "text": "Adding an item increases the order subtotal.",
        "coordinates": {
            "kind": "concrete",
            "path": "src/Billing/Order.cs",
            "symbol": "Billing.Order.Add(int, string)",
            "fp": "return subtotal + amount;",
        },
        "also": [], "lines": [],
    })
}

fn config_example_item(kind: &StarKind) -> Value {
    json!({
        "op": "upsert", "key": "log-level-config", "constellation": "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A",
        "heading": "Stars", "kind": kind, "text": "Default application logging level is configured in appsettings.",
        "coordinates": {
            "kind": "concrete",
            "path": "appsettings.json",
            "symbol": "appsettings.json::Logging.LogLevel",
            "fp": "\"LogLevel\": {",
        },
        "also": [], "lines": [],
    })
}

fn star_branch(capability: &SkyCapability, cfg: &CoordinatesConfig) -> Option<(Value, Value)> {
    match capability {
        SkyCapability::ProposeStarsUpsert(kind) => {
            let example = match kind {
                StarKind::Decision | StarKind::Glossary => json!({
                    "op": "upsert", "key": "billing-currency", "constellation": "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A",
                    "heading": "Stars", "kind": kind, "text": "Billing amounts are stored in integer cents.",
                    "coordinates": null,
                    "also": [], "lines": [],
                }),
                StarKind::Config => config_example_item(kind),
                StarKind::Contract | StarKind::DataModel => csharp_example_item(kind),
                _ => rust_example_item(kind),
            };
            Some((
                object(
                    &[
                        "op",
                        "key",
                        "constellation",
                        "heading",
                        "kind",
                        "text",
                        "also",
                        "lines",
                    ],
                    json!({
                        "op": {"const": "upsert"}, "key": string(), "constellation": string(),
                        "heading": string(), "kind": {"const": kind}, "text": string(),
                        "coordinates": {"oneOf": [coordinate(cfg), {"type": "null"}]},
                        "also": {"type": "array", "items": coordinate(cfg)},
                        "lines": {"type": "array", "items": object(&["type", "target"], json!({
                            "type": {"enum": ["contracts", "tested-by", "affects", "link"]},
                            "target": string(),
                        }))},
                        "id": {"type": ["string", "null"]}, "base": {"type": ["string", "null"]},
                    }),
                ),
                example,
            ))
        }
        _ => None,
    }
}

fn star_delete_branch() -> (Value, Value) {
    (
        object(
            &["op", "key", "constellation", "id", "base"],
            json!({
                "op": {"const": "delete"}, "key": string(), "constellation": string(),
                "id": string(), "base": string(),
            }),
        ),
        json!({
            "op": "delete", "key": "retire-shipping",
            "constellation": "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A",
            "id": "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B", "base": "a".repeat(64),
        }),
    )
}

fn structure_branches(policy: &ExecutorSkyPolicy) -> Vec<(Value, Value)> {
    let mut variants: Vec<_> = policy.capabilities.iter().filter_map(|capability| {
        let SkyCapability::ProposeConstellationEnsure(kind) = capability else { return None };
        Some((object(&["op", "key", "path", "type", "title"], json!({
            "op": {"const": "ensure"}, "key": string(), "path": string(), "type": {"const": kind},
            "title": string(), "region": {"type": ["string", "null"]},
        })), json!({
            "op": "ensure", "key": "shipping", "path": "shipping.md", "type": kind, "title": "Shipping",
        })))
    }).collect();
    if policy
        .capabilities
        .iter()
        .any(|cap| matches!(cap, SkyCapability::ProposeConstellationInspect(_)))
    {
        variants.push((object(&["op", "path"], json!({
            "op": {"const": "inspect"}, "path": string(), "heading": {"type": ["string", "null"]},
        })), json!({"op": "inspect", "path": "shipping.md", "heading": "Purpose"})));
    }
    if policy
        .capabilities
        .iter()
        .any(|cap| matches!(cap, SkyCapability::ProposeConstellationSetProse(_)))
    {
        variants.push((
            object(
                &[
                    "op",
                    "key",
                    "constellation",
                    "heading",
                    "sectionBase",
                    "text",
                ],
                json!({
                    "op": {"const": "set_prose"}, "key": string(), "constellation": string(),
                    "heading": string(), "sectionBase": string(), "text": {"type": "string"},
                }),
            ),
            json!({
                "op": "set_prose", "key": "shipping-purpose",
                "constellation": "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A", "heading": "Purpose",
                "sectionBase": "a".repeat(64), "text": "This note documents shipping.",
            }),
        ));
    }
    variants
}

fn append_examples(description: &str, examples: &[Value]) -> String {
    let mut description = description.to_owned();
    for example in examples {
        description.push_str("\nExample: ");
        description.push_str(&example.to_string());
    }
    description
}

fn granted_targets(name: &str, policy: &ExecutorSkyPolicy) -> String {
    let mut deletes = Vec::new();
    let mut ensures = Vec::new();
    let mut reads = Vec::new();
    let mut prose = Vec::new();
    for capability in &policy.capabilities {
        match capability {
            SkyCapability::ProposeStarsDelete(kind) if name == TOOL_PROPOSE_STARS => {
                deletes.push(json!(kind));
            }
            SkyCapability::ProposeConstellationEnsure(kind)
                if name == TOOL_PROPOSE_CONSTELLATION =>
            {
                ensures.push(json!(kind));
            }
            SkyCapability::ProposeConstellationInspect(kind)
                if name == TOOL_PROPOSE_CONSTELLATION =>
            {
                reads.push(json!(kind));
            }
            SkyCapability::ProposeConstellationSetProse(kind)
                if name == TOOL_PROPOSE_CONSTELLATION =>
            {
                prose.push(json!(kind));
            }
            _ => {}
        }
    }
    let mut description = String::new();
    for (operation, targets) in [
        ("delete", deletes),
        ("ensure", ensures),
        ("inspect", reads),
        ("set_prose", prose),
    ] {
        if !targets.is_empty() {
            use std::fmt::Write;
            let _ = write!(
                description,
                "\nThe stored kinds or types allowed for {operation} are {}.",
                json!(targets)
            );
        }
    }
    description
}

pub(super) fn descriptor(name: &str, policy: &ExecutorSkyPolicy) -> Value {
    let (description, mut schema, examples) = match name {
        TOOL_SEARCH => {
            let (variants, examples): (Vec<_>, Vec<_>) = policy
                .capabilities
                .iter()
                .filter_map(|cap| match cap {
                    SkyCapability::Search(kind) => Some(search_branch(*kind)),
                    _ => None,
                })
                .unzip();
            (
                "Search the project's Sky. Each query costs one unit of search budget. Results omit source code.".to_owned(),
                object(
                    &["queries"],
                    json!({
                        "queries": {"type": "array", "minItems": 1, "items": {"oneOf": variants}},
                        "projects": {"type": "array", "minItems": 1, "uniqueItems": true, "items": string()},
                    }),
                ),
                examples
                    .into_iter()
                    .map(|example| json!({"queries": [example]}))
                    .collect(),
            )
        }
        TOOL_READ_STAR => (
            "Read one Star of this project by ID.".to_owned(),
            object(&["id"], json!({"id": string()})),
            vec![json!({"id": "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B"})],
        ),
        TOOL_PROPOSE_STARS => {
            let cfg = default_coordinates_config();
            let mut branches: Vec<_> = policy
                .capabilities
                .iter()
                .filter_map(|cap| star_branch(cap, &cfg))
                .collect();
            if policy
                .capabilities
                .iter()
                .any(|cap| matches!(cap, SkyCapability::ProposeStarsDelete(_)))
            {
                branches.push(star_delete_branch());
            }
            let (variants, mut examples): (Vec<_>, Vec<_>) = branches.into_iter().unzip();
            let has_rust = examples.iter().any(|ex| {
                ex.pointer("/coordinates/path")
                    .and_then(Value::as_str)
                    .is_some_and(|p| p.ends_with(".rs"))
            });
            let has_csharp = examples.iter().any(|ex| {
                ex.pointer("/coordinates/path")
                    .and_then(Value::as_str)
                    .is_some_and(|p| p.ends_with(".cs"))
            });
            if let Some(code_kind) = policy.capabilities.iter().find_map(|cap| match cap {
                SkyCapability::ProposeStarsUpsert(kind)
                    if !matches!(
                        kind,
                        StarKind::Decision | StarKind::Glossary | StarKind::Config
                    ) =>
                {
                    Some(kind)
                }
                _ => None,
            }) {
                if !has_rust {
                    examples.push(rust_example_item(code_kind));
                }
                if !has_csharp {
                    examples.push(csharp_example_item(code_kind));
                }
            }
            (
                format!(
                    "Propose Stars for host publication after step approval. For code-anchored Stars, pass concrete coordinates with a verbatim single-line {}-{} character substring copied directly from the target source line in fp (not a hash; identifier >= {} chars, F1-F5), unique within the symbol scope (or file when symbol is null). Use pending only when the code does not exist yet. Delete permission depends on the stored Star kind.",
                    cfg.fp_min_chars, cfg.fp_max_chars, cfg.fp_min_identifier_chars,
                ),
                object(
                    &["items"],
                    json!({"items": {"type": "array", "minItems": 1, "items": {"oneOf": variants}}}),
                ),
                examples
                    .into_iter()
                    .map(|example| json!({"items": [example]}))
                    .collect(),
            )
        }
        TOOL_PROPOSE_CONSTELLATION => {
            let (variants, examples): (Vec<_>, Vec<_>) =
                structure_branches(policy).into_iter().unzip();
            (
                "Prepare or inspect a Constellation. For inspect and set_prose, permission depends on the stored Constellation type.".to_owned(),
                json!({"type": "object", "oneOf": variants}),
                examples,
            )
        }
        _ => unreachable!("only announced Sky tools have schemas"),
    };
    schema["examples"] = json!(examples);
    let description = format!("{description}{}", granted_targets(name, policy));
    json!({"name": name, "description": append_examples(&description, &examples), "inputSchema": schema})
}
