# Feature 28 Sublayer 4D5a: Home (2026-12-23)

- **Branch**: `feat/f28-camada-4-d5a`, base `bc22d3f` (the Layer 4 integration with 4D2, PR #100).
- **Policy**: offline, isolated `IKORE_DATA_DIR`, no real model or provider, no edit to `third_party/gpui`, nothing merged into `main`. No migration: the screen reads what the host already records and keeps two small preferences.

## What it delivers

| Part | Behaviour |
|---|---|
| Front page of every project (`N234`) | The app opens here, over all the projects that are not archived; the place it was left at is one of the next steps. A project filter and a search on the top line, no branch menu. |
| Needs you (`R71`, `I97`) | The queue itself, with the first thing open: the same items, answers and commands as the quick card, the five cards of the architecture included. An answered one leaves to the right and the next one opens; a new one never takes the place of the open one. What was answered today stays listed. |
| Project pulse (`R74`) | The last eight hours of each project on one line, waits stacked at the height of their run, one time axis. The tip says what a pulse was; a click opens the run. |
| Since you left (`R75`) | What was delivered, failed, finished and changed since the last real absence (30 minutes), written from what the host recorded. What was opened, here or on another screen, is dimmed. |
| This week | Tokens, runs, failures, a typical pulsation and rework, with a chart of each in the panel. Every day is its own column with its name centred under its bar (`N235`). |
| Panel | Item, Week and System. Nothing of the Learning (`N237`, `F28-C4-D06`). |
| Zoom (`N238`) | What was clicked grows into the screen (560 + 240 ms) and `Esc` or "Back to Home" folds the screen into it (480 ms). A thing of another project opens that project on the way. |
| Nothing waits | It says so, with the next run that should stop for the developer and the next steps. |

The old Home (`home_view.rs`, `home_charts.rs`, `home_stats.rs`) and the activity feed only it showed are gone.

## What the reviews found

**In 4D2**, read again before this delivery: the compact strip put every wait at the top of the line instead of at the height of its run (`R74`). It was rebuilt in `home_v4/strip.rs`.

**In 4D5a**, a clean-context, read-only review returned 19 defects and one list of gaps in the tests. All were confirmed in the code and fixed:

| Defect | Now |
|---|---|
| A project whose folder is gone left the zoom over the window for up to 20 seconds, and the trip went on when that project was opened later. | The trip is given up at once; `Esc` gives it up too. |
| `Ctrl+Enter` held down answered one thing after the other, unread. | One press answers one thing, on every screen, and never a thing that was not open on screen. |
| A run opened on another screen came back as new, and only Pulsations told the Home about it. | It is kept with its moment, from Pulsations, the canvas, Logs and the review. A run looked at before it ended is still new. |
| The last look was only written on the way out: an app closed on the Home counted the whole session as an absence. | It is written every minute and as the app closes. |
| `Ctrl+J` moved the hidden queue under a review and took its keyboard. | The Home has the queue only when nothing covers it. |
| "And 3 more" of several projects opened the project that was open. | It leads to its project, or nowhere when there are several. |
| "Continue where you left off" could point at another project, and was gone after closing on the Home. | It is kept by project. |
| Logs opened another run, because its list is only read on that screen. | The run is chosen when the list comes. |
| The list of projects could start open on the Home. | It starts closed. |
| The strip looked for every run among all of them on each frame, and copied the project three times. | One pass, and the project is shared. |
| Two readings went over the whole ledger of tokens for each project. | They use its index of time. |
| The keyboard was lost after a written answer. | It goes back to the queue. |
| Choosing a project left an invisible question or draft that held the keys. | It is put away; what was written is kept. |
| The tokens of deleted projects were in the week of "every project". | Only those of the projects shown. |
| With more runs than the screen reads, rework was compared with a part of the week before. | It is not compared. |
| Days of tokens were shifted on the week the clocks change. | Each day begins at its own midnight. |
| No search field when the last project did not open. | It is there. |
| "Back to Home" stayed after another project was opened by hand. | It ends. |
| A trip on its way overrode a newer navigation. | The newest one counts. |

**Using the app by mouse and keyboard** found more, all fixed: the keyboard was lost when what was clicked went away with its screen; `Esc` pressed while a run was still opening went out a level instead of back to the Home; a run that went on after an answer was drawn as running since it began; a new project showed empty bands; "New feature", which opens over the page, zoomed as if it led to another screen.

## Evidence

- **Full tier** (`scripts/test-tier.ps1 -Tier full`, `NEXTEST_TEST_THREADS=4`, at `a9660ce`): 4,238 tests, all passed, 34 skipped, 5 flaky that passed on another try and at once in `--profile strict` (two of `git_tool`, `claude_run_past_its_output_ceiling_…`, `canvas_cli_offer_requires_consent_…` and `r12_fifteen_cli_fixtures_…`). Three of them say `ResumeThread returned suspend count 2`: starting a process on a busy machine, away from what changed. The commit after it (`5477675`, what is out of sight) ran the 43 tests of the Home and Clippy, and the CI runs everything on it.
- **Gates**: formatting, crate boundaries, Clippy with `-D warnings`, doctests.
- **Protected backend tests**: the eight files stay as they were.
- **Visual QA**: 120 captures: 15 scenarios, dark and light, normal and reduced motion, 1440x900 and 1280x800, from the release binary, in `target/visual-qa/4D5a/final/`, compared side by side with `Prototipo-v4-Home.html` at the same places.
- **By hand** (Win32 messages to the window of the demonstration): an answer by its digit, `Ctrl+Enter` held down for more than a second (one answer), a written adjustment and the arrows after it, the wheel, the tip of a pulse, the zoom into `Pulsations` and `Esc` back.
- **A real folder with the real core**, no CLI on `PATH`: the app opens on the Home, says that nothing waits and offers the next steps.

## Latency (`ADR-039`)

Release binary at `5477675`, `1440x900`, 120 Hz display, 280 measured frames after 40 of warm-up, two runs each, no build or test running, `scripts/benchmark-ui-latency.ps1`; reports in `target/stage6/4d5a-b-*.json`. The table has the worst value of the two runs, in milliseconds.

| Scenario | P50 | P95 | P99 | Maximum |
|---|---|---|---|---|
| `idle` | 8.34 | 9.02 | 9.45 | 9.75 |
| `home-scale` (12 projects, 16 waits) | 8.36 | 9.58 | 12.81 | 13.88 |
| `pulsations-scale` | 8.32 | 9.02 | 9.25 | 9.71 |
| `shell-single-page` | 8.35 | 8.98 | 9.31 | 10.80 |
| `pipelines-v4-scale` | 8.34 | 8.72 | 9.11 | 9.48 |
| `companion-scale` | 8.34 | 9.56 | 10.16 | 10.22 |

Every run passed the rule: P99 at most 16.67 ms and P95 at most 4 ms over the idle run beside it. The first version (`a9660ce`) passed too, with little room: P95 12.28, P99 15.98 and a slowest frame of 18.68 ms. The whole page was laid out on every frame; now a band under the fold is only its place, and a strip out of the window is not painted, which took about a quarter of the processor time of a frame away.

## Changes to existing tests

The old Home gave way to this one (`N234`, `N235`):

- Removed with what they tested: `home_waiting_list_jumps_to_review_for_a_checkpoint`, `home_activity_lists_recent_events_newest_first`, `home_stacks_its_cards_at_the_minimum_width`, `home_dashboard_shows_the_week_in_numbers_and_charts`, `pulsation_status_transitions_feed_the_activity_list`, `home_stats_tests.rs` and the tests of the feed in `activity.rs`. What they protected is in `the_review_opens_over_the_home_and_folds_back_into_the_queue`, `everything_stays_inside_its_band_at_every_width`, `each_day_of_the_charts_has_its_name_centred_under_its_bar` and `home_v4::tests`.
- `what_waits_is_stacked_on_the_strip_and_a_question_between_agents_is_not` became `what_waits_at_once_never_covers_each_other_on_the_strip` and `a_question_between_agents_is_not_a_run_that_finished`.
- `context_rail_is_absent_on_home_and_present_on_workbench_views` became `context_rail_is_a_card_beside_every_screen`: the Home has a panel now.
- The tests of the quick card and of the branch menu begin on `Observatory`: over the Home there is no card and no branch menu.
- The test of the notes looks at the notices instead of the feed.

## Not in this sublayer

- The Forge and the page of a deliberate break are 4D5b; the "New work" window opened from the Home still has its old look.
- Failures are counted by agent. The prototype counts them by reason, which the host does not record.
- The learning of Feature 14.
- PRs #96 and #98 of `main` are not in the Layer 4 branch yet.
