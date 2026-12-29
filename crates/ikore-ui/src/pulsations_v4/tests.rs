#![allow(
    clippy::unwrap_used,
    reason = "The tests build their own history and fail at once when it is wrong"
)]

use ikore_core::persistence_service::{
    AgentHistory, AgentTurn, AgentWait, PulseHistory, RunHistory, RunLinkKind, RunOrigin,
    SessionStatus, TurnEnd, WaitFor,
};

use super::history::Cell;
use super::history::*;
use super::replay::Replay;
use super::stage::Go;
use super::timeline::{Preset, Span, day_name, day_start, next_day, ticks};
use super::*;

const NOON: Ms = 1_797_681_600_000;

fn at(minute: i64) -> Ms {
    NOON + minute * MINUTE
}

fn turn(from: i64, to: Option<i64>, end: TurnEnd) -> AgentTurn {
    AgentTurn {
        start_ms: at(from),
        end_ms: to.map(at),
        end,
    }
}

fn wait(from: i64, to: Option<i64>, wait: WaitFor) -> AgentWait {
    AgentWait {
        start_ms: at(from),
        end_ms: to.map(at),
        wait,
    }
}

fn agent(id: &str, turns: Vec<AgentTurn>, waits: Vec<AgentWait>) -> AgentHistory {
    AgentHistory {
        agent_id: id.into(),
        name: readable(id),
        turns,
        waits,
        ..Default::default()
    }
}

fn readable(id: &str) -> String {
    let mut letters = id.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().collect::<String>() + letters.as_str())
        .unwrap_or_default()
}

fn run(
    id: &str,
    pipeline: &str,
    from: i64,
    to: Option<i64>,
    agents: Vec<AgentHistory>,
) -> RunHistory {
    RunHistory {
        id: id.into(),
        number: 1,
        pipeline_id: pipeline.into(),
        pipeline_name: readable(pipeline),
        branch: Some("main".into()),
        status: if to.is_some() {
            SessionStatus::Completed
        } else {
            SessionStatus::Running
        },
        trigger_kind: "manual".into(),
        background: false,
        title: None,
        error: None,
        start_ms: at(from),
        end_ms: to.map(at),
        roster: agents.iter().map(|agent| agent.agent_id.clone()).collect(),
        agents,
        origin: None,
    }
}

fn started_by(mut child: RunHistory, parent: &str, kind: RunLinkKind, fired: i64) -> RunHistory {
    child.origin = Some(RunOrigin {
        run_id: parent.into(),
        agent_id: None,
        kind,
        fired_ms: at(fired),
        returned_ms: None,
    });
    child
}

fn join(runs: Vec<RunHistory>) -> Pulses {
    let history = PulseHistory {
        runs,
        truncated: false,
    };
    Pulses::new(history, Vec::new())
}

/// Two agents in line, a review that waited five minutes, and the pipeline it started.
fn chain() -> Pulses {
    join(vec![
        run(
            "root",
            "build",
            0,
            Some(20),
            vec![
                agent("writer", vec![turn(0, Some(8), TurnEnd::Done)], vec![]),
                agent(
                    "reviewer",
                    vec![turn(8, Some(12), TurnEnd::Done)],
                    vec![wait(12, Some(17), WaitFor::Review)],
                ),
            ],
        ),
        started_by(
            run(
                "child",
                "commit",
                20,
                Some(23),
                vec![agent(
                    "message",
                    vec![turn(20, Some(23), TurnEnd::Done)],
                    vec![],
                )],
            ),
            "root",
            RunLinkKind::Emit,
            20,
        ),
    ])
}

// ------------------------------------------------------------------ the replay (N202, R27)

