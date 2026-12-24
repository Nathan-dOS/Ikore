# Secrets in the audit tables and the agent summaries (2026-12-24)

- **Branch**: `fix/audit-tables-redaction`, base `d485abd` (`main`).
- **Policy**: offline, no real model or provider, no real database, made-up values only. No migration.

## The defect

Two audit tables and the summaries of the agents kept the text of an agent as it came:

| Table | Columns | Where the text comes from |
|---|---|---|
| `permission_refusal_events` | `action`, `display_text` | the command or path the agent asked for |
| `cli_subagent_events` | `subagent_name`, `task_summary` | the input the CLI agent gave the subagent tool, read from the raw frame |
| `execution_agent_summaries` | `action`, `where_target`, `next_step`, `display_line`, `invalid_reason` | the summary the agent emitted, parsed from the raw CLI output |

Nothing on the way redacted them: the CLI adapter parses the subagent input before the
terminal redacts the frame for storage, and a pipeline reads a summary from the raw output.

## Who reads them

- `permission_refusal_events`: the round guard of a pipeline loop reads `action` by its ending
  (` to a protected check file`) and puts the matching ones in the failure digest of the round,
  which redacts its own input. The interface, the Companion tools and the search index do not
  read the table. `list_permission_refusal_history` is called only by tests.
- `cli_subagent_events`: `list_cli_subagent_events` is called only by tests.
- `execution_agent_summaries`: on `main`, `last_summary` and `list_summary_events` are called
  only by tests. The branch of Layer 4, not merged yet, shows `display_line` on the Logs and
  Pulsations screens.
- The in-memory refusal alert: `list_permission_refusal_alerts` is called only by tests, and the
  alert is cleared with the grant of the execution.

## The fix

Each text is redacted as plain text before anything keeps it. The history line of a refusal is
built from the redacted action and label, not redacted after it is put together. A text the
redaction cannot work through is replaced by the omitted-content notice. The alert carries the
redacted action. `agent_label` and `agent_id` columns are not free text of a run and are not
changed.

A summary is judged as the agent wrote it and then kept redacted, field by field, with the line
built from the redacted fields. The reason of a refused output can quote the output escaped
(`"API_KEY=\"…\""`), where the redaction cannot find the value, so a reason with a quoted
value is left out.

## Older rows

The repair of the [timeline redaction](timeline-redaction-2026-12-24.md) now covers the three
tables, each with its own mark in `runtime_settings`
(`repair.permission_refusal_redaction.v1`, `repair.cli_subagent_redaction.v1`,
`repair.agent_summary_redaction.v1`), because the mark of the timeline is already done on an
app that ran the earlier fix. Rows are written only when
they change. When rows changed, each recovery snapshot is repaired on a copy and the database is
compacted at the next opening. The search cache is not touched: it indexes the timeline only.

## Evidence

- The four tests of the two tables failed on `main` before the change: the value was in the alert
  and in both tables, and a text with more values than the redaction marks failed the whole record.
- The four tests that cover the summaries failed before their fix: a summary and the reason of a
  refused output kept the value, and the repair did not touch the table.
- 8 tests in `audit_redaction_tests.rs`, on real test databases: the three write paths, the ending
  the round guard reads, the repair with a snapshot and the compaction, and the background work of
  the app.
- `scripts/test-tier.ps1 -Tier full` with four test threads: fmt, crate boundaries, Clippy with
  `-D warnings` and doctests passed, and all 3,976 tests passed. 11 of them were flaky, in git
  subprocess, process control, CLI and end-to-end timing tests
  ([docs/testing.md](../docs/testing.md#flaky-tests)); they then passed with `--profile strict`.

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
- A reason that quotes the output is left out even when what it quoted held no secret.
