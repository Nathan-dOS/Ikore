# Ikore

A native Windows desktop application for AI-assisted development in which the
developer does the reasoning and AI models do the writing. Every change runs
through a six-stage pipeline with human checkpoints, and a Rust host enforces
the plan that was approved.

[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)
![Rust 1.98](https://img.shields.io/badge/rust-1.98-orange)
![Platform: Windows x64](https://img.shields.io/badge/platform-Windows%20x64-lightgrey)
![Status: pre-release](https://img.shields.io/badge/status-pre--release-yellow)

![A tour of Ikore: Home, Feature Forge, a pulsation, a review checkpoint, logs, the vault graph and the architecture canvas](docs/images/ikore-tour.gif)

<sub>A tour of Ikore with the bundled demo data. At a checkpoint, the brief is
derived by the host from validated records, and nothing moves to the next
stage until the developer approves, requests a revision or rejects. Each
screen is described under [Screenshots](#screenshots).</sub>

## Why

**Independence from expensive models.** A handful of companies control the
most capable AI models, and the price of their plans can rise at any time.
Ikore is built so that the work does not depend on the most
expensive, highest-reasoning models. The developer does the reasoning:
thinking, planning and deciding. The agents do what language models are best
at, which is turning a precise specification into text and code. Small,
inexpensive models are enough for that, and the prompts and stage boundaries
are designed for them.

**The developer stays in the loop.** With most agents today, you hand over a
task and get back a large volume of code that nobody can review properly,
sometimes with a plan in a Markdown file that describes work the agent never
did. Ikore changes that architecture. Every change runs as a **pulsation**: a
fixed pipeline of six stages (Intake, Specification, Contract, Code, Test and
Integrator) carried out by agents through LLM APIs or the official coding
CLIs. At each checkpoint the developer reviews contracts, acceptance criteria
and evidence, rather than every line of code, and decides what happens next.

**The host guarantees the plan.** The Rust host, not the model, owns the state
transitions, the file writes, the checks and the evidence. An approved
specification becomes an execution mandate: later stages may write only what
it allows, and the checks it requires must run. A plan is not just text an
agent wrote; the host enforces it and records the proof.

**Less context, fewer tokens.** Project knowledge lives in the **Sky
Observatory**: Markdown Constellations of short Stars with stable IDs and code
coordinates. Every stage and granted agent step receives the active feature's
initial Star package at no budget cost, regardless of transport. Supported
executors can query the rest through budgeted host search (lexical, local
vector and relation-based) instead of scanning the whole repository. When code
changes, affected Stars become `stale` without calling a model, and Sky emits
a `docs_stale` event that a user pipeline can listen to.

## The name

*Ikore* (pronounced "EYE-core") joins two words. *Ichor* is the golden fluid
that, in Greek myth, ran through the single vein of Talos, the bronze automaton
built by Hephaestus, god of the forge: it is what gave the machine its pulse.
*Core* is the heart of a processor, and it echoes *cor*, Latin for heart. The
project is built around that pulse: every change runs as a pulsation, and the
icon is two hearts.

The myth also sets the roles. Hephaestus is the maker and Talos is his
machine. In Ikore the developer thinks and decides, and the agents are the
machine that does the heavy work, kept in rhythm by the host.

Ikore was called Hard Vibe Code until November 2026. Environment
variables use the `IKORE_` prefix (such as `IKORE_DATA_DIR`, with legacy
`HVC_` fallbacks for compatibility). Data, settings and stored credentials
from Hard Vibe Code builds move to the new names automatically on the first start.

## How it works

```mermaid
flowchart TB
    subgraph P[Pulsation]
      direction LR
      I[Intake] --> S[Specification] --> C[Contract] --> Co[Code] --> T[Test] --> In[Integrator]
    end
    Dev([Developer]) --> Forge["Feature Forge<br/>scope and tasks"]
    Forge --> P
    P <--> H{{"Human checkpoints<br/>approve, revise, reject"}}
    P --> R["Agent runtime<br/>LLM APIs and coding CLIs"]
    P --> Ctx["Project context<br/>Sky Observatory<br/>Stars and search"]
    P --> DB[("Local SQLite<br/>events, usage, evidence")]
    DB --> Rep["Pulsation report<br/>and signed attestation"]
```

- **Feature Forge.** An idea becomes approved scope and backlog tasks through
  a conversation with a feature agent. Approval creates tasks; it never starts
  execution by itself.
- **Pulsations.** A pulsation freezes the selected task revisions and their
  approved context, then runs them through the six stages. Stage work is split
  into bounded units under a frozen plan, and a worker result never advances
  the pipeline on its own.
- **Human checkpoints.** Specification, Contract, Test and Integrator stop for
  review. The Review Brief summarizes criteria, host checks, files, risk and
  four trust layers (identity, scope, guardrails and intent). Supported stage
  failures park for Retry, a revision to a permitted stage or Abort.
- **Host-owned evidence.** Approving a Specification issues an execution
  mandate, an append-only and hash-chained record of what the later stages may
  write and which checks must run. Writes outside it are refused. When a
  pulsation ends, the host signs an in-toto statement in a DSSE envelope with
  an Ed25519 key kept in the operating system's credential store.
- **Agent runtime.** Each pipeline role runs through an API provider (OpenAI,
  Anthropic, Gemini, DeepSeek, Groq, Mistral, OpenRouter or a local Ollama) or
  an official CLI (Codex, Claude Code, Gemini CLI, OpenCode, Antigravity or a
  custom adapter). CLI processes run with argument arrays, reduced
  environments, deadlines, bounded output, cancellation and secret redaction.
- **Project context through the Sky Observatory.** Curated knowledge is stored
  as Markdown Constellations containing atomic Stars with stable IDs and code
  coordinates under `observatory/`. The host serves budgeted Sky search tools
  (lexical, relation-based and local embeddings through Ollama pinned to
  `nomic-embed-text:137m-v1.5-fp16`, used exclusively by Sky) and degrades to
  lexical search if Ollama is unavailable. Every pulsation stage and granted
  `agent` step receives the free initial feature package on any transport,
  alongside Tree-sitter analysis and bounded repository reads.
- **Star staleness and decision checks.** The host validates Star coordinates
  locally against the current code, with no model involved. When a tracked
  symbol or block changes, only the affected Stars transition to `stale` and
  Sky emits a `docs_stale` domain event that a custom pipeline can subscribe
  to. In Feature Forge triage, the host checks proposed features against
  `PROJECT_AGENT.md` and the active Sky decisions. Existing repositories keep
  their Markdown files untouched on disk.
- **Companion.** A chat dock that knows the project's pulsations and pending
  decisions, notes captured by text or by local voice dictation (Whisper or
  Nemotron on the CPU), and a native architecture canvas.
- **Local first.** One native Rust process built on
  [GPUI](https://crates.io/crates/gpui), the UI framework from the Zed
  editor. State lives in a local SQLite database and credentials in the
  operating system keyring.

## Screenshots

The tour at the top of this page shows these screens in order. All of them use
the demo data described in [Try it with demo data](#try-it-with-demo-data);
each name links to the full-size image.

1. [**Home.**](docs/images/home-dashboard.png) The active pulsation, what is
   waiting on you, the runtime state and token usage.
2. [**Feature Forge.**](docs/images/forge-backlog.png) Backlog tasks with
   their acceptance criteria, and the panel that composes selected tasks into
   a pulsation.
3. [**Pulsation overview.**](docs/images/pulsation-overview.png) The six
   stages, the trust layers derived by the host and the pulsation report,
   available from the Integrator checkpoint.
4. [**Review checkpoint.**](docs/images/review-checkpoint.png) A pulsation
   paused at its Test checkpoint: criteria, the required check that ran, the
   new test file and four trust layers, with Approve, Request revision and
   Reject.
5. [**Logs.**](docs/images/observability-logs.png) Every agent run with its
   model, duration, tokens and structured output.
6. [**Vault.**](docs/images/vault-graph.png) The workspace Markdown tree with
   wikilinks, rename support, Companion notes and the Sky Observatory section.
7. [**Canvas.**](docs/images/architecture-canvas.png) Native architecture
   drawings, saved with the project as JSON and SVG.

## Status

- **Platform:** Windows 10 and 11, x64. The UI uses GPUI's Windows backend.
  The headless crates also build and test on Linux and macOS, with known gaps.
- **Maturity:** pre-release (0.1.0).
- **Distribution:** source only. There are no binary releases or installers
  yet; build from source. The current policy is recorded in
  [`quality/distribution-policy.json`](quality/distribution-policy.json).

## Getting started

### Requirements

- Windows 10 or 11, x64.
- [rustup](https://rustup.rs). `rust-toolchain.toml` pins Rust 1.98.0 with
  Clippy and rustfmt, and rustup installs it on the first `cargo` call.
- Visual Studio Build Tools 2022 with the "Desktop development with C++"
  workload and a recent Windows SDK.
- Optional: [Ollama](https://ollama.com) for local embeddings, and any of the
  supported coding CLIs, installed and signed in.

### Build and run

```powershell
git clone https://github.com/Nathan-dOS/Ikore.git
cd Ikore

# Keep development data apart from your real profile.
$env:IKORE_DATA_DIR = "$PWD\target\dev-data"
cargo run --locked -p ikore-app
```

Without `IKORE_DATA_DIR`, data is stored in
`%APPDATA%\com.ikore.desktop\`. API keys are entered in Settings and
stored in the Windows Credential Manager; Ikore does not read them from `.env`
files.

For an optimized build, `cargo build --locked --release -p ikore-app` produces
`target\release\ikore.exe`, and
`powershell -ExecutionPolicy Bypass -File scripts/smoke-windows.ps1` runs the
Windows smoke test.

### Try it with demo data

The repository includes deterministic fixtures that run the pipeline against
a scripted local provider. They let you explore a paused pulsation without API
keys or internet access:

```powershell
cargo build --locked -p ikore-test-support --bin check_fixture
cargo run --locked -p ikore-test-support --example review_brief_fixture -- target\demo-review --stage test --visualizer

# Use the IKORE_DATA_DIR value that the fixture prints.
$env:IKORE_DATA_DIR = "<printed data directory>"
cargo run --locked -p ikore-app
```

The fixture refuses to reuse a directory, so pass a new one each time.
`--stage` also accepts `contract`, `integrator`, `failure`, `scope` and
`done`; without it, the pulsation stops at the Specification checkpoint. The
canvas example runs on its own with
`cargo run --locked -p ikore-ui --example canvas_preview`.

## Repository layout

| Path | Contents |
|---|---|
| `crates/ikore-app` | Entry point and composition root; builds `ikore.exe` |
| `crates/ikore-ui` | Native GPUI views, review controls and design system |
| `crates/ikore-core` | Domain, SQLite migrations, workspace, provider routing and orchestration, with no GPUI dependency |
| `crates/ikore-terminal` | CLI runtime: adapters, discovery, process isolation and the plan-usage meter |
| `crates/ikore-contracts` | Shared execution, stage, timeout, usage and redaction types |
| `crates/ikore-editor` | Rope text model, selection, undo, diff, Markdown and Tree-sitter |
| `crates/ikore-voice` | Local dictation: pinned speech runtimes, microphone capture and push-to-talk |
| `crates/ikore-media` | Audio, video and PDF in the Workspace, by the player, decoders and renderer Windows already has |
| `crates/ikore-test-support` | Isolated harnesses, test doubles and the demo fixtures |
| `third_party/gpui` | Vendored GPUI 0.2.2 and its [patch ledger](third_party/gpui/IKORE-PATCHES.md) |
| `docs/` | Architecture, testing guide and design summaries |
| `quality/` | Dated validation reports and the distribution policy |
| `parity/` | Traceability from the retired Tauri frontend tests to their Rust equivalents |
| `scripts/` | Quality gate, smoke test, supply-chain audits and boundary checks |

Built with Rust 1.98 (edition 2024), GPUI 0.2.2, Tokio, SQLite through
rusqlite with refinery migrations, ropey, Tree-sitter, pulldown-cmark, reqwest
with rustls, notify and keyring.

## Development

Run these before opening a pull request:

```powershell
./scripts/test-tier.ps1               # fast: fmt, Clippy and the tests of the crates you changed
./scripts/test-tier.ps1 -Tier full    # every test, before a pull request
```

The tiers use [cargo-nextest](https://nexte.st) (installation, filters and
timings in the [testing guide](docs/testing.md#test-environment); agent
instructions in [AGENTS.md](AGENTS.md)). `cargo nt` runs the whole workspace
under nextest. The older libtest aliases in `.cargo/config.toml` still work.
They keep the lockfile (`--locked`) and run at most two tests at a time per
binary:

| Command | Scope |
|---|---|
| `cargo test-ui` | UI |
| `cargo test-editor` | Editor and the UI that uses it |
| `cargo test-core` | Contracts, terminal, voice and core |
| `cargo test-support` | Harnesses, integration tests and the UI that uses them |
| `cargo test-all` | The whole workspace, including integration tests and doctests |
| `cargo test-headless` | Crates without GPUI; the Linux Docker harness runs this one |

`scripts/gate-stage7.ps1` is the full quality gate: formatting, Clippy,
workspace tests, a release build, the Windows smoke test and the license,
source and advisory audits.
On GitHub Actions, every pull request runs formatting, strict Clippy, the
complete Windows suite, a release build and smoke, Sky contracts, Linux
headless Docker, and dependency audits in parallel. The merge check is
**CI Required**. The [testing guide](docs/testing.md#continuous-integration)
lists the jobs, reports, and local commands.

To check a voice dictation install without a microphone:

```powershell
cargo run --locked -p ikore-voice --example voice_probe -- "$env:LOCALAPPDATA\com.ikore.desktop\voice" whisper-large-v3-turbo
# Append a mono, 16-bit, 16 kHz WAV path to transcribe it. Use `nemotron` for the other backend.
```

## Documentation

- [Architecture](docs/architecture.md)
- [Testing guide](docs/testing.md)
- [Design decisions](docs/adr/README.md), summarized from the architecture records
- [Pulsation attestations](docs/attestation.md)
- [Review policy and the Integrator's inputs](docs/review-policy.md)
- [Secret sanitization](docs/secret-sanitization.md)
- [Cargo candidate validation](docs/cargo-validation.md)
- [Native architecture canvas](docs/native-canvas.md) and [Canvas AI authoring](docs/canvas-ai-authoring.md)
- [Validation reports](quality/README.md), dated records of what was checked and what remains open

## Performance

When the earlier Tauri frontend was retired, a short comparison measured the
time to a visible window with SQLite ready: a P50 of 247.5 ms for the native
GPUI build against 528.7 ms for Tauri, 53.2% less. Idle memory had a P50 of
140.4 MiB against 361.3 MiB, 61.1% less. These numbers describe one machine
and the methodology recorded in the [Stage 7 report](quality/stage7-report.md);
they are not general guarantees.

## Contributing

Bug fixes, tests, documentation, new CLI adapters and Linux or macOS
portability of the headless crates are welcome.

- [How to contribute, step by step](docs/how-to-contribute.md): the path from
  an idea to a merged pull request, with a diagram.
- [CONTRIBUTING.md](CONTRIBUTING.md): the complete rules. AI-assisted
  contributions are welcome under the human-in-the-loop rules described there.
- [Code of Conduct](CODE_OF_CONDUCT.md): how we treat each other.
- [SECURITY.md](SECURITY.md): report vulnerabilities privately, never in a
  public issue.

## License

Copyright (C) 2026 Nathan de Oliveira dos Santos

Ikore is free software: you can redistribute it and/or modify it
under the terms of the GNU General Public License as published by the Free
Software Foundation, either version 3 of the License, or (at your option) any
later version. It is distributed in the hope that it will be useful, but
WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
FITNESS FOR A PARTICULAR PURPOSE. See [LICENSE](LICENSE) for the full text.

Third-party code keeps its own license: the vendored GPUI in
[`third_party/gpui`](third_party/gpui/LICENSE-APACHE) is Apache-2.0, the
[Lucide icons](crates/ikore-ui/assets/icons/LICENSE-lucide.txt) are ISC, and the
[embedded typefaces](crates/ikore-ui/assets/fonts/README.md) are under the SIL Open Font License.