#[test]
fn any_moment_of_a_pulse_is_rebuilt_the_same_way() {
    let pulses = chain();
    let state = |run: &str, minute: i64| {
        let run = &pulses.runs[pulses.run_by_id(run).unwrap()];
        run.state_at(at(minute))
    };
    let agent = |id: &str, minute: i64| agent_at(pulses.runs[0].agent(id).unwrap(), at(minute));
    assert_eq!(state("root", -1), State::Idle);
    assert_eq!(
        (state("root", 4), agent("writer", 4)),
        (State::Running, State::Running)
    );
    assert_eq!(agent("reviewer", 4), State::Idle);
    assert_eq!(agent("writer", 9), State::Done);
    // At its checkpoint the run needs the developer, and after it the run goes on.
    assert_eq!(
        (state("root", 14), agent("reviewer", 14)),
        (State::NeedsYou, State::NeedsYou)
    );
    assert_eq!(
        (state("root", 18), agent("reviewer", 18)),
        (State::Running, State::Done)
    );
    assert_eq!(
        (state("root", 20), state("child", 20)),
        (State::Done, State::Running)
    );
    // Asked again, in any order, the answer is the same: nothing was run to know it.
    for minute in [14, 4, 18, 14, -1, 4] {
        assert_eq!(state("root", minute), state("root", minute));
    }
    assert_eq!(pulses.pulses.len(), 1);
    assert_eq!(pulses.pulses[0].runs.len(), 2);
}

#[test]
fn a_run_with_an_open_question_shows_who_waits_without_a_place() {
    let pulses = join(vec![run(
        "root",
        "build",
        0,
        None,
        vec![agent(
            "writer",
            vec![turn(0, Some(4), TurnEnd::Done)],
            vec![wait(4, None, WaitFor::Call)],
        )],
    )]);
    let run = &pulses.runs[0];
    assert_eq!(run.state_at(at(6)), State::Asking);
    // Waiting for an answer is not work: its time does not count as worked.
    assert_eq!(worked(run.agent("writer").unwrap(), at(9)), 4 * MINUTE);
    assert_eq!(
        pulses.lines_at(&pulses.pulses[0], at(6))[0].1,
        "Writer waits for an answer"
    );
}

#[test]
fn a_run_between_two_agents_goes_on_and_one_without_any_waits_in_the_queue() {
    let pulses = join(vec![run(
        "root",
        "build",
        0,
        Some(20),
        vec![
            agent("writer", vec![turn(5, Some(8), TurnEnd::Done)], vec![]),
            agent("reviewer", vec![turn(10, Some(12), TurnEnd::Done)], vec![]),
        ],
    )]);
    assert_eq!(pulses.runs[0].state_at(at(2)), State::Queued);
    assert_eq!(pulses.runs[0].state_at(at(9)), State::Running);
    let story = pulses.story(0);
    assert_eq!(story[1].kind, MomentKind::Queued);
    assert_eq!(story[2].text, "Left the queue");
}

#[test]
fn the_clock_plays_a_whole_pulse_and_never_leaves_it() {
    let pulses = chain();
    let pulse = &pulses.pulses[0];
    let now = at(600);
    let mut replay = Replay::default();
    replay.open(pulse);
    assert_eq!(
        replay.at(now),
        at(23),
        "a pulse that ended opens at its end"
    );
    replay.toggle(pulse, now);
    assert_eq!(replay.at(now), at(0), "and plays from its start");
    let start = std::time::Instant::now();
    let step = |replay: &mut Replay, seconds: u64| {
        replay.step(pulse, start + std::time::Duration::from_secs(seconds), now)
    };
    step(&mut replay, 0);
    for second in 1..=10 {
        step(&mut replay, second);
    }
    // Ten of the twenty seconds are half of the 23 minutes.
    assert!((replay.at(now) - at(0) - 23 * MINUTE / 2).abs() < SECOND);
    for second in 11..=21 {
        step(&mut replay, second);
    }
    assert!(!replay.playing);
    assert_eq!(replay.at(now), at(23));
    replay.seek(at(900), pulse, now);
    assert_eq!(replay.at(now), at(23));
    let story = pulses.pulse_story(pulse);
    replay.seek(at(10), pulse, now);
    assert_eq!(
        replay.beside(&story, pulse, now, true),
        at(12),
        "the checkpoint is next"
    );
    assert_eq!(replay.beside(&story, pulse, now, false), at(8));
}

