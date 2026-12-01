//! Layer 3 red tests — Group 4: Language symbol profiles and Stage-1 locators (`CO-R02`–`CO-R05`).

use std::fs;
use std::path::{Path, PathBuf};

use ikore_sky::coordinates::{
    CoordinatesConfig, LanguageProfile, extract_symbols, profile_for_path,
};

fn code_fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/code")
}

fn default_cfg() -> CoordinatesConfig {
    CoordinatesConfig {
        fp_min_chars: 8,
        fp_max_chars: 120,
        fp_min_identifier_chars: 3,
        fp_max_string_chars: 16,
        fp_max_digit_run: 8,
        fp_attempts: 2,
        max_parse_error_fraction: 0.05,
        cache_mb: 64,
    }
}

#[test]
#[ignore = "sky-red:4b:CO-R02"]
fn sky_red_co_r02_maps_six_static_language_profiles_and_disambiguates_homonyms() {
    assert_eq!(
        profile_for_path("src/billing/order.rs"),
        Some(LanguageProfile::Rust)
    );
    assert_eq!(
        profile_for_path("src/billing/order.tsx"),
        Some(LanguageProfile::TypeScript)
    );
    assert_eq!(
        profile_for_path("src/billing/order.mjs"),
        Some(LanguageProfile::JavaScript)
    );
    assert_eq!(
        profile_for_path("src/billing/order.py"),
        Some(LanguageProfile::Python)
    );
    assert_eq!(
        profile_for_path("include/order.h"),
        Some(LanguageProfile::C)
    );
    assert_eq!(
        profile_for_path("src/billing/Order.cs"),
        Some(LanguageProfile::CSharp)
    );
    assert_eq!(profile_for_path("src/billing/order.lua"), None);

    let root = code_fixture_root();
    let cfg = default_cfg();

    let py_src = fs::read_to_string(root.join("src/billing/order.py")).expect("read order.py");
    let (py_syms, _) =
        extract_symbols(&root, "src/billing/order.py", &py_src, &cfg).expect("python symbols");
    assert!(
        py_syms
            .iter()
            .any(|s| s.locator == "billing.order.outer.inner")
    );

    let c_src = fs::read_to_string(root.join("src/billing/order.c")).expect("read order.c");
    let (c_syms, _) =
        extract_symbols(&root, "src/billing/order.c", &c_src, &cfg).expect("c symbols");
    assert!(
        c_syms
            .iter()
            .any(|s| s.locator == "src/billing/order.c::helper_count" && !s.is_public)
    );
    assert!(
        c_syms
            .iter()
            .any(|s| s.locator == "src/billing/order.c::order_total_cents" && s.is_public)
    );

    let js_src = fs::read_to_string(root.join("src/billing/order.js")).expect("read order.js");
    let (js_syms, _) =
        extract_symbols(&root, "src/billing/order.js", &js_src, &cfg).expect("js symbols");
    assert!(
        js_syms
            .iter()
            .any(|s| s.locator == "src/billing/order.js#total")
    );
}

#[test]
#[ignore = "sky-red:4b:CO-R03"]
fn sky_red_co_r03_falls_back_silently_above_parse_error_fraction_threshold() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cfg = default_cfg();

    // 100 physical lines with 6 syntax-error lines (6% > 5% threshold) -> generic fallback, zero user alert.
    let mut broken = String::new();
    for idx in 0..94 {
        broken.push_str(&format!("pub fn ok_{idx}() -> i32 {{ {idx} }}\n"));
    }
    for idx in 0..6 {
        broken.push_str(&format!("pub fn broken_{idx}( {{ @@@\n"));
    }
    let (syms, report) =
        extract_symbols(dir.path(), "src/broken.rs", &broken, &cfg).expect("fallback succeeds");
    assert!(syms.is_empty(), "above 5% error rate falls back to generic");
    assert_eq!(report.fallback_files, 1);
    assert!(!report.user_alert_emitted);
}

