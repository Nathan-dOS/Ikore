# Redaction of quoted values in the execution timeline (2026-12-24)

- **Branch**: `fix/timeline-redaction`, base `0391ac6` (`main`).
- **Policy**: offline, no real model or provider, no real database, made-up values only. No migration.

## The defect

The payload of a timeline event was redacted after it was serialized. A quote inside a text is
written `\"` there, so for `API_KEY="value"` the backslash was taken for the value.

| Text | Frame of a CLI | Event the app writes |
|---|---|---|
| `API_KEY="value"` | hidden, invalid JSON | **kept in the database**, invalid JSON |
| `{"password": "value"}` inside a text | hidden | **kept in the database** |
| `API_KEY=value`, `password = 'value'` | hidden | hidden |

The summary of an event was redacted as plain text and was not affected. Frames of a CLI are
redacted once, as text, before they reach the timeline.

## The fix

Every name and every text of a payload is redacted as the text it is, before the payload is
serialized. A field whose name is a secret's (`password`, `token`, ...) hides its whole value.

## Older rows

Repaired once, by the background work of the app, 200 rows at a time:

- a broken row of a CLI frame is built again from the frame the terminal kept;
- another broken row is withheld, keeping only its source;
- a readable row is redacted again, and written only when it changes.

When rows changed, the search cache is deleted (it is rebuilt), each recovery snapshot is repaired
on a copy that replaces it after an integrity check, and the database is compacted at the next
opening, before anything else writes.

## Evidence

- The two tests of the write path failed on `main` before the change.
- 12 timeline tests, with the repair on a real database, its snapshot, its cache and the background
  work of the app.
- Full tier (`scripts/test-tier.ps1 -Tier full`, `NEXTEST_TEST_THREADS=4`), with another build
  running on the machine: 3,967 passed, 1 failed on a readiness deadline and 6 flaky, all in
  timing tests of the CLI and process control. Those tests passed alone with `--profile strict`.
- Cost of preparing one event, debug build: 219 µs before, 257 µs after.

## Limits

- Not run on a real database.
- Compaction happens once, needs free disk space, and lengthens that one opening.
- A build without this change keeps writing broken rows, and the repair does not come back for them.
- `permission_refusal_events` stores the refused action as it came, without redaction. It is not
  part of the timeline and is not changed here.