#[test]
fn a_pulse_that_goes_on_opens_live_and_comes_back_to_it() {
    let pulses = join(vec![run(
        "root",
        "build",
        0,
        None,
        vec![agent(
            "writer",
            vec![turn(0, None, TurnEnd::Running)],
            vec![],
        )],
    )]);
    let pulse = &pulses.pulses[0];
    let mut replay = Replay::default();
    replay.open(pulse);
    assert!(replay.live);
    assert_eq!(replay.at(at(7)), at(7));
    assert_eq!(replay.at(at(8)), at(8), "it follows the hour");
    replay.seek(at(3), pulse, at(8));
    assert!(!replay.live);
    assert_eq!(replay.at(at(9)), at(3), "and stays where it was put");
    replay.follow();
    assert_eq!(replay.at(at(9)), at(9));
}

// ------------------------------------------------------------------ the pulse (R22, N213)

#[test]
fn another_round_of_an_agent_does_not_make_a_pulse_higher() {
    let pulses = join(vec![run(
        "root",
        "build",
        0,
        Some(30),
        vec![
            agent(
                "writer",
                vec![
                    turn(0, Some(5), TurnEnd::Done),
                    turn(9, Some(14), TurnEnd::Done),
                    turn(18, Some(22), TurnEnd::Done),
                ],
                vec![],
            ),
            agent(
                "tester",
                vec![
                    turn(5, Some(9), TurnEnd::Failed),
                    turn(14, Some(18), TurnEnd::Failed),
                    turn(22, Some(30), TurnEnd::Done),
                ],
                vec![],
            ),
            AgentHistory {
                action: true,
                ..agent("commit", vec![turn(30, Some(30), TurnEnd::Done)], vec![])
            },
        ],
    )]);
    let run = &pulses.runs[0];
    assert_eq!(run.steps(), [(at(0), 1), (at(5), 2)]);
    assert_eq!(
        run.height(),
        2,
        "neither the rounds nor the app's own node count"
    );
    assert_eq!(
        (
            run.height_at(at(-1)),
            run.height_at(at(3)),
            run.height_at(at(25))
        ),
        (0, 1, 2)
    );
}

#[test]
fn agents_that_start_together_are_one_step() {
    let start = |id: &str| agent(id, vec![turn(3, Some(6), TurnEnd::Done)], vec![]);
    let pulses = join(vec![run(
        "root",
        "build",
        0,
        Some(6),
        vec![start("a"), start("b")],
    )]);
    assert_eq!(pulses.runs[0].steps(), [(at(3), 2)]);
}

#[test]
fn a_chain_that_would_close_on_itself_stays_apart() {
    let one = |id: &str, parent: &str| {
        started_by(
            run(id, "build", 0, Some(1), vec![]),
            parent,
            RunLinkKind::Emit,
            0,
        )
    };
    let pulses = join(vec![one("a", "b"), one("b", "a"), one("c", "gone")]);
    // One of the two links is dropped, and a parent that was not read leaves a pulse of its own.
    assert_eq!(pulses.pulses.len(), 2);
    assert_eq!(pulses.pulses.iter().map(|p| p.runs.len()).sum::<usize>(), 3);
}

#[test]
fn the_lanes_follow_the_connections() {
    let lane = |id: &str| Lane {
        id: id.into(),
        name: id.into(),
        trigger: String::new(),
        agents: Vec::new(),
    };
    let mut lanes = ["notes", "docs", "commit", "build", "review", "feature"]
        .map(lane)
        .to_vec();
    let links = [
        ("feature", "build"),
        ("build", "review"),
        ("build", "commit"),
        ("commit", "docs"),
        ("commit", "build"),
    ]
    .map(|(from, to)| (from.to_owned(), to.to_owned()));
    order_lanes(&mut lanes, &links);
    let order: Vec<&str> = lanes.iter().map(|lane| lane.id.as_str()).collect();
    assert_eq!(
        order,
        ["feature", "build", "review", "commit", "docs", "notes"]
    );
}

// ------------------------------------------------------------------ only what is seen (R25)