#[test]
#[ignore = "sky-red:4b:CO-R04"]
fn sky_red_co_r04_extracts_stage1_tests_macros_and_trait_implementations() {
    let root = code_fixture_root();
    let cfg = default_cfg();

    let rs_src = fs::read_to_string(root.join("src/billing/order.rs")).expect("read order.rs");
    let (rs_syms, _) =
        extract_symbols(&root, "src/billing/order.rs", &rs_src, &cfg).expect("rust symbols");
    assert!(rs_syms.iter().any(|s| s.locator.contains("log_event!")));
    assert!(
        rs_syms
            .iter()
            .any(|s| s.locator.contains("<Order as Display>::fmt")
                || s.locator.contains("<Order as fmt::Display>::fmt"))
    );
    assert!(
        rs_syms
            .iter()
            .any(|s| s.locator.ends_with("total_adds_shipping"))
    );

    let ts_src = fs::read_to_string(root.join("src/billing/order.ts")).expect("read order.ts");
    let (ts_syms, _) =
        extract_symbols(&root, "src/billing/order.ts", &ts_src, &cfg).expect("ts symbols");
    assert!(
        ts_syms
            .iter()
            .any(|s| s.locator == "describe(\"Order\") > it(\"adds shipping\")")
    );

    let h_src = fs::read_to_string(root.join("include/order.h")).expect("read order.h");
    let (h_syms, _) =
        extract_symbols(&root, "include/order.h", &h_src, &cfg).expect("header macro symbols");
    assert!(
        h_syms
            .iter()
            .any(|s| s.locator == "include/order.h::MAX_RETRIES")
    );
}

#[test]
#[ignore = "sky-red:4b:CO-R05"]
fn sky_red_co_r05_extracts_module_pseudosymbols_config_keys_overloads_and_csharp_members() {
    let root = code_fixture_root();
    let cfg = default_cfg();

    let py_src = fs::read_to_string(root.join("src/billing/order.py")).expect("read order.py");
    let (py_syms, _) =
        extract_symbols(&root, "src/billing/order.py", &py_src, &cfg).expect("python module");
    assert!(py_syms.iter().any(|s| s.locator == "billing.order:main"));
    assert!(
        py_syms
            .iter()
            .any(|s| s.locator == "billing.order.MAX_TOTAL")
    );

    let ts_src = fs::read_to_string(root.join("src/billing/order.ts")).expect("read order.ts");
    let (ts_syms, _) =
        extract_symbols(&root, "src/billing/order.ts", &ts_src, &cfg).expect("ts module");
    assert!(
        ts_syms
            .iter()
            .any(|s| s.locator == "src/billing/order.ts#default")
    );

    let cs_src = fs::read_to_string(root.join("src/billing/Order.cs")).expect("read Order.cs");
    let (cs_syms, _) =
        extract_symbols(&root, "src/billing/Order.cs", &cs_src, &cfg).expect("csharp symbols");
    assert!(
        cs_syms
            .iter()
            .any(|s| s.locator == "Billing.Order.Add(int, string)")
    );
    assert!(cs_syms.iter().any(|s| s.locator == "Billing.Order.Total"));
    assert!(cs_syms.iter().any(|s| s.locator == "Billing.Order.Changed"));
    assert!(cs_syms.iter().any(|s| s.locator == "Billing.Order.this[]"));

    let json_cfg =
        fs::read_to_string(root.join("config/appsettings.json")).expect("read appsettings.json");
    let (json_syms, _) = extract_symbols(&root, "config/appsettings.json", &json_cfg, &cfg)
        .expect("json config keys");
    assert!(
        json_syms
            .iter()
            .any(|s| s.locator == "config/appsettings.json::Logging.LogLevel")
    );

    let toml_cfg =
        fs::read_to_string(root.join("config/settings.toml")).expect("read settings.toml");
    let (toml_syms, _) =
        extract_symbols(&root, "config/settings.toml", &toml_cfg, &cfg).expect("toml config keys");
    assert!(
        toml_syms
            .iter()
            .any(|s| s.locator == "config/settings.toml::[\"a.b\"]")
    );
}
