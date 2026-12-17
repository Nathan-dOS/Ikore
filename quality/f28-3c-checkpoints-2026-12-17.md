# Feature 28 Sublayer 3C — Durable Pipeline Checkpoints, Line Notes, Reminders and the Visualizer (2026-12-17)

Date: 2026-12-17
Branch: `feat/f28-camada-3-c`
Scope: `I36`, `I37`, `I41`, `I58` (`N11`, `N35`, `N47`, `N48`, `N116`, `N117`, `N121`, `N218`, `N228`).

All evidence comes from the default test suite: no network, keyring, provider or real model.

| Requirement | Test | What it distinguishes |
|---|---|---|
| A checkpoint is written with the delivery and holds what comes after (`N11`, `N35`) | `a_checkpoint_is_written_with_the_delivery_and_holds_what_comes_after` | the successor is not claimable, the generic resume refuses, a repeated command id is a duplicate and a later answer is refused |
| It survives the app dying; the first answer wins (`N117`, `I37`) | `a_pending_checkpoint_survives_the_app_dying_and_the_first_answer_wins` | a second service on the same data sees the same pending checkpoint and held files; two concurrent answers apply exactly once |
| Line notes batch into an adjustment (`N121`, `I41`) | `an_adjustment_sends_only_the_unsent_line_notes_and_the_general_note` | an edited sent note goes back with the new general note, the others are not sent twice; notes become sent in the same transaction that starts the next run |
| Edit and approve hands the developer's result on (`N48`) | `edit_and_approve_hands_the_developer_result_on` | the successor sees only the edited result |
| An agent's question (`N47`) | `an_agent_question_waits_for_the_answer_and_its_next_run_gets_it` | the recommended suggestion first, nothing runs while it waits, the next run gets question and answer |
| Reminders at 30 min and 4 h, never more (`N116`, `I36`) | `reminders_come_at_thirty_minutes_and_four_hours_and_never_again` | injected clock, restart in between, files held and executions waiting counted |
| A silent pipeline and stop (`N227`) | `a_silent_pipeline_records_its_events_silent_and_stop_ends_its_checkpoint` | every event of a silent pipeline is recorded silent |
| The loop pause is a checkpoint (`N218`) | `a_loop_pause_is_a_checkpoint_answered_through_the_loop` | shows the rounds, answered through the loop's three actions |
| The Visualizer never holds a checkpoint and never changes the host's facts (`N228`, `I58`) | `pipeline_visualizer::tests` and the end-to-end `a_checkpoint_waits_for_the_developer_and_its_visualizer_never_holds_it` | a valid tree is kept as agent-written; an invalid one gets one more try with the reason, then is omitted; a tree that changes a host metric or claims host provenance is refused; a late tree is dropped; the one-line summary adds no Visualizer call |

## Review of the 3C diff

A clean-context review reported eleven findings, all fixed before the pull request:

| Finding | Fix and test |
|---|---|
| An execution ended by a checkpoint decision kept its files | V102 trigger `end_pipeline_file_writes` releases them on any end; `an_execution_ended_at_a_checkpoint_gives_its_files_back` |
| The developer's answer or adjustment was lost if the next run was repeated | guidance holds until a run of the agent delivers; `an_answer_reaches_the_agent_even_when_its_next_run_is_repeated` (counter-proof) |
| A question asked during a return round broke the round | the answer's run inherits the round and its guard; a question is never judged by the host's checks; `a_question_asked_during_a_round_keeps_the_round_and_its_guard` |
| The review checkpoint fired before the reviewer passed | it is created after the reviewer's approval; `the_review_checkpoint_comes_after_the_reviewer_approves` (counter-proof) |
| A late click on an old loop checkpoint was applied to the new pause | answered only while pending, after the command-id receipt; `a_late_click_on_an_old_loop_checkpoint_is_refused` |
| A rerun reused a question or an unapproved result | only runs whose checkpoints were approved are reused; `a_rerun_never_reuses_a_question_or_an_unapproved_result` |
| Independent branches paused or not depending on timing | a checkpoint holds only what comes after it, never the whole execution |
| The Visualizer could restate host facts or be steered by the agent's output | metrics and file lists are refused in agent-written trees; the agent's output is fenced as model output; only CLI Visualizers run |
| A failing reminder stopped the Visualizers; a Visualizer of an answered checkpoint stayed queued | reminders log and continue; answering omits a queued Visualizer |
| Silent pipelines and "needs you" | the checkpoint view carries `silent` |
| A repeated command id on an answered checkpoint was refused instead of returning its first outcome | the receipt is checked first |

The concurrent first-answer test does not isolate the in-transaction `state='pending'` condition: the state check before the transaction also stops the second answer. Both stay.

## Limits

- Command approvals (`N100`) remain in-process prompts: a crash interrupts the agent's run, and the command asks again on resume (F28-Q63 in the layer's decisions).
- The pipeline handoff sound event is recorded from Sublayer 3D (call and emit ports).
