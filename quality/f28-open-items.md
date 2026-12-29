# Feature 28: to revisit when the implementation ends

Caveats left open on purpose, to be looked at once Feature 28 is implemented. Each one says what
was seen and how it is known. Remove an item when it is handled.

## Found on 2026-12-24, during the redaction of the audit tables (PR #106)

### 1. A subagent task is cut before it is redacted

- **Where**: `refine_subagent_signal` in
  `crates/ikore-terminal/src/terminals/adapters/claude.rs` keeps the first 160 characters of the
  task. The cut text goes to the terminal notice and to `cli_subagent_events`, and both are
  redacted after the cut.
- **Risk**: a quoted value with spaces that loses its closing quote in the cut is hidden only up
  to its first space, so the rest stays readable. A known token cut below its minimum length is
  not recognized.
- **How it is known**: from the code and the patterns of the redactor. No test reproduces it.
- **Note for the fix**: redact the whole text and cut afterwards. `ikore-terminal` reaches the
  redaction through its host (`host.redact_secrets`), not through `ikore-text-policy`.

### 2. A race in a test of the stage failure checkpoint

- **Where**: `an_exhausted_retry_budget_parks_on_a_decision_and_resumes_where_it_stopped` in
  `crates/ikore-test-support/tests/stage_failure_checkpoint.rs`.
- **What happens**: after the retry it expects the job to be `pending`, while the job worker runs
  on the same database and can claim it first, leaving it `running`.
- **How it is known**: it failed once and passed on the retry in the Linux job of the CI of
  PR #106 (run 51662747587), which fails on flaky tests. Not reproduced locally.

### 3. A `git push` test failed on `main`

- **Where**:
  `git_tool::tests::push_succeeds_with_upstream_blocks_protected_and_diverged_and_classifies_auth`,
  assertion at `crates/ikore-core/src/git_tool/tests.rs:1249`: a rejected push did not carry the
  `PUSH_REJECTED` violation.
- **How it is known**: it failed in its three tries in the second Windows test shard of the CI of
  `main` at `d485abd` (merge of #104), run 51616715486. It passed in the CI of PR #106. The cause
  was not investigated.

### 4. The machine turn between the two checkouts was not respected

- **What happens**: the two checkouts used to build this feature share a lock so that only one
  runs heavy builds at a time. On 2026-12-24 the Layer 4 checkout ran Clippy while the other one
  held the lock. It is a matter of the work process, not of the product.
- **Why it matters**: heavy builds in parallel can make the process control and timing tests fail
  ([docs/testing.md](../docs/testing.md#flaky-tests)).

## Found on 2026-12-26, with the embedded typefaces (4G)

### 5. The licenses of the typefaces when only the binary is handed over

- **Where**: the notices are in `crates/ikore-ui/assets/fonts/<family>/OFL.txt`, and each file of a
  typeface carries its own inside.
- **What is missing**: the SIL Open Font License asks for the notice where a person can see it. There
  is no installer yet, and nothing in the app shows the notices.
- **Note for the fix**: ship the files beside the binary, or add a page of licenses to the app, before
  the first release that hands over the executable alone. The Lucide icons need the same.

## Found on 2026-12-26, with the profiles in Settings (4G)

### 6. A screen reader gets nothing from the window

- **Where**: the vendored GPUI has no accessibility tree on Windows, so no control has a name or a
  state outside the screen. It is so in the whole app, not only in Settings.
- **What it leaves out**: the plan of the 4G asks for the name and the state of each profile, and for
  the result of a save to be announced. Both are on screen, and the keyboard reaches everything.
- **Note for the fix**: it needs a change in `third_party/gpui`, or a newer GPUI.

## Found on 2026-12-29, in the acceptance of the 4G (12I)

### 7. Tab reaches what is out of sight and does not bring it into view

- **Where**: any page that scrolls. In a walk of 45 steps over 18 screens at 1280 x 800, the keyboard
  went below the fold in four of them: the lines of "Since yesterday" on the Home, the last answers of
  the list of decisions, the end of the files of a review and the rest of an architecture break.
- **What happens**: everything in sight shows its focus, and a stop below the fold is reached and can
  be pressed, but nothing on the screen says where the keyboard is until it comes back.
- **Note for the fix**: GPUI does not say where the focused element is. Either it learns to
  (`third_party/gpui`, which needs the owner's word), or each page scrolls to its own rows.

### 8. Sentences of the core still say "(s)"

- **Where**: messages written by `ikore-core` and shown as they come, such as the ones in
  `crates/ikore-core/src/host/close.rs`. The interface writes its own in full since 12I.
- **Why it was left**: the finish of 12I had no change outside the interface.

### 9. A race in a test of the default pipelines

- **Where**: `integrated_charge_yields_to_implementation_and_applies_only_accepted_rules_at_close` in
  `crates/ikore-test-support/tests/f28_default_pipelines_e2e.rs`, at the reconciliation of the base.
- **What happens**: it cancels a pulsation and reconciles at once. When a unit is still on its way out,
  the core answers "Wait for the running or publishing unit to finish before reconciling."
- **How it is known**: it failed once in the first Windows test shard of the CI of PR #131 (run
  52463059589), and passed in the two runs before it. That PR changes nothing outside the interface.
- **Note for the fix**: wait for the unit to end, as the other steps of the same test do.