#[test]
fn only_what_the_window_of_time_shows_is_drawn() {
    let runs = (0..600)
        .map(|index| {
            let from = index * 60;
            run(
                &format!("run-{index}"),
                "build",
                from,
                Some(from + 5),
                vec![],
            )
        })
        .collect();
    let pulses = join(runs);
    let now = at(600 * 60);
    let layout = |from: i64, to: i64| {
        let span = Span {
            from: at(from) as f64,
            to: at(to) as f64,
        };
        lanes::Layout::new(&pulses, &[0], [1200.0, 700.0], span)
    };
    let shown = layout(600, 1200).visible(&pulses, now);
    assert_eq!(shown, (10..=20).collect::<Vec<_>>());
    assert_eq!(layout(0, 600 * 60).visible(&pulses, now).len(), 600);
    // A run that began before the window and still goes on is seen.
    let mut open = pulses.clone();
    open.runs[0].data.end_ms = None;
    assert_eq!(layout(600, 1200).visible(&open, now)[0], 0);
    // And a hidden lane draws nothing.
    let hidden = lanes::Layout::new(&pulses, &[], [1200.0, 700.0], Preset::Week.span(now));
    assert!(hidden.visible(&pulses, now).is_empty());
}

#[test]
fn the_pointer_finds_the_pulse_and_not_what_the_filter_dimmed() {
    let pulses = chain();
    let now = at(60);
    let span = Span {
        from: at(-10) as f64,
        to: at(40) as f64,
    };
    let layout = lanes::Layout::new(&pulses, &[0, 1], [1168.0 + 14.0, 700.0], span);
    let row = layout.rows[0];
    let over = [layout.x(at(10)), row.base - 3.0];
    assert_eq!(layout.hit(&pulses, &[true], over, now), Some(0));
    assert_eq!(layout.hit(&pulses, &[false], over, now), None);
    let beside = [layout.x(at(35)), row.base - 3.0];
    assert_eq!(layout.hit(&pulses, &[true], beside, now), None);
}

// ------------------------------------------------------------------ the time

#[test]
fn the_time_keeps_what_is_under_the_pointer_and_stays_near_the_runs() {
    let span = Preset::Day.span(NOON);
    let zoomed = span.zoomed(0.5, 0.25);
    let held = |span: Span| span.from + span.length() * 0.25;
    assert!((held(span) - held(zoomed)).abs() < 1.0);
    assert!((zoomed.length() - span.length() * 0.5).abs() < 1.0);
    let first = NOON - 3 * DAY;
    let lost = span.moved(-400.0 * DAY as f64).kept(first, NOON);
    assert!(lost.to >= first as f64);
    let ahead = span.moved(400.0 * DAY as f64).kept(first, NOON);
    assert!(ahead.from < NOON as f64);
    for preset in Preset::ALL {
        assert_eq!(Preset::of(preset.span(NOON)), preset);
    }
}

#[test]
fn the_ruler_marks_days_and_leaves_room_for_every_label() {
    let day = day_start(NOON);
    let week = Span {
        from: day as f64,
        to: (day + 7 * DAY) as f64,
    };
    let marks = ticks(week, 900.0, day + 6 * DAY + HOUR);
    assert!(marks.iter().all(|mark| mark.day));
    assert!((7..=8).contains(&marks.len()));
    assert_eq!(day_name(day, day + HOUR), "today");
    assert_eq!(day_name(day, next_day(day) + HOUR), "yesterday");
    let hours = Span {
        from: day as f64,
        to: (day + 6 * HOUR) as f64,
    };
    let marks = ticks(hours, 900.0, day);
    let room = 900.0 / marks.len() as f32;
    assert!(marks.len() > 4 && room >= 60.0, "{} labels", marks.len());
}

// ------------------------------------------------------------------ the grid (R28)

