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
- The eight protected 0A files, `layout_tests.rs`, `agents_canvas/tests.rs` and `third_party/gpui` had no diff.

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
