# Feature 28 · 4G · Shell and reading surfaces (12G)

This record covers the two implementation batches for the six v1 profiles. The normal launch still uses v4. Run `scripts/open-visual-demo.ps1 -Scenario demo-4g` for an isolated project with the appearance editor. No provider or production database is needed.

## Shared surfaces

On 2026-12-27 the base was `197bbac`. The release application was built with `cargo build --locked --release -p ikore-app`. The base executable was preserved from `40010a9`, with only documentation changes in between. The Windows display had 2,880 × 1,800 physical pixels at 225%. The client in the latency probes was 1,280 × 779.11 logical pixels.

### Reproductions and checks

- Industrial originally gave a Settings button a 6 px corner instead of 2 px. The regression test now checks all six families in both modes and the shape of the floating sheet. The overlay does not take a place in the layout. The button keeps the same inset by using one pixel of its internal padding on each edge.
- In GPUI, the preview test visits all 432 combinations of profile, theme, motion, size, content and details. The integration test applies six profiles during three replies and three terminal event streams. It checks the live identifiers and counts, selected UTF-8 text, scroll offset, detached chat frame, pipeline zoom and node, and log query.
- The first fast run caught Portuguese in a test string. The new fixture spells *résumé* with combining accents and includes an emoji. The language test and its exemptions were left alone.
- All 72 focused tests passed in strict mode. The fast tier passed 1,202 tests. Affected passed 1,210. The full tier passed 4,723 tests with 34 skipped and 7 doctests. All tiers used four nextest threads. Formatting, crate boundaries, Clippy with warnings denied and the GPUI structure check passed.
- The full run retried eleven tests outside the UI. Seven involved the Windows Git child process returning a suspension count of two. The other failures involved an index becoming ready, project charge state, a simulated CLI timing out before its output limit and the default pipeline charge step. All eleven passed together with retries disabled, without a simultaneous capture. The full run overlapped offline captures, so the slow-test inventory was inspected with `-DryRun` only.
- The eight protected 0A files, `layout_tests.rs` and `agents_canvas/tests.rs` had no diff. `third_party/gpui` had no diff in the initial `581f1cf` batch and later received the explicitly authorized `HVC-GPUI-011` security patch below.

### RustSec and vendored GPUI follow-up (`HVC-GPUI-011`)

PR #127 initially failed only `advisories / Cargo audit (RustSec)` on `RUSTSEC-2026-0724` (`zbus 5.19.0 < 6.9.0`, pulled on Linux/FreeBSD by vendored `gpui`'s `oo7` and `ashpd`). With explicit authorization from Nathan on 2026-12-27 to apply the minimal adjustment in `third_party/gpui` without disabling or ignoring RustSec, patch `HVC-GPUI-011` (allocated as `011` because `HVC-GPUI-010` was already assigned on 2026-11-09 to test-only DPI/layout-node hooks; see `third_party/gpui/IKORE-PATCHES.md` and `quality/stage7-report.md`) updated:

- `third_party/gpui/Cargo.toml`: `oo7` `0.5.0 -> 0.7.3`, `ashpd` `0.11 -> 0.14.3` (`features = ["async-io", "file_chooser", "open_uri", "settings"]`, `default-features = false`), and `http_client` (`gpui_http_client`) `0.2.2 -> 0.3.0` (required because `zbus 6.9.0` pulls `zruntime 0.2.5` and `zocket 0.2.2` requiring `libc >= 0.2.191`, where `libc >= 0.2.190` removed `ENOATTR` on Linux and broke `xattr 0.2.3` via `gpui_http_client 0.2.2 -> zed-async-tar 0.5.0-zed`).
- `third_party/gpui/src/platform/linux/platform.rs`: adapted `ashpd 0.14.3` URI handling (`ashpd::Uri::parse` and `http_client::Url::parse(uri.as_str())` before `to_file_path()`).
- `third_party/gpui/src/app.rs`: removed obsolete `NullHttpClient::type_name` removed in `gpui_http_client 0.3.0`.
- `Cargo.lock`: resolved `zbus 6.9.0`, `libc 0.2.191`, `bitflags 2.13.2`, and `gpui_http_client 0.3.0`, keeping `rustix 1.1.4` and adding zero extra `windows-sys` crates to Windows (27 unused transitive crates removed from the Windows graph).

