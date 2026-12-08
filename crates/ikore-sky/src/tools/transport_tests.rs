//! Normal regressions for the pure transport rules of the `4e` slice (`E4`, `E5`, `ST-R10`–`ST-R13`,
//! `C25`, `1b-Q2`, `1b-Q3`). Each case would fail against a constant answer.

use super::*;
use crate::observatory::{ConstellationType, StarKind, is_root_observatory_path};

fn limits(max_connections: usize, max_in_flight: usize, max_frame: usize) -> IpcListenerLimits {
    IpcListenerLimits {
        max_connections,
        max_in_flight_per_connection: max_in_flight,
        max_frame_bytes: max_frame,
        queue_timeout_ms: 2_000,
    }
}

fn policy(capabilities: Vec<SkyCapability>) -> ExecutorSkyPolicy {
    ExecutorSkyPolicy {
        executor_id: "executor".to_owned(),
        host_context_only: false,
        capabilities,
        query_limit: 3,
        proposal_limit: 12,
    }
}

fn caps(supports_mcp: bool, native_resume: bool) -> CliTransportCapabilities {
    CliTransportCapabilities {
        backend: "fake".to_owned(),
        adapter_version: "1.0.0".to_owned(),
        supports_mcp,
        native_resume,
    }
}

#[test]
fn a_batch_that_does_not_fit_is_refused_whole_and_a_refund_gives_back_the_queries() {
    let mut budget = QueryBudget::new(2);
    let refused = budget.try_debit(3).expect_err("3 queries do not fit in 2");
    assert_eq!(refused.error.code, ToolErrorCode::BudgetExhausted);
    assert_eq!(refused.error.message, "Search budget exhausted.");
    assert_eq!((budget.used(), budget.remaining()), (0, 2));
    budget.try_debit(2).expect("2 queries fit exactly");
    assert_eq!((budget.used(), budget.remaining()), (2, 0));
    budget.refund(1);
    assert_eq!((budget.used(), budget.remaining()), (1, 1));
    budget.set_limit(1);
    assert_eq!(
        budget.remaining(),
        0,
        "a smaller policy limit leaves nothing"
    );
    assert_eq!(QueryBudget::with_used(4, 5).remaining(), 1);
}

#[test]
fn call_admission_keeps_budget_and_slots_on_every_refusal_and_frees_a_finished_slot() {
    let limits = limits(32, 2, 16);
    let mut budget = QueryBudget::new(3);
    let mut conn = IpcConnectionState::open(7);
    assert_eq!(conn.connection_id(), 7);

    match admit_ipc_call(&mut conn, &mut budget, 4, false, &limits) {
        IpcCallAdmission::Busy(error) => {
            assert_eq!(error.error.code, ToolErrorCode::BudgetExhausted);
        }
        IpcCallAdmission::Admitted => panic!("a batch larger than the balance is refused"),
    }
    assert_eq!((budget.remaining(), conn.in_flight()), (3, 0));

    for _ in 0..2 {
        assert_eq!(
            admit_ipc_call(&mut conn, &mut budget, 1, false, &limits),
            IpcCallAdmission::Admitted
        );
    }
    assert_eq!((budget.remaining(), conn.in_flight()), (1, 2));
    assert!(matches!(
        admit_ipc_call(&mut conn, &mut budget, 1, false, &limits),
        IpcCallAdmission::Busy(ref error) if error.error.code == ToolErrorCode::SkyBusy
    ));
    conn.finish_call();
    assert_eq!(conn.in_flight(), 1);
    assert_eq!(
        admit_ipc_call(&mut conn, &mut budget, 1, false, &limits),
        IpcCallAdmission::Admitted,
        "the slot of a finished call is free again"
    );
    assert_eq!(budget.remaining(), 0);

    conn.close();
    assert!(matches!(
        admit_ipc_call(&mut conn, &mut budget, 0, false, &limits),
        IpcCallAdmission::Busy(ref error) if error.error.code == ToolErrorCode::TransportUnavailable
    ));
}

