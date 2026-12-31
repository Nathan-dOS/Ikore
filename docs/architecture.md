# Architecture

Ikore is a local Windows x64 desktop application built with Rust and
GPUI. The UI and domain services share one process and use typed Rust calls.
The terminal and shared-contract boundaries were separated in ADR-031 (2026-10-23).

| Crate | Responsibility |
|---|---|
| [ikore-app](../crates/ikore-app/src/main.rs) | Application startup and composition root |
| [ikore-contracts](../crates/ikore-contracts/src/lib.rs) | Shared execution, stage, timeout, usage and redaction values |
| [ikore-terminal](../crates/ikore-terminal/src/lib.rs) | CLI services, repository, adapters, process isolation, discovery and subscription quota |
| [ikore-voice](../crates/ikore-voice/src/lib.rs) | Pinned speech runtime install, microphone capture, global push-to-talk and earcons |
| [ikore-media](../crates/ikore-media/src/lib.rs) | Audio, video and PDF by the player, decoders and renderer of Windows; other systems answer with an error the reader shows as a card |
| [ikore-sky](../crates/ikore-sky/src/lib.rs) | The Observatory: its Markdown format, code coordinates, index, search and human edits |
| [ikore-text-policy](../crates/ikore-text-policy/src/lib.rs) | The English output policy, secret redaction and sensitive paths, shared by core and Sky |
| [ikore-mcp](../crates/ikore-mcp/src/main.rs) | Console bridge that carries the MCP frames of a CLI to the app, with the standard library only |
| [ikore-core](../crates/ikore-core/src/lib.rs) | Domain, migrations, workspace, provider routing, orchestration and terminal host integration |
| [ikore-ui](../crates/ikore-ui/src/lib.rs) | Native views, review controls and design system |
| [ikore-editor](../crates/ikore-editor/src/lib.rs) | Text model, selection, undo, diff and Markdown support |
| [ikore-test-support](../crates/ikore-test-support/src/lib.rs) | Isolated harnesses, doubles and integration fixtures |

`ikore-core` does not depend on GPUI. The vendored GPUI package and its local
changes are documented in [IKORE-PATCHES.md](../third_party/gpui/IKORE-PATCHES.md).

Outside `crates/`, `scripts/` has the test tiers, the quality gate and the audits,
`quality/` the dated reports, `third_party/gpui` the vendored framework and
`parity/` the map from the tests of the retired frontend to the Rust ones.

The dependency direction is `ikore-core -> ikore-terminal -> ikore-contracts`, with
core also using contracts directly. Terminal has no dependency on core, UI or
the integration harness, including development dependencies. Shared values are
reexported through their established core paths. Core service facades retain
the existing constructors and adapt application requests to the CLI subsystem.
Core also depends on `ikore-voice`, a leaf with no local dependency at all, and on
`ikore-sky`, whose only local dependency is `ikore-text-policy`. The
[boundary check](../scripts/check-crate-boundaries.ps1) validates the Cargo
graph, including optional features and build/development edges.

Core supplies the terminal's host capabilities: authorized input preparation,
workspace projection, output sanitization and global usage recording. A candidate
input proof is not authority: core checks its concrete type and exact prompt
before returning a validated projection. Privileged range authorization remains
private to core. SQLite migrations remain core-owned; the terminal repository
uses that same migrated database. See [ADR-031](adr/031-terminal-boundary.md).

## Pipelines