fn graded(number: i64, branch: &str, failed: bool, extra: bool) -> RunHistory {
    let from = number * 30;
    let end = if failed {
        TurnEnd::Failed
    } else {
        TurnEnd::Done
    };
    let mut agents = vec![
        agent(
            "writer",
            vec![turn(from, Some(from + 4), TurnEnd::Done)],
            vec![],
        ),
        agent("tester", vec![turn(from + 4, Some(from + 8), end)], vec![]),
    ];
    if extra {
        agents.push(agent(
            "zoomer",
            vec![turn(from + 4, Some(from + 6), TurnEnd::Done)],
            vec![],
        ));
    }
    let mut graded = run(
        &format!("run-{number}"),
        "build",
        from,
        Some(from + 9),
        agents,
    );
    graded.branch = Some(branch.into());
    if failed {
        graded.status = SessionStatus::Failed;
    } else {
        // The reviewer only has its turn when the tests pass.
        let reviewer = agent(
            "reviewer",
            vec![turn(from + 8, Some(from + 9), TurnEnd::Done)],
            vec![],
        );
        graded.agents.push(reviewer);
    }
    graded.roster.push("reviewer".into());
    graded
}

#[test]
fn the_grid_counts_what_repeats_without_a_model() {
    let runs = (0..20)
        .map(|number| {
            let zoom = number % 3 == 0;
            let failed = number >= 12 && zoom;
            let branch = if zoom { "feat/zoom" } else { "main" };
            graded(number, branch, failed, zoom)
        })
        .collect();
    let pulses = join(runs);
    let now = at(6000);
    let grid = pulses.grid(0, 40, now);
    assert_eq!(grid.runs.len(), GRID_RUNS, "never more than fourteen");
    assert_eq!(
        grid.pattern,
        Some(Pattern {
            name: "Tester".into(),
            failed: 3,
            of: 10,
            branch: Some("feat/zoom".into()),
        })
    );
    let only: Vec<(&str, &str)> = grid
        .rows
        .iter()
        .filter_map(|row| Some((row.name.as_str(), row.only_on.as_deref()?)))
        .collect();
    assert_eq!(only, [("Zoomer", "feat/zoom")]);
    let row = |id: &str| grid.rows.iter().find(|row| row.agent == id).unwrap();
    // Run 15 failed in the tests: the reviewer was in it and had no turn.
    let column = grid
        .runs
        .iter()
        .position(|run| pulses.runs[*run].data.id == "run-15")
        .unwrap();
    assert_eq!(row("reviewer").cells[column], Cell::NotReached);
    assert_eq!(
        row("tester").cells[column],
        Cell::Ran {
            state: State::Failed,
            turns: 1
        }
    );
    assert_eq!(row("zoomer").cells[column + 1], Cell::Absent);
    assert_eq!(row("writer").average, Some(4 * MINUTE));
    assert_eq!(
        grid,
        pulses.grid(0, 40, now),
        "the same runs give the same grid"
    );
}

#[test]
fn a_question_to_an_agent_is_not_a_column_of_the_grid() {
    let question = started_by(
        run(
            "question",
            "build",
            31,
            Some(33),
            vec![agent(
                "tester",
                vec![turn(31, Some(33), TurnEnd::Failed)],
                vec![],
            )],
        ),
        "run-1",
        RunLinkKind::Consultation,
        31,
    );
    let pulses = join(vec![
        graded(0, "main", false, false),
        graded(1, "main", false, false),
        question,
    ]);
    let grid = pulses.grid(0, 14, at(600));
    assert_eq!(grid.runs.len(), 2);
    assert_eq!(grid.pattern, None);
    // It belongs to the pulse of who asked, and its lane is not connected to itself.
    assert_eq!(pulses.pulses.len(), 2);
    assert!(pulses.links().is_empty());
    let asked = pulses.story(pulses.run_by_id("run-1").unwrap());
    let sent = asked
        .iter()
        .find(|moment| moment.kind == MomentKind::LinkFired);
    assert_eq!(sent.unwrap().text, "The question went to Tester");
}