#[test]
fn connection_admission_closes_at_the_limit_and_numbers_the_slot() {
    let two = limits(2, 4, 16);
    match admit_ipc_connection(1, &two) {
        IpcConnectionAdmission::Accepted(conn) => {
            assert_eq!(conn.connection_id(), 1);
            assert!(conn.is_open());
            assert_eq!(conn.in_flight(), 0);
        }
        IpcConnectionAdmission::ClosedBeforeHandshake => panic!("second slot of two is free"),
    }
    assert_eq!(
        admit_ipc_connection(2, &two),
        IpcConnectionAdmission::ClosedBeforeHandshake
    );
    assert_eq!(
        admit_ipc_connection(0, &limits(0, 4, 16)),
        IpcConnectionAdmission::ClosedBeforeHandshake
    );
}

#[test]
fn an_oversized_frame_closes_the_connection_and_nothing_is_read_after() {
    let limits = limits(32, 4, 10);
    let mut conn = IpcConnectionState::open(0);
    validate_ipc_frame(&mut conn, 0, &limits).expect("an empty frame fits");
    validate_ipc_frame(&mut conn, 10, &limits).expect("a frame at the limit fits");
    let error = validate_ipc_frame(&mut conn, 11, &limits).expect_err("limit + 1 is refused");
    assert_eq!(error.error.code, ToolErrorCode::FrameTooLarge);
    assert_eq!(error.error.message, "Message frame is too large.");
    assert!(!conn.is_open());
    let after = validate_ipc_frame(&mut conn, 1, &limits).expect_err("closed connection");
    assert_eq!(after.error.code, ToolErrorCode::TransportUnavailable);
}

#[test]
fn negotiation_covers_every_transport_combination() {
    let search = policy(vec![SkyCapability::Search(SearchQueryType::Project)]);
    let bridge = PathBuf::from("C:/app/ikore-mcp.exe");
    match negotiate_cli_transport_with_bridge(&caps(true, false), &search, false, bridge.clone()) {
        CliTransportDecision::Mcp { bridge_binary, .. } => assert_eq!(bridge_binary, bridge),
        other => panic!("MCP without resume still uses MCP, got {other:?}"),
    }
    assert_eq!(
        negotiate_cli_transport_with_bridge(&caps(true, false), &search, true, bridge.clone()),
        CliTransportDecision::Disabled {
            red_alert: TRANSPORT_DISABLED_ALERT.to_owned(),
            capabilities_removed: true,
        },
        "a failed injection without resume cannot fall back to Path C"
    );
    assert_eq!(
        negotiate_cli_transport_with_bridge(&caps(false, true), &search, true, bridge.clone()),
        CliTransportDecision::PathC {
            editor_warning: PATH_C_WARNING.to_owned(),
            console_warning: PATH_C_WARNING.to_owned(),
            injection_failure_warning: None,
        },
        "an adapter without MCP never reports an injection failure"
    );
    assert_eq!(
        reject_disabled_transport_call("read_star").error.message,
        "Sky tool transport is unavailable."
    );
}

#[test]
fn only_granted_tool_families_are_announced_in_a_fixed_order() {
    assert!(announced_sky_tools(&policy(Vec::new())).is_empty());
    assert_eq!(
        announced_sky_tools(&policy(vec![
            SkyCapability::ProposeConstellationInspect(ConstellationType::Component),
            SkyCapability::ProposeStarsDelete(StarKind::Test),
            SkyCapability::ReadStar,
        ])),
        vec!["read_star", "propose_stars", "propose_constellation"]
    );
    assert_eq!(
        announced_sky_tools(&policy(vec![
            SkyCapability::Search(SearchQueryType::Path),
            SkyCapability::Search(SearchQueryType::Kind),
            SkyCapability::ProposeStarsUpsert(StarKind::Decision),
        ])),
        vec!["search", "propose_stars"]
    );
}

#[test]
fn the_companion_reads_seven_types_and_never_writes() {
    let policy = default_companion_sky_policy();
    assert_eq!(policy.allowed_search_types.len(), 7);
    assert!(
        !policy
            .allowed_search_types
            .contains(&SearchQueryType::Feature)
    );
    assert!(
        !policy
            .allowed_search_types
            .contains(&SearchQueryType::Stage)
    );
    assert_eq!(policy.query_limit_per_message, 5);
}

