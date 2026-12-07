//! Closed, grant-aware input schemas shared by Sky tool transports (ST-R02, 4-Q68).

use serde_json::{Map, Value, json};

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
        SearchQueryType::Symbol => field("symbol", string(), json!("orders::total")),
        SearchQueryType::Path => field("path", string(), json!("src/orders.rs")),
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

fn coordinate() -> Value {
    json!({"oneOf": [
        object(&["kind"], json!({"kind": {"const": "pending"}})),
        object(&["kind", "path", "fp"], json!({
            "kind": {"const": "concrete"},
            "path": {
                "type": "string",
                "minLength": 1,
                "description": "Repository-relative POSIX path to the source file (e.g. \"src/billing/order.rs\").",
            },
            "symbol": {
                "type": ["string", "null"],
                "description": "Stage-1 symbol locator (e.g. \"ClassName.method\", or for C# \"Namespace.Class\" / \"Namespace.Class.Method(ParamType)\"), or null for top-level/file-scope matching by fp.",
            },
            "fp": {
                "type": "string",
                "minLength": 1,
                "description": "Verbatim 15-80 character single-line substring copied directly from the target source line (not a hash); must include an identifier >= 4 chars, be unique within the symbol (or file if symbol is null), and exclude comments, blanks, and secrets.",
            },
        })),
    ]})
}

fn star_branch(capability: &SkyCapability) -> Option<(Value, Value)> {
    match capability {
        SkyCapability::ProposeStarsUpsert(kind) => Some((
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
                    "coordinates": {"oneOf": [coordinate(), {"type": "null"}]},
                    "also": {"type": "array", "items": coordinate()},
                    "lines": {"type": "array", "items": object(&["type", "target"], json!({
                        "type": {"enum": ["contracts", "tested-by", "affects", "link"]},
                        "target": string(),
                    }))},
                    "id": {"type": ["string", "null"]}, "base": {"type": ["string", "null"]},
                }),
            ),
            json!({
                "op": "upsert", "key": "shipping-total", "constellation": "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A",
                "heading": "Stars", "kind": kind, "text": "Shipping is added to the order total.",
                "coordinates": {
                    "kind": "concrete",
                    "path": "src/billing/order.rs",
                    "symbol": "Order.total",
                    "fp": "subtotal + shipping_fee",
                },
                "also": [], "lines": [],
            }),
        )),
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
                "Search the project's Sky. Each query costs one unit of search budget. Results omit source code.",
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
            "Read one Star of this project by ID.",
            object(&["id"], json!({"id": string()})),
            vec![json!({"id": "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B"})],
        ),
        TOOL_PROPOSE_STARS => {
            let mut branches: Vec<_> = policy.capabilities.iter().filter_map(star_branch).collect();
            if policy
                .capabilities
                .iter()
                .any(|cap| matches!(cap, SkyCapability::ProposeStarsDelete(_)))
            {
                branches.push(star_delete_branch());
            }
            let (variants, examples): (Vec<_>, Vec<_>) = branches.into_iter().unzip();
            (
                "Propose Stars for host publication after step approval. For code-anchored Stars, pass concrete coordinates with a verbatim 15-80 character substring copied directly from the target source line in fp (not a hash), unique inside the symbol (or file when symbol is null). Use pending only when the code does not exist yet. Delete permission depends on the stored Star kind.",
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
                "Prepare or inspect a Constellation. For inspect and set_prose, permission depends on the stored Constellation type.",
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