/// An agent that gives its place back while it waits for an answer goes on with the same round:
/// only work that comes back to it is another one (`N72`, `N213`).
#[test]
fn a_turn_that_waited_for_an_answer_goes_on_with_its_round() {
    let asked = agent(
        "writer",
        vec![
            turn(0, Some(5), TurnEnd::Done),
            turn(9, Some(12), TurnEnd::Done),
            turn(20, Some(24), TurnEnd::Done),
        ],
        // The answer arrived, and the agent waited one more minute for a place.
        vec![wait(5, Some(8), WaitFor::Call)],
    );
    assert_eq!(rounds(&asked, at(6)), 1);
    assert_eq!(rounds(&asked, at(10)), 1);
    assert_eq!(rounds(&asked, at(30)), 2, "the work came back to it");
    let pulses = join(vec![run("root", "build", 0, Some(24), vec![asked])]);
    let told: Vec<String> = pulses.story(0).into_iter().map(|told| told.text).collect();
    assert_eq!(
        told,
        [
            "Started by you",
            "Writer asked and freed its place",
            "The answer reached Writer",
            "Writer finished (round 1 of 2)",
            "Writer finished (round 2 of 2)",
            "The run finished",
        ]
    );
}

/// A pause, a queue or a wait no agent shows is what the host said, from when it was asked; the
/// past stays what the agents did.
#[test]
fn what_the_host_says_is_the_present_and_not_the_past() {
    let between = |status| {
        let mut run = run(
            "root",
            "build",
            0,
            None,
            vec![agent(
                "writer",
                vec![turn(0, Some(8), TurnEnd::Done)],
                vec![],
            )],
        );
        run.status = status;
        join(vec![run]).read_at(at(30))
    };
    for (status, state) in [
        (SessionStatus::Queued, State::Queued),
        (SessionStatus::WaitingQuota, State::WaitingQuota),
        (SessionStatus::NeedsYou, State::NeedsYou),
        (SessionStatus::Running, State::Running),
    ] {
        let pulses = between(status);
        assert_eq!(pulses.runs[0].state_at(at(31)), state, "{status:?}");
        assert_eq!(pulses.runs[0].state_at(at(4)), State::Running);
        assert_eq!(pulses.runs[0].state_at(at(20)), State::Running);
    }
}

// ------------------------------------------------------------------ the trace, the time, the filter

#[test]
fn the_trace_goes_further_in_with_each_connection() {
    let pulses = chain();
    let rows = pulses.trace_rows(&pulses.pulses[0], &Default::default());
    let shape: Vec<(usize, Option<usize>, usize)> = rows
        .iter()
        .map(|row| (row.run, row.agent, row.depth))
        .collect();
    assert_eq!(
        shape,
        [
            (0, None, 0),
            (0, Some(0), 1),
            (0, Some(1), 1),
            (1, None, 1),
            (1, Some(0), 2)
        ]
    );
    let folded = std::iter::once("root".to_owned()).collect();
    assert_eq!(pulses.trace_rows(&pulses.pulses[0], &folded).len(), 3);
}

#[test]
fn where_the_time_went_tells_work_from_waits() {
    let pulses = chain();
    let spent = pulses.where_time_went(&pulses.pulses[0], at(60));
    let told: Vec<(&str, Ms, bool)> = spent
        .iter()
        .map(|part| (part.label.as_str(), part.time / MINUTE, part.waiting))
        .collect();
    assert_eq!(
        told,
        [
            ("Writer", 8, false),
            ("Reviewer waiting for you", 5, true),
            ("Reviewer", 4, false),
            ("Message", 3, false),
        ]
    );
}

#[test]
fn the_filter_starts_with_every_branch_and_the_search_says_why() {
    let mut other = run(
        "other",
        "build",
        40,
        Some(44),
        vec![agent(
            "tester",
            vec![turn(40, Some(44), TurnEnd::Done)],
            vec![],
        )],
    );
    other.branch = Some("feat/zoom".into());
    let mut runs: Vec<RunHistory> = chain().runs.into_iter().map(|run| run.data).collect();
    runs.push(other);
    let pulses = join(runs);
    let passes = |filter: &Filter| -> Vec<bool> {
        pulses
            .pulses
            .iter()
            .map(|p| pulses.passes(p, filter))
            .collect()
    };
    let mut filter = Filter::default();
    assert!(filter.is_empty());
    assert_eq!(passes(&filter), [true, true]);
    filter.branch = Some("feat/zoom".into());
    assert_eq!(passes(&filter), [false, true]);
    assert_eq!(
        pulses.neighbour(1, -1, &filter),
        None,
        "what is dimmed is not next"
    );
    assert_eq!(pulses.neighbour(1, -1, &Filter::default()), Some(0));
    assert_eq!(
        pulses.found(&pulses.pulses[0], "message"),
        Some("Message in Commit #1".into())
    );
    assert_eq!(
        pulses.found(&pulses.pulses[1], "ZOOM"),
        Some("feat/zoom".into())
    );
    assert_eq!(pulses.found(&pulses.pulses[1], "message"), None);
    assert_eq!(
        pulses.branches(),
        [("feat/zoom".to_owned(), 1), ("main".to_owned(), 1)]
    );
}