#[test]
fn the_root_observatory_is_matched_by_component_after_normalization() {
    for inside in [
        "observatory",
        "observatory/",
        "observatory/sky.toml",
        "./observatory/billing/order.md",
        "observatory\\.sky\\stars\\star.md",
        "Observatory/billing.md",
        "OBSERVATORY./billing.md",
        "observatory /billing.md",
        "src/../observatory/billing.md",
        "src//..//observatory//billing.md",
    ] {
        assert!(is_root_observatory_path(inside), "{inside} is inside");
        assert!(
            reject_edit_set_touching_observatory(inside).is_err(),
            "{inside}"
        );
        assert!(
            crate::observatory::is_excluded_from_cli_snapshot(inside),
            "{inside}"
        );
    }
    for outside in [
        "",
        "src/observatory/notes.md",
        "observatory-old/sky.toml",
        "observatoryx",
        "../observatory/sky.toml",
        "/observatory/sky.toml",
        "//observatory/sky.toml",
        "C:/repo/observatory/sky.toml",
        "src\\observatory\\x.md",
    ] {
        assert!(!is_root_observatory_path(outside), "{outside} is outside");
        assert!(
            reject_edit_set_touching_observatory(outside).is_ok(),
            "{outside}"
        );
    }
    let refused = reject_edit_set_touching_observatory("observatory/x.md").expect_err("refused");
    assert_eq!(refused.error.message, "Invalid star proposal.");
}

