# Feature 28 Sublayer 4E: the Companion and Settings (2026-12-23)

- **Branch**: `feat/f28-camada-4-e`, base `361c021` (the Layer 4 integration with 4C, PR #95).
- **Policy**: offline, isolated `IKORE_DATA_DIR`, no real model or provider, no edit to `third_party/gpui`, nothing merged into `main`. One SQLite migration, `V115__companion_reach.sql`, additive.

## What it delivers

| Part | Behaviour |
|---|---|
| Reach (`I48`, `N128`, `N130`, `N137`) | Read-only tools over the runs of every project: list, timeline, terminal output by page, artifacts, diffs, agent settings, queues, quota, alerts and the Sky. A search goes in layers: what is attached, the names the app knows, the open project, the summaries of all projects, and then a question. |
| Honesty (`N132`) | Every claim about a run carries the link to where it was read. A step the history does not have answers `not_recorded`. |
| Secrets (`N135`, `N139`) | A whole text is cleaned before it is paged, so no key is left across two pages; files that hold secrets show no diff. Credentials and other conversations are never read. What goes to a provider is said once. |
| Model and scope (`N136`, `N141`, `I50`) | The Companion has its own model and reserve; with the quota of its account over, a turn answers from the reserve and the line under the field says so. Excluded projects are never read. |
| Shortcuts (`I49`, `N129`, `N134`) | A conversation carries the buttons of what waits, with the same confirmation, and `Resolved at HH:MM by you` afterwards. `Ask Companion` goes back to today's conversation about the same run or agent, and the run links to it. |
| Tab and floating chat (`N241`–`N243`) | The tab lists the conversations of every project, with filters, search and a reading column. The floating chat is one sheet with up to four bubbles and a second window; it never opens by itself. |
| Settings (`S13`) | This computer (sleep, disk, cleanup, history), runtime and accounts (quota limit, extra CLI accounts), permissions and external MCP servers, the Companion, and the full list of shortcuts. |
| Latency rule (`F28-C4-4A-1`) | P99 at most 16.67 ms and P95 at most 4 ms above an idle run of the same session, in `scripts/lib/latency-verdict.ps1`, tested in CI. |

## What the review found

A clean-context, read-only review of the diff returned 9 findings. All were confirmed in the code and fixed, each with a test:

| Defect | Now |
|---|---|
| A secret split across two pages of terminal output was not removed, and a diff of a `.env` file was shown. | The whole text is cleaned before paging; sensitive files are withheld. |
| Switching project erased a saved draft. | Drafts stay with their conversation. |
| The tab could type into the composer of another project's conversation. | Each conversation has its own; while it loads, the column says so. |
| A project could not be deleted while a conversation cited another. | The rows name their source project and go with it. |
| History cleanup removed runs the Forge still used. | Runs that are referenced stay. |
| Composed pulsations made the cleanup fail. | Their acceptances go with them. |
| Conversations kept from another project stayed busy after a switch. | Their pending work finishes. |
| Cleanup fields of one project were saved on another. | The page forgets them when the project changes. |
| An armed confirmation survived reopening Settings. | It is reset. |

Using the app by mouse and keyboard and reading the captures found more, all fixed: the window-wide focus layer took the focus of the screen under the Companion; the stop button disappeared while the next message was typed; the reading column did not grow with its text; a box of colour fringed the cards with a coloured edge; the line under the field broke its last mark alone; with the panel closed, the minimized bar covered the zoom of the canvas (`the_minimized_bar_leaves_the_zoom_of_the_canvas_in_reach`); the confirmation of a shortcut opened below the field, out of view (now the column goes to it, checked by `a_shortcut_asks_for_the_same_confirmation_as_the_card`); a bubble pulled out into its own window opened with the end of the conversation hidden (`a_window_pulled_out_opens_at_the_end`); the floating window did not follow the sheet (`F28-C4-4B-4e`).

## Evidence

- **Full tier** (`scripts/test-tier.ps1 -Tier full`, `NEXTEST_TEST_THREADS=4`, `target/test-tier/20261223-095526-full.json`): 4,144 tests, 4,143 passed, 34 skipped, 4 flaky that passed on the second try. The one failure was a test written during the run that did not load the demonstration; fixed, and every interface test then passed (2 skipped). A core test for the reserve was added after the run and passes. Later, the quota attachment gained the time it goes on (`I50`); the interface tests passed again (781 at the last commit), and the CI of the pull request runs everything.
- **Flaky under load**: the four (`a_silent_cli_expires_normally_…`, `companion_cli_uses_existing_cli_auth_…`, `gemini_above_the_validated_ceiling_…`, `a_cli_that_fails_validation_…`) passed together under `--profile strict`. In a first strict run the Gemini one failed once; alone it passed three times in a row. None touches what changed.
- **Gates**: formatting, crate boundaries, Clippy with `-D warnings`, doctests, `scripts/tests/latency-verdict-tests.ps1`.
- **Read-only proof**: `no_tool_changes_the_database_or_a_file` compares every table and file before and after each tool.
- **Journey 7 of `N170`**: `the_companion_says_what_an_agent_is_doing_and_links_where_it_read_it` runs a turn with the test CLI, which calls `inspect_run` and answers with the link.
- **Protected backend tests**: the eight files stay as they were.
- **Visual QA**: 112 captures: 14 scenarios, dark and light, normal and reduced motion, 1440x900 and 1280x800, from the release binary at `0ed4f08`, in `target/visual-qa/4E/final/`. The three changes after them (the corner above the canvas zoom, a shortcut's question brought into view, a pulled-out window opened at its end) were checked on the app by hand and by tests.

## Latency (`ADR-039`)

Release binary at `0ed4f08`, `1440x900`, 120 Hz display, 120 measured frames after 40 of warm-up, two runs each, no build or test running, `benchmark-ui-latency.ps1 -EnforceThresholds`; reports in `target/stage6/4e/`. The table has the worst value of the two runs, in milliseconds.

| Scenario | P50 | P95 | P99 | Maximum |
|---|---|---|---|---|
| `idle` | 8.36 | 9.09 | 10.28 | 10.92 |
| `companion-scale` (12 projects, 118 conversations) | 8.35 | 9.06 | 9.40 | 9.54 |
| `dock-three-streams` | 8.34 | 9.00 | 9.39 | 9.40 |
| `shell-single-page` | 8.39 | 10.15 | 11.38 | 11.44 |
| `pipelines-v4-scale` | 8.34 | 9.94 | 12.82 | 15.05 |
| `review-large-diff` | 9.04 | 11.72 | 14.02 | 15.50 |

Every run passed: no frame took more than 16.67 ms, and the widest margin over idle (`P95` 9.09) is 2.63 ms.

## Changes to existing tests

- `chat_service`: the list of allowed canvas-authoring tools gains the six read-only tools of the reach.
- `chat`: `branching_searching_and_marking_go_through_the_store` became `branching_and_marking_go_through_the_store`; the search by project gave way to the search of every conversation.
- `companion_dock`: the floating chat is one window with bubbles. `native_dock_windows_fit_small_and_large_viewports` became `one_floating_window_fits_small_and_large_viewports`, `history_reopens_only_minimized_or_overflow_topics` became `the_corner_bar_brings_the_minimized_chat_back`, `the_full_chat_owns_its_composer_geometry_and_expand_minimizes_its_topic` became `a_floating_conversation_keeps_its_composer_until_it_opens_in_the_tab`; the tests of dock capacity and overflow were removed; the closed-launcher test was rewritten; the focus and shortcut tests use what the window shows.
- `layout_tests.rs`: the list actions are pin, take with me and archive (delete is in the panel); the rail sits to the right of the column; the effort is in a menu; a conversation opens at its newest message, so the two rail tests go back to the top first.
- "Nova conversa" is now `New conversation`.

## Not in this sublayer

- Semantic routing, work in several projects at once and Sky federation.
- Arrival from Home uses the zoom of 4A; its entry points come with 4D5a.
- `gate-speed.ps1` still judges P95 against 8.33 ms.
- PR #96 of `main` (test temporary folders) is not yet in this branch.