Revalidation after `HVC-GPUI-011`:

- `cargo-audit v0.23.0` against live RustSec DB `a2b2d223`: `0` vulnerabilities, no ignores.
- Linux compilation on WSL Ubuntu (`rustc 1.98.0`): `cargo check --locked` passed with zero errors or warnings in `gpui` across `-p gpui --lib`, `-p ikore-ui --all-targets`, `-p ikore-app --bins`, and all headless crates.
- `scripts/audit-supply-chain.ps1` (Windows graph): passed across `553` packages (`0` denied, `0` missing, `0` unapproved sources; every added/updated package in `Cargo.lock` is MIT or Apache-2.0 from crates.io).
- `scripts/check-gpui-structure.ps1`, `scripts/check-crate-boundaries.ps1`, `cargo fmt --all -- --check`, `rustfmt --edition 2024 --check` on the modified GPUI files, `cargo check --locked -p ikore-app --no-default-features --bins`, and `cargo test --locked -p ikore-terminal --lib --no-default-features` (`307` passed, `4` ignored) passed.
- `$env:NEXTEST_TEST_THREADS = '4'; .\scripts\test-tier.ps1 -Tier full` passed (`fmt`, boundaries, Clippy `-D warnings`, `4,723` tests passed, `34` skipped, `7` doctests). Two external flaky tests (`only_an_accepted_decision_reaches_the_rules_sky_and_the_forge` and `canvas_cli_offer_requires_consent_and_publishes_one_localized_drawing_on_all_backends`) passed `2/2` on sequential rerun in `--profile strict --test-threads 1` (`27.221 s`).
- The eight protected 0A files, `layout_tests.rs`, and `agents_canvas/tests.rs` remained with zero diff.

### Release timing

The benchmark ran offline, with no build, test, screenshot or other measurement in parallel. Both executables used High Contrast, 30 warmup frames, then 370 intervals per scenario or 1,170 in the appearance probes. The table reports GPUI frame callback intervals in milliseconds. The choice column is the P95 from input to the observation after the updated frame.

| Scenario | Base P95 | Base P99 | Candidate P95 | Candidate P99 | Choice P95 |
|---|---:|---:|---:|---:|---:|
| idle | 9.12 | 9.55 | 8.99 | 9.27 | — |
| shell-single-page | 9.24 | 9.62 | 9.22 | 9.84 | — |
| appearance-preview | 10.18 | 11.59 | 10.19 | 12.28 | 12.70 |
| appearance-apply | 12.22 | 14.70 | 11.98 | 14.14 | 25.15 |
| dock-closed | 9.20 | 9.52 | 9.03 | 9.38 | — |
| dock-three-streams | 10.91 | 12.73 | 11.58 | 14.01 | — |

The paired run started at 12:22 UTC−03. Both executables passed all limits including P99 ≤ 16.67 ms and P95 ≤ idle + 4 ms. There were 149 choices in each probe. Earlier runs failed the idle check, then shell and Apply. At 11:21 both the reference and candidate missed the shell limit at 17.25 and 18.26 ms P99. The reference also failed Apply and the dock. Those attempts are retained alongside the repeat in `target/stage6/12g`. No threshold, scenario code or application binary changed between these runs.

### Native captures

Use `scripts/capture-ui-visual.ps1` and compare the pixels with the reported state. A short scenario name such as `demo-4b` reports `4b-overview` as the rendered scene. The driver records both names. An early pilot revealed that a ready signal can precede the presentation of a floating sheet. When a modal is expected, a print showing the unshaded rail is rejected. Verify other sheets directly at their expected positions. QA scale changes affect the disposable client window only. The operating system keeps drawing its frame at the physical monitor scale.