#[test]
fn tools_list_concrete_coordinate_examples_pass_real_f1_f5_and_resolution() {
    use crate::coordinates::{
        CoordinateSpec, CoordinateState, default_coordinates_config, resolve_coordinate,
        validate_coordinate_f1_f5,
    };
    use crate::observatory::ConstellationType;
    use crate::search::SearchQueryType;

    let all_caps = vec![
        SkyCapability::Search(SearchQueryType::Project),
        SkyCapability::Search(SearchQueryType::Symbol),
        SkyCapability::Search(SearchQueryType::Path),
        SkyCapability::Search(SearchQueryType::Kind),
        SkyCapability::Search(SearchQueryType::Language),
        SkyCapability::Search(SearchQueryType::Docs),
        SkyCapability::Search(SearchQueryType::Recent),
        SkyCapability::ReadStar,
        SkyCapability::ProposeStarsUpsert(StarKind::Behavior),
        SkyCapability::ProposeStarsUpsert(StarKind::Test),
        SkyCapability::ProposeStarsUpsert(StarKind::Contract),
        SkyCapability::ProposeStarsUpsert(StarKind::Invariant),
        SkyCapability::ProposeStarsUpsert(StarKind::Config),
        SkyCapability::ProposeStarsUpsert(StarKind::DataModel),
        SkyCapability::ProposeStarsUpsert(StarKind::Flow),
        SkyCapability::ProposeStarsUpsert(StarKind::Decision),
        SkyCapability::ProposeStarsUpsert(StarKind::Glossary),
        SkyCapability::ProposeStarsUpsert(StarKind::Gotcha),
        SkyCapability::ProposeStarsDelete(StarKind::Behavior),
        SkyCapability::ProposeConstellationEnsure(ConstellationType::Component),
        SkyCapability::ProposeConstellationInspect(ConstellationType::Component),
        SkyCapability::ProposeConstellationSetProse(ConstellationType::Component),
    ];

    let fixture = tempfile::tempdir().expect("temp fixture dir");
    std::fs::create_dir_all(fixture.path().join("src/billing")).expect("rust dir");
    std::fs::write(
        fixture.path().join("Cargo.toml"),
        "[package]\nname = \"billing\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .expect("Cargo.toml");
    std::fs::write(
        fixture.path().join("src/billing/order.rs"),
        "pub struct Order {\n    pub subtotal: i64,\n    pub shipping_fee: i64,\n}\n\nimpl Order {\n    pub fn total(&self) -> i64 {\n        self.subtotal + self.shipping_fee\n    }\n}\n",
    )
    .expect("order.rs");
    std::fs::create_dir_all(fixture.path().join("src/Billing")).expect("cs dir");
    std::fs::write(
        fixture.path().join("src/Billing/Billing.csproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    <TargetFramework>net8.0</TargetFramework>\n  </PropertyGroup>\n</Project>\n",
    )
    .expect("csproj");
    std::fs::write(
        fixture.path().join("src/Billing/Order.cs"),
        "namespace Billing;\n\npublic class Order\n{\n    private int subtotal;\n\n    public int Add(int amount, string sku)\n    {\n        return subtotal + amount;\n    }\n}\n",
    )
    .expect("Order.cs");
    std::fs::write(
        fixture.path().join("appsettings.json"),
        "{\n  \"Logging\": {\n    \"LogLevel\": {\n      \"Default\": \"Info\"\n    }\n  }\n}\n",
    )
    .expect("appsettings.json");

    let cfg = default_coordinates_config();
    let tools = super::mcp::tools_for_policy(&policy(all_caps));

    // Verify search symbol example matches an actual extracted Rust Stage-1 locator.
    let search = tools
        .iter()
        .find(|tool| tool["name"] == "search")
        .expect("search descriptor");
    let symbol_example = search["inputSchema"]["examples"]
        .as_array()
        .expect("search examples")
        .iter()
        .find_map(|ex| ex.pointer("/queries/0/symbol").and_then(|v| v.as_str()))
        .expect("symbol search example");
    struct NoopSink;
    impl crate::coordinates::CoordinatesEventSink for NoopSink {
        fn emit_user_alert(&mut self, _: &str) {}
        fn emit_star_quarantined(&mut self, _: &crate::observatory::StarId, _: &str) {}
    }
    let rust_src =
        std::fs::read_to_string(fixture.path().join("src/billing/order.rs")).expect("read rs");
    let (rust_symbols, _) = crate::coordinates::extract_symbols(
        fixture.path(),
        "src/billing/order.rs",
        &rust_src,
        &cfg,
        &mut NoopSink,
    )
    .expect("extract rust symbols");
    assert!(
        rust_symbols.iter().any(|s| s.locator == symbol_example),
        "search symbol example {symbol_example:?} must match extracted Stage-1 locator: {rust_symbols:?}"
    );

    // Verify EVERY concrete coordinate example across ALL tools/list schemas via F1-F5 + resolution.
    let mut saw_rust = false;
    let mut saw_csharp = false;
    let mut concrete_checked = 0usize;
    for tool in &tools {
        let Some(examples) = tool["inputSchema"]["examples"].as_array() else {
            continue;
        };
        for example in examples {
            let Some(items) = example.get("items").and_then(|v| v.as_array()) else {
                continue;
            };
            for item in items {
                let mut coords = Vec::new();
                if let Some(primary) = item.get("coordinates")
                    && !primary.is_null()
                {
                    coords.push(primary);
                }
                if let Some(also) = item.get("also").and_then(|v| v.as_array()) {
                    coords.extend(also);
                }
                for coord_val in coords {
                    let spec: CoordinateSpec =
                        serde_json::from_value(coord_val.clone()).expect("valid CoordinateSpec");
                    if let CoordinateSpec::Concrete {
                        ref path,
                        ref symbol,
                        ..
                    } = spec
                    {
                        concrete_checked += 1;
                        if path.ends_with(".rs") {
                            saw_rust = true;
                        }
                        if path.ends_with(".cs") {
                            saw_csharp = true;
                        }
                        let validated = validate_coordinate_f1_f5(fixture.path(), &spec, &cfg)
                            .unwrap_or_else(|err| {
                                panic!("example {spec:?} failed F1-F5 validation: {err:?}")
                            });
                        assert_eq!(
                            validated.state,
                            CoordinateState::Verified,
                            "example {spec:?} must validate as Verified"
                        );
                        assert_eq!(
                            validated.resolved_symbol.as_deref(),
                            symbol.as_deref(),
                            "example {spec:?} resolved_symbol must match declared symbol"
                        );
                        assert!(
                            validated.line.is_some(),
                            "example {spec:?} must have a line"
                        );

                        let resolved = resolve_coordinate(fixture.path(), &spec, &cfg)
                            .unwrap_or_else(|err| {
                                panic!("example {spec:?} failed resolution: {err:?}")
                            });
                        assert_eq!(
                            resolved.state,
                            CoordinateState::Verified,
                            "example {spec:?} must resolve as Verified"
                        );
                        assert_eq!(resolved.line, validated.line);
                    }
                }
            }
        }
    }
    assert!(concrete_checked >= 2, "must validate concrete examples");
    assert!(
        saw_rust,
        "propose_stars examples must include a Rust concrete example"
    );
    assert!(
        saw_csharp,
        "propose_stars examples must include a C# concrete example"
    );
}

#[test]
fn propose_stars_schema_numbers_match_default_coordinates_config() {
    use crate::coordinates::default_coordinates_config;

    let cfg = default_coordinates_config();
    let tools = super::mcp::tools_for_policy(&policy(vec![SkyCapability::ProposeStarsUpsert(
        StarKind::Behavior,
    )]));
    let propose = tools
        .iter()
        .find(|tool| tool["name"] == "propose_stars")
        .expect("propose_stars descriptor");
    let top_desc = propose["description"].as_str().expect("top description");
    let fp_desc = propose
        .pointer("/inputSchema/properties/items/items/oneOf/0/properties/coordinates/oneOf/0/oneOf/1/properties/fp/description")
        .and_then(|v| v.as_str())
        .expect("fp description");
    let symbol_desc = propose
        .pointer("/inputSchema/properties/items/items/oneOf/0/properties/coordinates/oneOf/0/oneOf/1/properties/symbol/description")
        .and_then(|v| v.as_str())
        .expect("symbol description");

    let range = format!("{}-{}", cfg.fp_min_chars, cfg.fp_max_chars);
    assert!(
        top_desc.contains(&range),
        "top description must cite {range}: {top_desc}"
    );
    assert!(
        top_desc.contains(&format!(">= {} chars", cfg.fp_min_identifier_chars)),
        "top description must cite min identifier length {}: {top_desc}",
        cfg.fp_min_identifier_chars
    );
    assert!(
        fp_desc.contains(&format!("{range} scalar characters")),
        "fp description must cite {range}: {fp_desc}"
    );
    assert!(
        fp_desc.contains(&format!("{} or more chars", cfg.fp_min_identifier_chars)),
        "fp description must cite min identifier {}: {fp_desc}",
        cfg.fp_min_identifier_chars
    );
    assert!(
        fp_desc.contains(&format!("longer than {} chars", cfg.fp_max_string_chars)),
        "fp description must cite fp_max_string_chars {}: {fp_desc}",
        cfg.fp_max_string_chars
    );
    assert!(
        fp_desc.contains(&format!("longer than {} digits", cfg.fp_max_digit_run)),
        "fp description must cite fp_max_digit_run {}: {fp_desc}",
        cfg.fp_max_digit_run
    );
    assert!(
        !fp_desc.to_ascii_lowercase().contains("exclude comments"),
        "fp description must not invent rules absent from the CO contract: {fp_desc}"
    );
    for stale in ["15-80", ">= 4"] {
        assert!(!top_desc.contains(stale), "stale value {stale} in top_desc");
        assert!(!fp_desc.contains(stale), "stale value {stale} in fp_desc");
    }
    for lang_hint in [
        "crate::billing::order::Order::total",
        "src/order.ts#Order.add(number)",
        "describe(\"Order\") > it(\"adds shipping\")",
        "src/order.c::total",
        "Billing.Order.Add(int, string)",
        "appsettings.json::Logging.LogLevel",
    ] {
        assert!(
            symbol_desc.contains(lang_hint),
            "symbol description must document Stage-1 format {lang_hint}: {symbol_desc}"
        );
    }
}
