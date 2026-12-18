# Feature 28 Sublayer 3D — Schedules, Action Nodes, Linked Pipelines and the Sky Matrix (2026-12-18)

Date: 2026-12-18
Branch: `feat/f28-camada-3-d`
Scope: `I31`, `I45`, `I46`, `I47`, `I60` (`N3`, `N10`, `N46`, `N59`, `N61`–`N64`, `N69`–`N71`, `N111`, `N125`–`N127`, `N226`, `N231`).

All evidence comes from the default test suite: no network, keyring, provider or real model. Git runs for real on temporary repositories with a local bare remote; `gh` and the official CLIs are played by `cli_fixture` on `PATH`.

| Requirement | Test | What it distinguishes |
|---|---|---|
| Schedules: civil time, days, zone, tolerance, one missed line, no burst (`N125`, `I45`) | `pipeline_schedules::tests` | a time the clock skips runs at the first minute after it, a repeated time runs once; a new schedule never fires for the past; after three days closed only the latest occurrence is "missed"; two services ticking at once take an occurrence once; the zone first seen stays, also while the pipeline rests |
| Precheck and restart (`N125`, `I45`) | `f28_pipeline_schedule_e2e` | a failing precheck skips the occurrence with no execution; the next one starts and completes; an occurrence taken before the app closed starts when it opens again, once |
| Commit node never skips a hook and commits only the execution's files (`N46`, `N126`, `I46`) | `a_commit_node_never_skips_a_failing_hook_and_commits_only_the_execution_files` | the pre-commit hook refuses the first draft; the author's correction round says not to skip the hook nor commit; one commit with only the execution's file; another author's staged file stays staged |
| A refused commit waits for everything after the author | `what_came_between_the_author_and_a_refused_commit_runs_again_before_it` | the agent between the author and the commit runs again on the fix before the commit |
| Named inputs of a replacement pipeline (`N59`, `N126`) | `a_pipeline_standing_in_for_the_commit_action_declares_exactly_its_inputs` | missing, unknown and repeated inputs are refused at save |
| Pull request and wait for checks (`N127`, `I47`) | `a_pull_request_node_opens_it_and_the_wait_follows_its_checks_without_a_cli_slot`, `a_failed_check_fails_the_wait_once_every_check_finished`, `a_pull_request_without_checks_passes_after_three_reads`, `a_wait_for_checks_pauses_resumes_and_stops_with_its_execution`, `polling_slows_down_while_nothing_changes_and_backs_off_while_reading_fails` | push to the remote, issue and commits in the body; no slot names the wait; the rate limit keeps the last state with a warning and doubles the wait; "waiting for checks (n of m)"; pending while any check runs, failed once all finished; `gh`'s "no checks reported" error is an empty set; pause, resume and stop land while it waits |
| Call without holding a slot, answer once (`N111`, `I31`) | `three_callers_on_three_slots_never_block_the_pipeline_they_call` | with a project limit of three CLIs, three callers give their slots back and the called pipeline runs; each answered run resumes the caller's session (`--session`) and gets the answer once |
| A call that gets no answer (`N64`) | `a_call_that_gets_no_answer_pauses_the_caller_until_the_developer_calls_again` | the caller pauses with a notification; Resume is refused; calling again completes it |
| Cancel options of a call (`N63`) | `stopping_the_caller_follows_the_cancel_option_of_the_call` | `cancel_together` stops the called execution, `continue` leaves it running |
| Emit, `maxHops` and joins (`N10`, `N62`, `N69`, `N70`) | `a_chain_of_pipelines_stops_at_max_hops`, `a_join_waits_for_every_source_and_calls_the_developer_past_its_deadline` | the fourth pipeline of a chain runs, the fifth never starts; a join starts once with both sources' fields and the host's origin; past its deadline the developer is called |
| Save-time rules | `only_a_cli_that_resumes_its_session_may_call_and_wait`, `pipelines_that_would_start_one_another_in_a_cycle_are_refused`, `an_action_needs_a_predecessor_and_a_commit_never_runs_beside_a_writer`, `a_wait_for_checks_must_follow_a_pull_request_and_links_to_actions_carry_no_artifact`, `adding_an_action_a_call_or_a_constellation_operation_needs_the_developer` | calls only on a CLI that resumes; no cycle of pipelines; actions, calls and Constellation operations widen the approved access |
| Sky matrix and ports (`N226`, `N231`, `I60`) | `sky_matrix::tests`, `every_round_of_an_agent_spends_from_one_sky_balance` | each default role's searches and writes; 3/6/3 starting queries and the Companion's 5; `sky-chart` only ensures; one input at `intake`, one exporter at `integrator` |

Counter-proofs (each test fails with the rule removed): the precheck-free tolerance, the occurrence key and the clock-skip rule (schedules); hooks not run, the commit on the developer's index, no backoff after a failed read, no rerun between the author and the commit (actions); the caller keeping its slot (the three callers wait until the timeout), `maxHops` off by one, `cancel_together` treated as `continue` (calls).

## Review of the 3D diff

A clean-context review reported twenty findings. All with an effect were fixed before the pull request:

| Finding | Fix |
|---|---|
| A refused commit ran again before the author's correction when another node sat between them | every delivered node between the author and the commit runs again (test above, counter-proof) |
| A pulled revision adding an action or a call, or closing a cycle, was activated without confirmation | actions, calls and Constellation operations are part of the approved access; re-judging a revision checks for cycles |
| A wait for checks kept its execution from pausing or ending | pause and stop treat a wait between two reads as idle (test above) |
| A node finishing after a stop changed the stopped execution | the node ends cancelled when its execution is no longer active |
| Processes of runs stopped inside another transaction kept running | the lane cancels the process of every run that is no longer running |
| A call's answer was lost when a retry or a resume gave the agent a new run | the answer and the session follow the agent until one of its runs delivers |
| A commit could take the files of an agent running beside it | a commit node may not run beside an agent that writes |
| A message from another pipeline read as the developer's instruction | it reads as another agent's output, and so does a call's answer |
| Resume got around a call that got no answer | Resume is refused until the call is settled |
| `gh` reports a pull request without checks as an error | read as an empty set (unit test and the fixture's real message) |
| A restart interrupted long waits | a wait for checks goes on across a restart, its next read due at once |
| A schedule forgot its zone while its pipeline rested | the schedule rests instead of being removed |
| Closing the app waited on prechecks | the lane drops them at shutdown; the occurrence is handed back at the next start |
| A restart re-ran the precheck of an occurrence that already started | an existing execution is recorded as started first |
| Commit and pull request on a branch the project moved to | refused when the project is not on the execution's branch |
| No cap on calls; a stopped caller's call recorded as completed | five calls per agent per execution; the run ends cancelled |
| Action inputs from superseded runs; action nodes with no predecessor | only the latest delivered runs hand on; an action needs a predecessor |

Kept as they are: existing repository files with an `app_action: commit` or `pull_request` trigger now need the named inputs, which is what `N126` asks; no such file exists outside this layer. Git and `gh` calls of action nodes are not cut at shutdown; each has a 60-second limit.

## A harness problem found on the way

`composition_review::a_cli_integrator_reads_host_selected_context_only` took about 58 s on a developer machine and failed under the full run's load. Its harness put only `claude` on `PATH`, so the host's probes found the other CLIs installed on the machine. With every CLI name shadowed by the fixture it takes about 10 s. On CI, with no CLI installed, the problem did not show.

The lane's per-turn work (action claims, join deadlines, checkpoint reminders, Visualizer claims) now reads first and takes the write lock only when there is something to do.