#[test]
fn a_failure_without_a_decision_is_not_told_as_one() {
    let mut stopped = run(
        "root",
        "build",
        0,
        Some(9),
        vec![agent(
            "reviewer",
            vec![turn(0, Some(4), TurnEnd::Done)],
            vec![wait(4, Some(9), WaitFor::Review)],
        )],
    );
    stopped.status = SessionStatus::Cancelled;
    let story = join(vec![stopped]).story(0);
    assert!(
        story.iter().all(|moment| moment.kind != MomentKind::You),
        "{story:?}"
    );
    assert_eq!(story.last().unwrap().kind, MomentKind::Stopped);
}

// ------------------------------------------------------------------ the ways of the screen

fn screen(pulses: Pulses) -> PulsationsV4 {
    PulsationsV4 {
        pulses: Rc::new(pulses),
        fixed_now: Some(at(60)),
        ..Default::default()
    }
}

#[test]
fn every_way_in_has_the_same_way_out() {
    let mut state = screen(chain());
    let inside = Level::Inside("child".into());
    assert_eq!(
        state.path(&inside),
        [Go::Open("root".into()), Go::Enter("child".into())]
    );
    state.steps = state.path(&inside);
    assert_eq!(state.settle().as_deref(), Some("child"));
    assert_eq!(state.level, inside);
    assert_eq!(state.panel_tab, PanelTab::Run);
    assert_eq!(
        state.path(&Level::Inside("root".into())),
        [Go::Beside("root".into())]
    );
    assert_eq!(state.path(&Level::Lanes), [Go::Leave, Go::Close]);
    state.steps = state.path(&Level::Lanes);
    state.settle();
    assert_eq!(state.level, Level::Lanes);
    assert_eq!(state.panel_tab, PanelTab::All);
}

#[test]
fn a_pulse_opened_from_the_grid_goes_back_to_it() {
    let mut state = screen(chain());
    state.steps = state.path(&Level::Grid("build".into()));
    state.settle();
    state.steps = state.path(&Level::Pulse("root".into()));
    state.settle();
    assert_eq!(state.level, Level::Pulse("root".into()));
    state.steps = vec![Go::Close];
    state.settle();
    assert_eq!(state.level, Level::Grid("build".into()));
}

// ------------------------------------------------------------------ the demonstration

#[test]
fn the_demonstration_has_the_week_of_the_prototype_and_the_load_of_the_gate() {
    let now = chrono::Utc::now().timestamp_millis();
    let week = Pulses::new(demo::history(now, false), Vec::new());
    assert_eq!(week.lanes.len(), 8);
    assert!(
        (24..=34).contains(&week.pulses.len()),
        "{} pulses",
        week.pulses.len()
    );
    let waiting = &week.runs[week.run_by_id(demo::WAITING).unwrap()];
    assert_eq!(waiting.state_at(now), State::NeedsYou);
    assert_eq!(waiting.data.number, 42);
    let live = &week.runs[week.run_by_id(demo::LIVE).unwrap()];
    assert_eq!((live.state_at(now), live.data.number), (State::Running, 43));
    assert!(week.runs.iter().all(|run| run.data.start_ms <= now));
    let origin = |run: &Run| run.data.origin.as_ref().map(|origin| origin.kind);
    assert!(
        week.runs
            .iter()
            .any(|run| origin(run) == Some(RunLinkKind::Consultation))
    );

    let load = Pulses::new(demo::history(now, true), Vec::new());
    assert_eq!(load.lanes.len(), 16, "the gate measures 16 pipelines");
    assert!(
        (560..=720).contains(&load.runs.len()),
        "{} runs",
        load.runs.len()
    );
}

