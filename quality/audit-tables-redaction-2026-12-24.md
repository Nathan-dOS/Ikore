# Secrets in the two audit tables (2026-12-24)

- **Branch**: `fix/audit-tables-redaction`, base `d485abd` (`main`).
- **Policy**: offline, no real model or provider, no real database, made-up values only. No migration.

## The defect

Two audit tables kept the text of an agent as it came:

| Table | Columns | Where the text comes from |
|---|---|---|
| `permission_refusal_events` | `action`, `display_text` | the command or path the agent asked for |
| `cli_subagent_events` | `subagent_name`, `task_summary` | the input the CLI agent gave the subagent tool, read from the raw frame |

Nothing on the way redacted either one: the CLI adapter parses the subagent input before the
terminal redacts the frame for storage.

## Who reads them

- `permission_refusal_events`: the round guard of a pipeline loop reads `action` by its ending
  (` to a protected check file`) and puts the matching ones in the failure digest of the round,
  which redacts its own input. The interface, the Companion tools and the search index do not
  read the table. `list_permission_refusal_history` is called only by tests.
- `cli_subagent_events`: `list_cli_subagent_events` is called only by tests.
- The in-memory refusal alert: `list_permission_refusal_alerts` is called only by tests, and the
  alert is cleared with the grant of the execution.

## The fix

Each text is redacted as plain text before anything keeps it. The history line of a refusal is
built from the redacted action and label, not redacted after it is put together. A text the
redaction cannot work through is replaced by the omitted-content notice. The alert carries the
redacted action. `agent_label` and `agent_id` columns are not free text of a run and are not
changed.

## Older rows

The repair of the [timeline redaction](timeline-redaction-2026-12-24.md) now covers the two
tables, each with its own mark in `runtime_settings`
(`repair.permission_refusal_redaction.v1`, `repair.cli_subagent_redaction.v1`), because the mark
of the timeline is already done on an app that ran the earlier fix. Rows are written only when
they change. When rows changed, each recovery snapshot is repaired on a copy and the database is
compacted at the next opening. The search cache is not touched: it indexes the timeline only.

## Evidence

- The four tests of the write path failed on `main` before the change: the value was in the alert
  and in both tables, and a text with more values than the redaction marks failed the whole record.
- 6 tests in `audit_redaction_tests.rs`, on real test databases: both write paths, the ending the
  round guard reads, the repair with a snapshot and the compaction, and the background work of the
  app.
- `scripts/test-tier.ps1 -Tier full`: fmt, crate boundaries and Clippy with `-D warnings` passed.
  Of 3,974 tests, 3,968 passed (20 of them flaky) and 6 failed, all in git and CLI process
  tests: `ResumeThread returned suspend count 2`, `cli_process_failed` where another code was
  expected, the 10 s CLI version check and one count assertion in the canvas offer test. The
  known causes are in [docs/testing.md](../docs/testing.md#flaky-tests).
- The 26 flaky and failed tests then passed with `--profile strict`: 16 in a run with four test
  threads, where 4 failed again on `ResumeThread` and time limits; those 4 and the 6 above passed
  in a run with two test threads.
- Doctests (`cargo test --locked --workspace --doc`) passed; run apart, since the tier stops at
  the failed step.

## Limits

- Not run on a real database.
- Compaction needs free disk space and lengthens one opening.
- A build without this change keeps writing raw rows, and the repair does not come back for them.
- The CLI adapter cuts a subagent task at 160 characters before anything redacts it. A quoted
  value with spaces that the cut leaves without its closing quote is hidden only up to its first
  space, and a known token cut below its minimum length is not recognized.
- The permission override suggested by a refusal keeps the command or folder as it came, in
  memory, because it has to match the next request. It would be persisted only if the developer
  added it to the agent's permission, and no screen calls `apply_permission_override` today.
- `execution_agent_summaries` stores the summary an agent emitted, parsed from the raw CLI
  output, without redaction. It is not one of the two tables and is not changed here.
