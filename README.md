<div align="center">

<img src="docs/images/ikore.png" width="112" alt="The Ikore icon: the letters IK and a diamond framed by two brackets">

# Ikore

### It doesn't code for you. It codes with you.

I'm building Ikore as my own workbench:<br>
a native desktop app for making software with AI agents.<br>
I think, plan and decide. The agents write the code.<br>
The app makes sure that what I approved is what really happens.

[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-22D3EE?labelColor=0D1117)](LICENSE)
![Rust 1.98](https://img.shields.io/badge/Rust-1.98-FF9F5A?labelColor=0D1117)
![Interface in GPUI](https://img.shields.io/badge/interface-GPUI-A78BFA?labelColor=0D1117)
![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-73B7FF?labelColor=0D1117)

[The screens](#the-screens) · [Why I'm building it](#why-im-building-it) · [How it works](#how-it-works) · [Documentation](#documentation) · [Contributing](#contributing)

</div>

![A tour of Ikore. In the Forge an idea becomes a plan, in Pipelines the agents work on it, in the Review a run waits for a decision, in Pulsations the run is played back, and in the Observatory a note opens to show the facts tied to the code.](docs/images/tour.gif)

## The screens

Every recording on this page is the app itself, running on its demo project.

### Forge: an idea becomes a plan that I approve

I say what I want in my own words. One agent asks only for what is missing, and
another writes the plan: acceptance criteria that can be tested, and tasks
compared with the architecture rules of the project. No code is written before I
approve it.

![In the Forge I type an idea and pick answers to three questions. The sheet beside the conversation fills with the objective, the scope and the acceptance criteria. Then I accept the criteria and the tasks of the plan.](docs/images/forge.gif)

### Pipelines: agents work where I can see them

A pipeline is a drawing of who does what. Each agent has its own role, model,
files it may write and commands it may run. They hand work to each other, ask
each other questions, and send back what did not pass. The main pipeline comes
with the app, and I choose the model of each agent. Around it I draw my own and
link them.

![The canvas shows every pipeline of the project. I open one, see the agents and the files they hand to each other, rest on an agent to read its model, files, commands and limits, and then open the terminals of every agent that is running.](docs/images/pipelines.gif)

### Review: nothing moves on without me

Whatever waits for me, from any project, is in one queue. In a review I see who
wrote each line, me or an agent, and leave notes on the ones that should change.
Until I answer, the run stays where it is.

![On the Home I open the first item of the queue. The review shows a diff with the author of each line. I write a note on a line and ask for an adjustment. Back on the Home, the next question is already open and I answer it with one click.](docs/images/review.gif)

### Pulsations: every run can be played back

One trigger can start a feature, its implementation, a security review and a
commit. All of that is one pulse. I see the pulses of a week, open one, and play
it back agent by agent. Playing it back calls no model.

![A week of runs drawn as pulses. Resting on one of them lights up everything it caused. I open it as a map of pipelines and play it back while the agents light up in the order they worked.](docs/images/pulsations.gif)

### Observatory: the project remembers

What the project knows is drawn as a sky over its code. A Star is one short fact
tied to a line, so the app can tell when the code moved on and the fact went
stale. Agents start from the Stars they need, not from the whole repository.

![The sky of a project, with one region for each part of the code. I fly into a note and rest on one of its Stars: a sentence, marked as verified, with the file and the line it is about.](docs/images/observatory.gif)

### Logs: when something fails, I know where

Problems are grouped by what they have in common. From a group I go to the run
that failed, its exact output, and the step where the time went.

![A week of problems, in groups. I open a run where several things went wrong and play it back. The terminal writes its lines again while the steps light up on the timeline above it: a compile error, failed tests, a refused command, an overloaded provider, and the fix.](docs/images/logs.gif)

<details>
<summary><b>Companion</b>: I ask about any run, from any screen</summary>
<br>

A chat that reads the runs of every project and links each answer to what it
read. It only reads: every action stays with me.

![I read an answer about an agent that stopped, with links to what it read. I take the conversation with me to the Pipelines screen and click two of its links: one opens the Logs, the other opens the pipeline it talks about. The conversation stays beside me.](docs/images/companion.gif)

</details>

<details>
<summary><b>Workspace</b>: I read the project without leaving the app</summary>
<br>

A reading room for code, documents, images, audio and video, with the author of
each line.

![I open a drawing, a video that plays, a spreadsheet, a PDF and a notebook. Then I open the file an agent is writing: its lines appear one by one, with the name of the agent where it is. At the end, the file shows who wrote each part.](docs/images/workspace.gif)

</details>

<details>
<summary><b>Notes</b>: my loose ideas wait here until one is ready</summary>
<br>

I type an idea, or hold a shortcut and say it from any screen; speech is turned
into text on my own machine. My words are saved first, and then an agent gives
them a title, a summary and tags.

![I type a loose idea and it lands on the wall of notes right away. A moment later it has a title, a summary and tags. I open it, ask for a change, and start a feature from it: the Forge opens with the note as its first words.](docs/images/notes.gif)

</details>

## Why I'm building it

**This is my workbench.** I build Ikore only for my own use. While I work, I
notice what is missing and add it to the app. So it has what I need, which is not
always what other people need. If it can help you too, you're welcome to use it
and to [add what you need](#contributing).

**It's also how I learn.** I use Ikore a lot to learn how to work with LLMs and
agents, hands-on and in real use.

**I don't want my work to depend on the most expensive model.** A handful of
companies control the most capable models, and the price of their plans can go
up at any time. A large part of what I would pay for is reasoning. If I do the
reasoning and hand over small parts that are already specified, a cheap model is
enough, because turning a precise description into code is what these models do
best.

**I want to know what the AI is doing.** The usual way is to hand over a task and
get back more code than anyone can review. I would rather review the plan, the
contract and the evidence, and read the code where it matters.

**I want a plan to be a promise.** An agent can write a beautiful plan in a
Markdown file and then do something else. In Ikore, the plan I approve becomes a
set of limits that the app enforces, and what was not proven is shown as not
proven.

**I want to change the engine without feeling it.** To me, the pipeline is a car,
the project is the road and the model is the engine. A better engine still goes
further. But the process should bring a small model closer to a large one, and a
beginner closer to an experienced developer, without making the trip slower.

## How it works

<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/how-it-works-dark.svg">
  <img src="docs/images/how-it-works-light.svg" width="100%" alt="How Ikore works, in lanes. I describe an idea, approve the plan, approve the contract, review the evidence and accept the result. Between my decisions, agents write the plan, the specification and the contract, the code and the tests, check the integration and update the memory of the project. Under each step the app compares the plan with the rules, turns my approval into limits, refuses writes outside them, runs the checks, points out what has no proof and signs a record.">
</picture>
</p>

A change that goes through the main pipeline is a **pulsation**. It has six
stages: Intake, Specification, Contract, Code, Test and Integrator. It stops for
me after the Specification, the Contract, the Test and the Integrator, and it
only goes on when I answer.

**What the app guarantees, whatever a model says:**

- **Limits.** When I approve the Specification, the app records which files may
  be written, which checks have to run and how much may be spent. A write outside
  that is refused.
- **Checks.** The app runs the checks of the project itself. An agent saying that
  the tests passed is not evidence.
- **Return rounds.** Work that fails a check goes back to its author with only
  the part that failed, a limited number of times. After that it stops and calls
  me.
- **Honesty.** Each limit of an agent says whether the app guarantees it or can
  only ask for it in the prompt.
- **A record.** When a pulsation ends, the app signs what was approved, checked
  and applied, and I can verify it later.

**What it is made of:**

| Part | What it does |
|---|---|
| **Models** | Chosen for each agent. By API: OpenAI, Anthropic, Gemini, DeepSeek, Groq, Mistral, OpenRouter or a local Ollama. By official CLI: Claude Code, Codex, Gemini CLI, OpenCode or Antigravity. |
| **Pipelines** | The ones I draw are YAML files in `.ikore/pipelines`, versioned with the code. They start by hand, on a schedule, on an event or from another pipeline, and they can commit, open a pull request and wait for its checks. |
| **Writes** | The CLIs run with their own write tools off. What an agent writes reaches the repository only through the app, which keeps the author of each line. |
| **Memory** | The Observatory is Markdown in `observatory/`. The app searches it on my machine, by words, by relations and by local embeddings. |
| **Secrets** | Known kinds of secrets are masked before any context reaches a model. API keys stay in the Windows Credential Manager. |
| **The app** | One native Windows process in Rust, with the interface in GPUI, the framework behind the Zed editor. Its state is a SQLite database on my machine. |

## Documentation

| If you want to | Read |
|---|---|
| Understand how it is built | [Architecture](docs/architecture.md) |
| Know why it is built that way | [Design decisions](docs/adr/README.md) |
| See what a signed record holds, and verify one | [Pulsation attestations](docs/attestation.md) |
| Guide the final reviewer with a `REVIEW.md` | [Review policy](docs/review-policy.md) |
| See how the checks run, and what happens when they fail | [Cargo validation](docs/cargo-validation.md) and [guided test recovery](docs/guided-test-recovery.md) |
| Know what is masked, and what is not | [Secret sanitization](docs/secret-sanitization.md) and the [threat model](quality/cli-threat-model.md) |
| Draw the architecture of a project | [Native canvas](docs/native-canvas.md) and [Canvas AI authoring](docs/canvas-ai-authoring.md) |
| Build it, run it and change it | [How to contribute](docs/how-to-contribute.md) and the [testing guide](docs/testing.md) |
| See what was measured and checked | [Validation reports](quality/README.md) |

## Contributing

I build what I need, so I can't cover what everyone needs. What I don't use gets
less of my attention. For example, I don't use API keys for now, so I don't keep
the API providers as up to date as I could.

**That is why the best contribution is something you need yourself.** If you use
Ikore and something is missing or out of date, add it and open a pull request. If
the change is large, open an issue first, so you and I can agree on the design.
Bug fixes, tests and documentation are always welcome too.

[How to contribute](docs/how-to-contribute.md) goes from an idea to a merged pull
request, and shows how to build Ikore and open the demo project of this page.
[CONTRIBUTING.md](CONTRIBUTING.md) has the complete rules, and everyone follows the
[Code of Conduct](CODE_OF_CONDUCT.md). If you find a vulnerability, please tell me
through the [security policy](SECURITY.md), never in a public issue.

## License

Copyright (C) 2026 Nathan de Oliveira dos Santos. Ikore is free software under the
[GNU General Public License](LICENSE), version 3 or later, and comes without any
warranty.

Third-party code keeps its own license: [GPUI](third_party/gpui/LICENSE-APACHE) is
Apache-2.0, the [Lucide icons](crates/ikore-ui/assets/icons/LICENSE-lucide.txt) are
ISC and the [typefaces](crates/ikore-ui/assets/fonts/README.md) are under the SIL
Open Font License.