#[test]
fn approving_makes_the_pulse_grow() {
    let now = chrono::Utc::now().timestamp_millis();
    let mut history = demo::history(now, false);
    let runs = history.runs.len();
    assert!(demo::approve(&mut history, demo::WAITING, now));
    assert_eq!(history.runs.len(), runs + 1);
    let pulses = Pulses::new(history, Vec::new());
    let run = pulses.run_by_id(demo::WAITING).unwrap();
    let next = pulses.runs[run].children.last().unwrap();
    assert_eq!(pulses.runs[*next].data.pipeline_id, "commit");
    assert_eq!(pulses.pulse_of(run).end, None, "the chain goes on");
}

#[test]
fn words_say_how_long_and_how_much() {
    assert_eq!(duration(400), "1 s");
    assert_eq!(duration(90 * SECOND), "2 min");
    assert_eq!(duration(125 * MINUTE), "2 h 5 min");
    assert_eq!(duration(3 * DAY), "3 days");
    assert_eq!(tokens(None), "tokens not measured");
    assert_eq!(tokens(Some(1)), "1 token");
    assert_eq!(tokens(Some(310_400)), "310k tokens");
    assert_eq!(tokens(Some(1_260_000)), "1.2M tokens");
}

#[test]
fn pulsations_lanes_keep_neutral_done_and_orange_reserved_for_decisions() {
    use crate::appearance::profiles::{self, Look, PROFILES, V4};
    use crate::theme::{self, ThemeMode, ThemeTestGuard};

    let _guard = ThemeTestGuard::new();
    for profile in std::iter::once(&V4).chain(PROFILES.iter()) {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let look = Look { profile, mode };
            profiles::set_active(look);

            // Neutral completion in the lane: never green (success) and never red (danger).
            let done = lanes::ink_of(State::Done);
            assert_eq!(
                done,
                theme::text(),
                "{}: Done must be neutral",
                look.label()
            );
            assert_ne!(done, theme::success(), "{}", look.label());
            assert_ne!(done, theme::danger(), "{}", look.label());

            // Orange (`theme::needs()`) is strictly reserved for NeedsYou decisions.
            assert_eq!(lanes::ink_of(State::NeedsYou), theme::needs());
            for other in [
                State::WaitingQuota,
                State::Running,
                State::Asking,
                State::Queued,
                State::Failed,
                State::Cancelled,
                State::Done,
                State::Idle,
            ] {
                assert_ne!(
                    lanes::ink_of(other),
                    theme::needs(),
                    "{}: {other:?} must not use decision orange",
                    look.label()
                );
            }
        }
    }
}

/// The final day of the visible week used to read "Tue 2" instead of "Tue 29".
#[test]
fn appearance_ruler_never_paints_a_partial_date_or_clock_at_the_right_edge() {
    use crate::appearance::profiles::{self, Look, PROFILES, V4};
    use crate::theme::{ThemeMode, ThemeTestGuard};

    let _guard = ThemeTestGuard::new();
    let width = 936.0;
    for profile in PROFILES.iter().chain(std::iter::once(&V4)) {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let look = Look { profile, mode };
            profiles::set_active(look);
            for (label, advance) in [("Tue 29", 34.25), ("09:30", 32.0), ("yesterday", 53.75)] {
                let at_limit = width - advance - 4.0;
                assert_eq!(
                    lanes::ruler_label_x(at_limit, width, || advance),
                    Some(width - advance)
                );
                for x in [at_limit + 0.25, width - 30.0, width - 10.0] {
                    let origin = lanes::ruler_label_x(x, width, || advance);
                    if look.is_v4() {
                        assert_eq!(origin, Some(x + 4.0));
                    } else {
                        assert_eq!(
                            origin,
                            None,
                            "{}: {label} at x={x} would lose its last digit or letter",
                            look.label()
                        );
                    }
                }
            }
        }
    }
}