A change runs through the main pipeline, the six stages of a pulsation, described
in [Execution and review](#execution-and-review). Its stages belong to the app and
its models are chosen in Settings. Around it a project has two other kinds:

- the [defaults](../crates/ikore-core/src/pipeline_files/defaults.rs) of the app:
  `star-repair` and `sky-chart` keep the Observatory up to date, `Notes` structures
  a captured note, and "Create feature" is the journey of the Forge;
- the ones a developer draws, one file each in `.ikore/pipelines/<id>.yaml`, on the
  branch where they are used.

[pipeline_files](../crates/ikore-core/src/pipeline_files/mod.rs) reads a file
strictly: limits of size and nesting apply while it is parsed, any problem refuses
the whole file, and each problem names its line. Finding a file never starts it. The
developer activates one revision, and the app keeps
[what that revision may reach](../crates/ikore-core/src/pipeline_files/access.rs):
files, commands, Sky, other agents, the internet and the models its content is sent
to. A later revision that reaches further waits for a confirmation, wherever the
change came from.

An execution pins the revision it began with and runs it as a
[graph](../crates/ikore-core/src/pipeline_files/engine.rs). An agent starts when
every agent linked into it has finished, and hands its answer only to the agents its
links name. Two agents may write at the same time only when their folders cannot
overlap.

| Part | What the host does |
|---|---|
| [Return loop](../crates/ikore-core/src/pipeline_files/loops.rs) | Judges each delivery: its format, its checks and its reviewer. A failed one sends the agent back with only the part that failed, twice by default and three times at most, and then pauses for the developer |
| [Checkpoints](../crates/ikore-core/src/pipeline_files/checkpoints.rs) | Records a review, a question or a loop that ran out in the transaction of the delivery, so it survives a crash. Meanwhile the execution keeps its files, nothing after the agent runs, and the first answer wins |
| [Links between pipelines](../crates/ikore-core/src/pipeline_files/calls.rs) | Starts a pipeline with the message another one exports, or lets an agent call a pipeline and wait for its answer without holding a CLI slot |
| [Schedules](../crates/ikore-core/src/pipeline_files/schedules.rs) | Runs a pipeline at a time of day. An occurrence missed while the app was closed runs once if it is not too late, never in a burst, and a check may skip it before any quota is spent |
| [Actions](../crates/ikore-core/src/pipeline_files/actions.rs) | Commits, opens a pull request and waits for its checks, without a model. A commit hook that fails is never skipped |

Agents do not write to the checkout. The CLIs run with their own write tools off, and
a write goes through [mediated_writes](../crates/ikore-core/src/mediated_writes/mod.rs),
where the host compares it with the scope of the agent, with who holds the file and
with the version the agent read, and then records the author of each line.

## Execution and review

### Companion dock and feature starts

The Companion dock is a native shell surface sharing the same conversation
state as the full Chat view. Loading, streaming, cancellation and errors belong
to a conversation, rather than the selected view. Project hydration has its own
generation; a result from an old project or operation cannot replace current
state. Markdown/diff parsing is cached by message content. Unchanged text pieces
retain their measurement state across streamed appends. Each text layout keeps
at most four exact wrapping/truncation measurements, evicting the least recently
used state. Inherited text style and rem size invalidate the cache; selection
highlights and current hit-testing bounds remain frame-specific.

Selectable Markdown paragraphs apply spacing and typography to their existing
text container. This avoids a redundant layout node while retaining native
text measurement, complete projections and current selection bounds.

Text painting preserves scene layers when skipping a background with no colors
or foreground glyphs proven outside the existing vertical visibility guard.
Full text layout, selection and copy remain available; decorated foreground
runs retain the original painting path.

A conversation is either in the Companion tab or in the floating chat, never in
both, so its composer is mounted once. While it floats, the tab says where it
went; "Open in tab" takes it back and closes its bubble. The floating chat is one
window with up to four bubbles, plus a second window when the screen has room,
drawn inside the app window. A fifth bubble sends the oldest one that is not
waiting for a reply back to the tab. It never opens by itself.

Core stores one floating layout for the whole app (`companion.float.v1`) and
versioned unsent drafts per project, separately from sent chat messages. The
layout saved per project before `4E` is read once. Monotonic revisions prevent
delayed saves from restoring an older draft after Send. Decision drafts retain
their decision identity and state version: restoring text never submits it or
renews the authority of an old card.

`PendingDecision` is a read-only projection over existing checkpoints, failures,
clarifications, Forge questions and delivery/reconciliation state. Its identifiers
and action list are presentation data. Trusted native controls call the existing
domain commands, which recheck the exact checkpoint, revision and state version.
The Companion's new decision/brief tools are read-only and project-scoped. Opening
a card does not start a model request or add a write to a pipeline transition.
Resolution conversations are created lazily when the developer asks for help.

`FeatureForgeService::preview_approve_and_start` reads approval, wave capacity,
dependencies, task availability, source freshness, reconciliation state, model
configuration, destination planning and context budget. It does not approve or
reserve anything. Route/target/provider and runtime-configuration reads use the
same supplied SQLite connection as the preview snapshot, avoiding nested readers
that could deadlock against a worker waiting to commit. The command
`approve_and_start` repeats the domain guards and
preserves successful approval and wave placement when a later step is blocked.
It selects the outstanding tasks of the approved feature revision without moving
prerequisites or increasing wave capacity. The existing `forge_commands` log
stores progress and the frozen task selection; a stable child dispatch request
provides idempotency across double clicks, retries and process restart.

Feature Agent questions keep the existing text list and add bounded explanations,
options and a recommendation in the same model call. Old stored responses default
to empty advisory metadata. Choosing an option fills an editable developer draft;
it neither sends a message nor grants approval.

This release does not enable delegated review or an automatic answer interpreter.
The six pipeline stages and four human artifact-review checkpoints remain in
force. Qualification is recorded in the
[Companion validation record](../quality/companion-dock-validation-2026-11-06.md).

Feature Forge refines scope and produces approved backlog tasks. Starting a
pulsation freezes the selected task revisions and their approved context.
The pipeline retains six stages:

```mermaid
flowchart LR
    Tasks[Approved tasks] --> Intake
    Intake --> Specification --> Contract --> Code --> Test --> Integrator
    Integrator --> Report[Pulsation report]
    Specification <--> Review[Human checkpoints]
    Contract <--> Review
    Test <--> Review
    Integrator <--> Review
```

The Rust host owns identifiers, input revisions, hashes, permitted writes,
state transitions and publication. Pipeline v4 divides suitable stages into
bounded work units under a frozen plan; a worker result does not independently
advance the pipeline. See [ADR-022](adr/022-stage-composition.md).

Forge resolves task file candidates through bounded reads of the registered
repository, supported manifests and approved scope. Optional file overrides
are validated inside that root. The immutable batch stores `taskDestinations`
with their origin and `destinationNotices` separately from approved task prose;
these candidates do not authorize writes. Stage preparation keeps existing
sources distinct from proposed destinations. Unknown stacks receive an
architecture-document candidate and a notice. Older manifests default these
arrays to empty and keep their preventive path checkpoint compatibility.

Batch admission and legacy handoff accounting use the same model-facing
manifest projection as the prompt: duplicated feature backlog drafts are
excluded, while selected tasks and approved scope remain complete. Dispatch
reserves half the applicable prompt capacity: the global character limit for
v3 and `max(64000, 4 * context_chars_limit)` for v4. Persisted manifests and
their hashes remain complete. See the
[destination and budget validation record](../quality/forge-destinations-validation-2026-11-02.md)
for the execution status and limits of this correction.

Review uses complete persisted documents. The derived Brief reads validated
typed payloads under the same checkpoint identity and state version. It does
not replace the persisted documents or the host's approval checks. Confirm and
Flag help compose revision feedback; the Visualizer's note is consultative.
Its prompt prioritizes the decision-relevant point and explains practical
implications only when supported by cited brief content. The host keeps layout,
and the agent cannot invent or reclassify findings. This is a native Review
Brief aid, not a Markdown-to-HTML plan converter.
See [ADR-027](adr/README.md#adr-027-review-brief-and-report).

Supported stage failures can park at a checkpoint for the actions offered by
the host: Retry, revision to a permitted stage, or Abort. Shared budgets and
generation checks continue to apply. See [ADR-021](adr/README.md#adr-021-stage-failure-checkpoints).

Companion notes sit outside the pipeline. A capture is stored before the Notes
Scribe structures it; the Scribe has no tools or repository and changes only
its own note through a host-validated contract. Notes never create tasks,
features or pulsations. See [ADR-029](adr/README.md#adr-029-companion-notes)
and [companion_notes](../crates/ikore-core/src/companion_notes/mod.rs).

Companion Canvas also sits outside the pipeline. Its framework-independent scene,
geometry, validation and SVG exporter live in `companion_drawings`; GPUI owns input,
camera and gesture history. SQLite commits content plus durable mirror intentions;
a restricted writer materializes JSON/SVG under the project's `.ikore/drawings/`
(with automatic migration from legacy `.hvc/drawings/`).
Project deletion shares the drawing service's project guard. See
[native canvas](native-canvas.md) for save, conflict and lifecycle behavior.

The published [Canvas AI authoring](canvas-ai-authoring.md) adds a separate
consent-bound job runner and V58 request/staging storage. A final-answer offer is
not permission. Native approval freezes the Companion target; publication commits
one new drawing and its ready receipt. Completion never navigates. Manual semantic
commands share core validation and preserve scene/history; no general repository
write tool is exposed. Source commit
[`92f03c4`](https://github.com/Nathan-dOS/Ikore/commit/92f03c43bd73521c9f4ee55c51c697ba84f557a8)
passed the nine-check gate on its selected source tree, excluding unrelated local
voice changes. The [publication record](../quality/canvas-ai-publication-2026-10-29.md)
distinguishes that qualification from the earlier combined checkout and states
the physical/live-provider limits and unexposed optional document resolver.

Voice dictation feeds the same capture path. The core
[voice service](../crates/ikore-core/src/voice.rs) owns the settings, installs the
pinned runtime and model on request and registers the global push-to-talk only
once both are ready. Settings retains Nemotron 3.5 ASR Streaming 0.6B with
NeMo-Speech.cpp 0.2.0 CPU and offers Whisper large-v3-turbo Q5_0 with
whisper.cpp 1.9.5 CPU. The maintainer's 2026-10-29 decision replaces the Python
Whisper medium backend with the native Whisper executable; Whisper dictation
requires no Python, PyTorch or resident service. Runtime archives and model
files are pinned by version or revision, size and SHA-256.

A held shortcut records 16 kHz mono audio in memory; on release the WAV is
written to a scratch file and transcribed by one short-lived process for the
selected backend. Whisper fixes Portuguese (`pt`) and transcription; Nemotron
retains automatic language detection. The scratch WAV is deleted after the
attempt, and a successful transcript is captured as a `voice` note in the open
project. The backend choice and push-to-talk preferences persist across
restarts. No resident speech server runs. Current qualification is recorded in
the [2026-10-29 Whisper report](../quality/whisper-cpp-validation-2026-10-29.md).

## Storage and context

SQLite stores domain state, migrations, events, checkpoints and usage records.
`IKORE_DATA_DIR` (or legacy `HVC_DATA_DIR`) isolates development and test data;
the default database location is `%APPDATA%\com.ikore.desktop\ikore.db`. Provider credentials
are managed through Settings and the operating system keyring.

The project was called Hard Vibe Code until 2026-11-10. The first start of a
renamed build moves the old data and cache folders (`com.hardvibecode.desktop`)
and the database (`hard-vibe-code.db`, with its WAL) to the new names, and a
credential stored under the old keyring service (`hard-vibe-code.runtime`) moves
the first time it is read. A running pre-rename instance keeps its folder in use.
Crates and environment variables use the `ikore` prefix with backward-compatibility fallbacks. See
[`app_names`](../crates/ikore-core/src/app_names.rs).

Project context comes from the Sky Observatory (`observatory/`, Stars and
Constellations indexed per branch and `HEAD` in SQLite via `ikore-sky` and
`sky_host`), repository reads, Tree-sitter structural analysis and Sky's pinned
local embedding model through Ollama (`nomic-embed-text:137m-v1.5-fp16`). Every
pulsation stage and Sky-granted `agent` step receives the free initial feature
package (`Sky — initial feature package`) regardless of transport (API without
tools, CLI without MCP/resume, Path C or MCP), and Forge M6 pre-flight reads
active Sky decisions through a host-internal API alongside `PROJECT_AGENT.md`.
Legacy whole-note graph retrieval, per-note embedding indexing, context
telemetry (`context_retrieval_*`, `contextUsage`), component-note enrichment and
M5 whole-file reconciliation were retired in Sky slice 4i (`V85`). Layer 5
(`V86__sky_layer5_state.sql`) adds durable `base_changed` pause-request state,
persisted auto-revert red banners until user dismissal, active human-edit
incident carryover across `HEAD` changes for unchanged notes, asynchronous
project-open Observatory rebuild (`"Sky: indexing"` with immediate degraded
lexical search while indexing), $O(1)$ `KnownConstellationIndex` lookup during
Observatory loads, pre-staged fsynced publication batches outside the `E11`
`checkout_guard`, and explicit verbatim `fp` documentation in the `propose_stars`
MCP schema. Calibration (`5-Q6`, `5-Q7`, `5-Q10`) confirmed all default search
parameters in `ikore-sky::search::params` and the 4 base Line types (`contracts`,
`tested-by`, `affects`, `link`) as final. Learning runs
as an optional post-terminality background job storing an advisory report in
SQLite without writing to the retired `knowledge/obsidian/` vault or blocking
the next pulsation.

## Process and publication boundaries

CLI adapters use executable paths and argument arrays, bounded output,
deadlines, cancellation and secret redaction. Host-controlled project checks
use a disposable writable candidate of a trusted project; this is not an
operating system security sandbox. Model-authored claims do not prove that a
check ran. Accepted execution evidence must come from host receipts.

Windows launches controlled by the terminal subsystem use one shared spawn
boundary: prepare a kill-on-close Job, create the command suspended, associate
it, identify and validate its sole initial thread, then release that thread.
The existing `Command` implementation retains argv, environment and stdio
handling. Ambiguous thread identity or failed control returns an error and
cleans up the owned child. Core keeps creation failures distinct from control
failures in validation receipts. Cleanup covers ordinary failure and unwinding;
an abrupt host exit before association can still leave a suspended child.

Automatic Feature discovery, Notes Scribe and host-context-only work units use
`Hardening::HostContextOnly`: the same native tool restrictions and empty
temporary workspace as Companion rounds (`DocumentationReconciler` was retired
in Sky slice 4i; stored rows remain readable for history while execution is
refused). Codex
retains its local session rollout so each model-less generation can be checked
against the matching current-run `turn_context.model`. Missing evidence still
rejects the result. Actual Companion rounds remain stateless and use Codex
`--ephemeral`; pipeline work with repository context keeps its read tools.

Publication validates expected content and current ownership before applying
changes. Multi-file publication uses durable, replayable intent rather than
claiming one atomic filesystem transaction.

Approving a pipeline v4 Specification issues an execution mandate: an
append-only, hash-chained record of the write envelope, executor policies,
transports, check profiles and frozen budget parameters that the later stages
run under. A stage write outside the mandate is refused at acceptance and again
at publication, and a changed transport or check profile parks the next stage
until it is restored. Every checkpoint decision records a receipt with the
digests it covered. A pure function then derives four trust layers from those
records (who ran, what could be and was written, which limits held, how the
approved criteria stand), each `clear`, `attention`, `issue`, `not_applicable`
or `unknown`; the detail reads them in the same transaction as the composed
execution, and they never decide anything. A Code or Test unit that must
change a delivered file it does not own reports `scope_insufficient` with the
file's ref; the host decides from the frozen plan and the mandate which files
it may be granted, and "Grant and retry" at the failure checkpoint issues a
`scope_grant` revision and runs the stage again, giving the unit those files
in its next plan. See [ADR-035](adr/035-execution-mandates.md).

When a pulsation ends, its terminal transition records a seal intent, and the
background lane later seals it: the host derives an in-toto statement from its
own rows (subjects are the applied files with their digests; the predicate
holds identifiers, digests, states and counters only), signs it in a DSSE
envelope with an Ed25519 key kept in the operating system's credential store,
and stores an immutable record. Verification checks the signature, re-derives
the statement from the current rows and hashes each subject in the workspace;
only the first two can disagree with the record. See
[ADR-036](adr/036-pulsation-attestation.md) and [attestations](attestation.md).

## Agent exchange

The host is the only router between agents, and it labels what it routes.
Every content item the host did not write reaches a model under one
`> provenance:` line outside its fence: the trust class (`host`, `human`,
`agent_output`, `tool_output` or `repository`), the producer, the unit and
attempt, the approval gates it passed and a digest of the body. The fence is
always longer than any backtick run in the body, so a forged line stays inside
it. One legend in each system prompt says that only host and human items may
instruct. The line reduces the weight of injected text; the snapshot, host
publication and read-only tools remain the controls that bound it.

Domain writes that other surfaces follow also append one item to a durable
exchange log in the same transaction: pulsation transitions and checkpoints,
stage executions and unit attempts, publications, CLI run states, finished
Companion answers, notes and drawings. Forge turns and canvas requests span
several transactions, so they record right after their last commit. Items reference their domain rows and never
copy content; an append with a stale execution fence writes nothing and
aborts the domain write. The UI follows the log by a
cursor: a doorbell checks the log every 250 ms and applies new items in order,
a gap or a lagged broadcast triggers a ranged re-read, and only a cursor too far
behind triggers a full reload. A gap in a terminal run's events re-reads just
the missing range.

A resumable manual CLI run keeps a per-file manifest of its snapshot and, for
small text files, the sanitized content it saw. An explicit session resume
after workspace edits starts a new snapshot, compares it with the parent's
manifest and tells the agent what changed, with sanitized hunks, before its
message; too many changes refuse the resume, and the launch refuses a snapshot
other than the one the notice described. The Companion records the digest of
each repository file it reads and warns, with paths only, when one changed
before a later turn.

When a pulsation ends, the background lane derives a digest of it from its
rows, without a model: intent, approved decisions, criteria, checkpoints,
stages, files, risk and attestation, each section with its provenance line.
The Companion's `search_pulsations` and `read_pulsation` tools search and read
those digests, scoped to the conversation's project.
See [ADR-037](adr/037-agent-exchange.md).

## Agent console

One console shows a CLI run on the Agents page and in a bottom dock that
`Ctrl+J` hides and brings back on every other view. While the run goes on, the
host publishes what the CLI does, not what it says: each tool call as a host
line with its target made relative to the workspace, and an ephemeral pulse, at
most four a second, with the phase, the actions and their counters. A target
outside a closed grammar becomes `withheld`, and the pulse is never stored. The
response text, held and redacted as before, appears when the run completes; a
run that fails midway publishes only its action summaries. Reasoning shows as a
phase and a token count, never text. The dock follows the active agent by
pipeline priority unless the developer pins one, and keeps its mode, height and
agent per project. A finished stage run ends with the files its job published;
each opens in the work panel's Diff tab against the text the publication
replaced, which the host keeps for every publication. See
[ADR-040](adr/040-agent-console.md).

## What waits for the developer

`NeedsYou` in the top bar counts what waits for an answer, in every open
project. [needs_you](../crates/ikore-core/src/orchestration/needs_you.rs)
derives the list from the rows that already hold each wait: questions, reviews,
loops out of rounds, runs without quota, decisions, plans, cards of the
architecture and feature creations that stopped. It stores nothing. The order
is what holds more files and runs first, then what is older; a run marked
silent never enters it, and a project that cannot be read is named instead of
dropped.

The quick card answers an entry where the developer is, with the command that
wait already had, so the first answer wins wherever it is given. What cannot be
taken back asks first, and `Enter` rests on the button that changes nothing. A
review of more than 5 files or 200 lines, or one the host cannot count, opens on
a page over the current screen; closing it puts the screen back as it was, in
the project it was. The line-by-line author comes from `write_history`: the last
writer of a line owns it, and a line nobody touched has no author. An entry
never opens the Companion or the card by itself.

[activity_events](../crates/ikore-core/src/orchestration/activity_events.rs)
reads what happened after a stored cursor, so a restart announces nothing twice.
A completed run is heard; a silent one is not.
[app_sounds](../crates/ikore-core/src/app_sounds.rs) decides which of the three
sounds an event has, and `ikore-voice` plays it, never while a note is being
dictated. One moment makes one sound.

`ComponentTreeV1` is drawn by one renderer,
[component_tree](../crates/ikore-ui/src/component_tree.rs), in the review, the
card and wherever a run publishes one. It has eight components, no action, no
address and no markup: an unknown component is refused by the contract before
the interface sees it, and a tree an agent wrote always says so.

## What ran, as pulses

`Pulsations` shows everything one trigger caused as one pulse. The core reads it
in [pulse_history](../crates/ikore-core/src/orchestration/pulse_history.rs): the
runs of the pipelines and the pulsations of a project in a window of time, with
the turns, the waits, the summaries and the tokens of each agent, and which run
started which. It is a handful of read-only queries, whatever the number of runs,
over records that already exist; nothing is written for the screen.

The interface keeps one model of that history
([history](../crates/ikore-ui/src/pulsations_v4/history.rs)) and asks it about a
moment: who worked, what waited, how high the pulse was. The lanes, the map, the
trace, the inside of a run, its history and the right panel are drawings of the
same answer at the same clock, so they cannot disagree. The replay only moves
that clock: it starts no agent and calls no model. A question of one agent to
another is a run of its own, drawn in purple, and takes no place in the height of
the pulse that asked.

The map keeps the cells of `Pipelines`. The branch filter dims the other branches
and never touches the checkout. What repeats in the last runs of a pipeline is
counted, not asked of a model. The review, the preparation, the artifacts and the
report of a pulsation are the panels the app already had, under the drawing of
its run.

## What the agents did, as logs

`Logs` reads three things, all read-only, in
[logs_reading](../crates/ikore-core/src/orchestration/logs_reading.rs): the runs
of a project in seven days with what the host kept of each, one run whole with
the request the app sent, and its recorded output while it is kept. A run is a
session of a CLI, linked to the step of a pipeline by the node or by its slot,
or a call to a provider that no session ran. What the app itself wrote lands on
the run going at that time. Nothing is written for the screen.

The interface builds blocks and patterns from that reading away from the thread
that draws ([data](../crates/ikore-ui/src/logs_v4/data.rs)). Patterns put like
events together by their words; no model reads them. A long output keeps its
start, its failures and its end, and the panel draws the whole of it as a
virtual list. A replay only moves a cursor: it starts no agent.

## The Sky of a repository

`Observatory` draws the notes of a project as stars in the region of the code
they are about. The core answers in one read-only call
([sky_survey](../crates/ikore-core/src/sky_survey.rs)): every note, Star and
Line, and how much of each folder is charted. The current branch comes from its
index. Another one comes from its own generation while that is about its tip, and
otherwise straight from Git into a folder that goes away, never touching the
checkout; what nobody checked against the code is `unverified`. What each agent
read ([sky_reading](../crates/ikore-core/src/orchestration/sky_reading.rs)) comes
from the answers the host already keeps, so there is no new table.

The project list asks for less: how charted each project is and how many notes
its other branches changed (`sky_standing`, in the same file). The coverage comes
from the generation the index already has, never twice from the same one, and the
notes from a `git diff` over `observatory/`. The screen asks only while the list
is open, when it changes and once a minute.

The regions ([land](../crates/ikore-ui/src/observatory_v4/land.rs)) are a power
diagram over a treemap of the folders, made away from the thread that draws and
kept per developer as a preference, so a new folder never moves the others. The
light and the borders are two pictures; the notes, the Lines and the names are
painted each frame, only the ones that show at that distance. A picture that no
Sky uses any more is given back to the renderer, which never frees one by itself.

"Load the rest" ([charge](../crates/ikore-ui/src/observatory_v4/charge.rs)) shows
what the core decides: the count, the sample, the measure and the layers. It
starts nothing without a click.

The Sky has no outline: its dust, its light and the borders of its regions thin
out from inside the edge to a little past it, so the picture of the light is
larger than the Sky (`AROUND`). What is about the edge has dice of its own, and
never changes the middle.

## The Workspace reading room

`Workspace` reads the files of a project; it writes only when the developer saves
an edit or ticks a task of a page. The core reads in
[workspace_reading](../crates/ikore-core/src/workspace_reading.rs): the list of
files from Git, with the ignored ones marked, or from a walk that leaves the heavy
folders closed; the standing of Git; a file of another branch straight from Git,
without touching the checkout; the history of a file and who wrote each line. A
save compares the revision the developer read, asks the lock of running
executions and checks an Observatory note before writing; otherwise nothing is
written. A tick is the same save, of one letter.

Readers are pure functions of
[ikore-editor](../crates/ikore-editor/src/lib.rs) (pages, Mermaid, code colors and
symbols, data, tables, diffs, archives, Office documents, fonts), and the screen
([workspace_v4](../crates/ikore-ui/src/workspace_v4/mod.rs)) paints them: the tree
is a virtual list, a long source draws only its lines in view, and nothing is
fetched from the network. A Nebula or a Wiki beside the project is read only.
Environment files are masked, never searched and never shown in a diff.

Audio, video and PDF go through [ikore-media](../crates/ikore-media/src/lib.rs),
which calls what Windows already has: the app ships no codec and no renderer, and
a file Windows cannot open becomes a card that says why. Only one sound plays at a
time, and frames are asked for only while a video is in view. Files of up to 64 MiB
are read whole, so an agent or Git can write a file that is open here. A database is
opened as one that cannot change, and its views and virtual tables, which run code
of the file, are left out. Whatever comes from a file has a limit: rows, blocks,
letters of a cell, and parts inside one another
(`office::shallow`), since a parser that recurses would end the app. The screen
looks again every 1.5 s while it is in view, and the rows under the pointer stay
where they are (see below). No model is called from this screen.

## Columns that hold still

A panel shows work that goes on, and a line that comes in above what the
developer looks at would push it away. [steady](../crates/ikore-ui/src/steady.rs)
wraps a scrolled column: `mark` says where a section or a row is, and before the
column is drawn it scrolls by as much as the content moved under the pointer, or
under where the pointer was last. `page` says what the column shows, so another
subject still begins at its top. A new panel or list that changes by itself uses
it; a virtual list tells what changed with `splice`, never `reset`.

## The front page of every project

The app opens on the Home. The core reads it at once for every project that is
not archived, in
[home_reading](../crates/ikore-core/src/orchestration/home_reading.rs): the same
history of runs as `Pulsations`, the files each run left different, the tokens
of each day of the developer and the branch, which is read from the `HEAD` file
so no Git process starts. A project that cannot be read keeps what it had on
screen and never hides the others.

The queue is not a copy: it is the one of "What waits for the developer", with
the same answers and commands as the card, so an answer counts once wherever it
is given. Over the Home, the counter of the header leads to that queue instead
of opening the card.

Everything else is worked out by the interface
([story](../crates/ikore-ui/src/home_v4/story.rs)) from the times the host
recorded: what happened since the developer left, the numbers of the week, the
next run that should stop for them. No model writes any of it. The app keeps one
small preference with when the Home was last seen, what was opened since and
what was answered today. An absence of 30 minutes or more begins a new "since
you left".

Going somewhere is a trip ([trip](../crates/ikore-ui/src/home_v4/trip.rs)): what
was clicked grows into the screen, and `Esc` folds the screen into it again. If
the thing is of another project, that project opens on the way; if it does not
open, the trip is given up and the Home stays.

## The deliveries and the journey of a feature

The Forge opens on the board of the waves. The core reads the project in
[create_feature_reading](../crates/ikore-core/src/pipeline_files/create_feature_reading.rs):
the features and tasks, the runs that worked on them, what was delivered and
every open creation with its conversation, its cards, what each agent did and
what may be chosen for each break. The interface works out the cards
([desk](../crates/ikore-ui/src/forge_v4/desk.rs)) and where a creation stands
([steps](../crates/ikore-ui/src/forge_v4/steps.rs)); it never decides that
something may happen. Each act is a command of the core, which judges it again
([acts](../crates/ikore-ui/src/forge_v4/acts.rs)), and one runs at a time. The
screen goes on from an act only if the developer is still where it began.

[board](../crates/ikore-core/src/feature_forge/board.rs) holds what the
developer does by hand. A full Now lets a feature in and only holds the start of
its work (ADR-016): what already runs has its place, then the order of the board
counts. The proof of a criterion is worked out there too: it is proven once
every task that delivers it is done with evidence, or once a task asked only for
its evidence is. A delivery is closed when every criterion is proven, or with a
reason and the criteria that were missing, counted by the core.

A creation goes through six steps with four agents. The answers to the cards of
a plan are notes: with something to change, Compass writes another version and
the old one can still be read, or used again. Breaking an architecture rule on
purpose has a page of its own: the reach the app counts, a plan that does not
break it, the comparison and the decision. "Break now" skips the two agents and
is always a temporary exception with a date. Nothing reaches Sky before Ready.

Features begun before this journey still open on the pages of the first Forge.

## The Companion across projects

The Companion tab lists the conversations of every project and reads them all,
except the ones the developer leaves out in Settings.
[companion_reach](../crates/ikore-core/src/companion_reach/mod.rs) holds what a
conversation is about (a run, an agent, a checkpoint, a question or an alert),
where each reply was read from and which replies are unread (`V115`).

A question is scoped without a model, in five layers
([scope](../crates/ikore-core/src/companion_reach/scope.rs)): what is attached,
the names it mentions, the open project, a summary of every project, and, when a
name fits two projects, a question back. The turn gets that scope as a sanitized
host notice.

Six tools read runs, their steps, terminal output, changed files, agent setup and
the app's queues and quota. None of them writes. An excluded project is refused,
and a step nobody recorded is answered as not recorded. Every answer keeps links
to what it read. Actions stay with the developer: a shortcut card runs the same
command as the quick card, with the same confirmation.

The Companion has its own model and a reserve, used while the model's account is
over its quota limit; the stored choice of the conversation does not change.

Start with the [design summaries](adr/README.md), [test guide](testing.md) and
[dated validation reports](../quality/README.md). The reports distinguish
implemented behavior, executed checks and remaining work.

## The Notes notebook

`Notes` keeps the developer's loose ideas. The core
([companion_notes](../crates/ikore-core/src/companion_notes/mod.rs)) stores a capture,
with secrets redacted, before the Notes Scribe is asked anything; the Scribe has no tools and
changes only the note it was given. What the screen adds lives beside the notes, in
`companion_note_marks` (new, pinned, archived) and `companion_note_versions` (the version an
adjustment replaced, for Undo), so no existing table changed. Marks do not move a note's
revision, and each command publishes `AppEvent::Notes`.

The screen ([notes_v4](../crates/ikore-ui/src/notes_v4/mod.rs)) reads the newest notes of every
project; the wall is a virtual list of rows of cards, as many columns as the width takes. Commands
asked while another is on its way wait in a queue. "Start a feature" opens the note's project and
the Forge's creation journey with the note's text unsent: the Scribe never creates features.
