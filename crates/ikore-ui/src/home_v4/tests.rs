#![allow(
    clippy::unwrap_used,
    reason = "The tests build their own history and fail at once when it is wrong"
)]
//! What the Home says and draws, without a window: the sentences, the week, the strip and what
//! it keeps from one opening to the next.

use ikore_core::persistence_service::{
    AgentHistory, AgentTurn, AgentWait, PulseHistory, RunFiles, RunHistory, RunLinkKind, RunOrigin,
    SessionStatus, TurnEnd, WaitFor,
};

use super::story::{Aim, Found, Group, Project, expected, search, tell, week};
use super::strip::{HEIGHT, hit, shapes};
use super::*;
use crate::needs_you::demo::{LOOP, items};
use crate::pulsations_v4::history::DAY;
use crate::pulsations_v4::timeline::day_start;

/// Noon of a day of December, where the test runs.
fn noon() -> Ms {
    day_start(1_797_681_600_000) + 12 * HOUR
}

/// `minutes` before noon.
fn ago(minutes: i64) -> Ms {
    noon() - minutes * MINUTE
}

fn turn(from: i64, to: Option<i64>) -> AgentTurn {
    AgentTurn {
        start_ms: ago(from),
        end_ms: to.map(ago),
        end: if to.is_some() {
            TurnEnd::Done
        } else {
            TurnEnd::Running
        },
    }
}

fn wait(from: i64, to: Option<i64>, wait: WaitFor) -> AgentWait {
    AgentWait {
        start_ms: ago(from),
        end_ms: to.map(ago),
        wait,
    }
}

fn agent(name: &str, turns: Vec<AgentTurn>, waits: Vec<AgentWait>) -> AgentHistory {
    AgentHistory {
        agent_id: name.to_lowercase(),
        name: name.into(),
        turns,
        waits,
        ..Default::default()
    }
}

fn run(
    id: &str,
    pipeline: &str,
    status: SessionStatus,
    (from, to): (i64, Option<i64>),
    agents: Vec<AgentHistory>,
) -> RunHistory {
    RunHistory {
        id: id.into(),
        number: id.bytes().map(u64::from).sum::<u64>() % 90 + 1,
        pipeline_id: pipeline.into(),
        pipeline_name: if pipeline == "implementation" {
            "Implementation".into()
        } else {
            pipeline.into()
        },
        branch: Some("main".into()),
        status,
        trigger_kind: "manual".into(),
        background: false,
        title: Some(format!("the {id}")),
        error: None,
        start_ms: ago(from),
        end_ms: to.map(ago),
        agents,
        roster: Vec::new(),
        origin: None,
    }
}

/// A run of one agent that worked from its start to its end.
fn plain(
    id: &str,
    pipeline: &str,
    status: SessionStatus,
    from: i64,
    to: Option<i64>,
) -> RunHistory {
    run(
        id,
        pipeline,
        status,
        (from, to),
        vec![agent("Ferro", vec![turn(from, to)], Vec::new())],
    )
}

fn project(id: &str, runs: Vec<RunHistory>) -> Project {
    let history = PulseHistory {
        runs,
        truncated: false,
    };
    Project {
        id: id.into(),
        name: id.to_uppercase(),
        branch: Some("main".into()),
        pulses: Rc::new(joined(history, noon())),
        files: Rc::default(),
    }
}

fn told(projects: &[&Project], since: Ms) -> Vec<(Group, String)> {
    tell(projects, &[], since)
        .into_iter()
        .map(|line| (line.group, line.words))
        .collect()
}

// ------------------------------------------------------------------ since you left (R75)

#[test]
fn what_happened_is_told_by_kind_and_the_newest_first() {
    use SessionStatus::{Cancelled, Completed, Failed};
    let mut broken = plain("broken", "nightly", Failed, 200, Some(180));
    broken.agents[0].error = Some("two tests failed".into());
    let mut slow = plain("slow", "review", Completed, 300, Some(100));
    slow.agents[0].waits = vec![wait(260, Some(200), WaitFor::Quota)];
    let first = project(
        "one",
        vec![
            plain("early", "implementation", Completed, 900, Some(800)),
            plain("login", "implementation", Completed, 150, Some(90)),
            plain("export", "implementation", Completed, 80, Some(30)),
            broken,
            slow,
            plain("stopped", "docs", Cancelled, 60, Some(50)),
            plain("now", "docs", SessionStatus::Running, 20, None),
        ],
    );
    let mut second = project(
        "two",
        vec![
            plain("docs", "docs", Completed, 70, Some(60)),
            plain("star", "stars", Completed, 40, Some(35)),
        ],
    );
    Rc::make_mut(&mut second.files).insert(
        "docs".into(),
        RunFiles {
            paths: vec!["docs/api.md".into(), "docs/login.md".into()],
            count: 5,
        },
    );
    let label = |id: &str| {
        let runs = first.pulses.runs.iter().chain(&second.pulses.runs);
        let found = runs.into_iter().find(|run| run.data.id == id);
        found.unwrap().label()
    };
    let clock = crate::pulsations_v4::timeline::clock;
    assert_eq!(
        told(&[&first, &second], ago(400)),
        [
            (
                Group::Delivered,
                format!("{} delivered the export", label("export"))
            ),
            (
                Group::Delivered,
                format!("{} delivered the login", label("login"))
            ),
            (
                Group::Failed,
                format!("{} failed in Ferro: two tests failed", label("broken"))
            ),
            (Group::Finished, "2 other runs finished".into()),
            (
                Group::Finished,
                format!(
                    "{} waited for quota from {} to {} and finished by itself",
                    label("slow"),
                    clock(ago(260)),
                    clock(ago(200))
                )
            ),
            (
                Group::Changed,
                format!("{} changed api.md and 4 more files", label("docs"))
            ),
        ]
    );
    assert!(told(&[&first, &second], ago(10)).is_empty());
}

#[test]
fn a_kind_with_many_lines_counts_the_rest() {
    let runs = (0..7)
        .map(|index| {
            let from = 100 + index * 10;
            plain(
                &format!("task-{index}"),
                "implementation",
                SessionStatus::Completed,
                from,
                Some(from - 5),
            )
        })
        .collect();
    let lines = told(&[&project("one", runs)], ago(400));
    assert_eq!(lines.len(), 5);
    assert_eq!(lines[4].1, "and 3 more deliveries");
}

/// "And 3 more" of one project opens that project; of several, no screen has them all. And a
/// line that was seen is another one when something joins it.
#[test]
fn what_is_only_counted_leads_to_its_project_or_nowhere() {
    let made = |project_id: &str, many: i64| {
        let runs = (0..many)
            .map(|index| {
                plain(
                    &format!("{project_id}-{index}"),
                    "docs",
                    SessionStatus::Completed,
                    300 - index * 10,
                    Some(290 - index * 10),
                )
            })
            .collect();
        project(project_id, runs)
    };
    let finished = |projects: &[&Project]| tell(projects, &[], ago(400)).remove(0);
    let (one, two) = (made("one", 2), made("two", 1));
    let line = finished(&[&one]);
    assert_eq!(line.words, "2 runs finished");
    assert_eq!(line.aim, Aim::Lanes("one".into()));
    let both = finished(&[&one, &two]);
    assert_eq!(both.words, "3 runs finished in 2 projects");
    assert_eq!(both.aim, Aim::Nowhere);
    assert_ne!(
        finished(&[&made("one", 3)]).id,
        line.id,
        "one more joined it"
    );
}

#[test]
fn a_question_between_agents_is_not_a_run_that_finished() {
    let mut asked = plain("asked", "review", SessionStatus::Completed, 50, Some(45));
    asked.origin = Some(RunOrigin {
        run_id: "login".into(),
        agent_id: None,
        kind: RunLinkKind::Consultation,
        fired_ms: ago(50),
        returned_ms: Some(ago(45)),
    });
    let only = project("one", vec![asked]);
    assert!(told(&[&only], ago(400)).is_empty());
    assert!(shapes(&only, noon(), 600.0).is_empty());
    assert_eq!(week(&[&only], &[], noon()).all_runs(), 0);
}

#[test]
fn what_failed_and_still_waits_leads_to_the_queue() {
    let all = items();
    let waiting: Vec<&NeedsYouItem> = all.iter().collect();
    let hour_ago = chrono::Utc::now().timestamp_millis() - HOUR;
    let lines = tell(&[], &waiting, hour_ago);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].aim, Aim::Queue(LOOP.into()));
    assert!(lines[0].words.ends_with("it waits in your queue"));
    assert!(tell(&[], &waiting, hour_ago + HOUR).is_empty(), "before it");
}

// ------------------------------------------------------------------ the week

#[test]
fn rework_is_counted_from_the_rounds_and_compared_with_the_week_before() {
    let twice = |id: &str, days: i64| {
        let from = days * 1_440 + 60;
        run(
            id,
            "implementation",
            SessionStatus::Completed,
            (from, Some(from - 40)),
            vec![agent(
                "Ferro",
                vec![
                    turn(from, Some(from - 10)),
                    turn(from - 20, Some(from - 40)),
                ],
                Vec::new(),
            )],
        )
    };
    let once = |id: &str, days: i64| {
        let from = days * 1_440 + 60;
        plain(id, "docs", SessionStatus::Completed, from, Some(from - 10))
    };
    // A turn that goes on after an answer is the same round.
    let answered = run(
        "answered",
        "docs",
        SessionStatus::Completed,
        (50, Some(5)),
        vec![agent(
            "Ferro",
            vec![turn(50, Some(40)), turn(20, Some(5))],
            vec![wait(40, Some(20), WaitFor::Answer)],
        )],
    );
    let only = project(
        "one",
        vec![
            twice("a", 0),
            once("b", 0),
            once("c", 2),
            answered,
            twice("before-1", 8),
            once("before-2", 9),
            once("too-old", 20),
        ],
    );
    let week = week(&[&only], &[], noon());
    assert_eq!(week.all_runs(), 4);
    assert_eq!(week.rework_all, Some(0.25));
    assert_eq!(week.rework_before, Some(0.5));
    assert_eq!(week.runs, [0, 0, 0, 0, 1, 0, 3]);
    assert_eq!(week.rework[5], None, "a day without runs has none");
}

#[test]
fn a_typical_pulsation_leaves_out_what_waited_for_the_developer() {
    let night = run(
        "night",
        "implementation",
        SessionStatus::Completed,
        (900, Some(60)),
        vec![
            agent("Ferro", vec![turn(900, Some(880))], Vec::new()),
            agent(
                "Bruma",
                vec![turn(880, Some(870)), turn(70, Some(60))],
                vec![
                    wait(870, Some(70), WaitFor::Review),
                    wait(800, Some(100), WaitFor::Review),
                ],
            ),
        ],
    );
    let week = week(&[&project("one", vec![night])], &[], noon());
    assert_eq!(week.typical_all, Some(40 * MINUTE));
}

#[test]
fn tokens_fall_on_their_day_and_the_small_models_are_one() {
    let day = |back: i64| {
        crate::pulsations_v4::timeline::local(noon() - back * DAY)
            .date_naive()
            .to_string()
    };
    let used = |back: i64, model: &str, total: i64| DayUsage {
        project_id: None,
        day: day(back),
        model: model.into(),
        input: total / 2,
        output: total / 4,
        total,
    };
    let mut usage = vec![used(0, "large", 4_000), used(6, "large", 2_000)];
    usage.extend((0..8).map(|index| used(1, &format!("m{index}"), 100)));
    usage.push(used(7, "old", 9_999));
    let week = week(&[], &usage.iter().collect::<Vec<_>>(), noon());
    assert_eq!(week.tokens(), 6_800, "what has no side is output");
    assert_eq!(week.input, [1_000, 0, 0, 0, 0, 400, 2_000]);
    assert_eq!(week.models.len(), 6);
    assert_eq!(week.models[0].0, "large");
    assert_eq!(week.models[5].0, "Others");
}

// ------------------------------------------------------------------ what comes next

#[test]
fn the_next_wait_is_expected_from_when_the_others_stopped() {
    let stops = |id: &str, from: i64, after: i64| {
        run(
            id,
            "implementation",
            SessionStatus::Completed,
            (from, Some(from - after - 5)),
            vec![agent(
                "Bruma",
                vec![turn(from, Some(from - after))],
                vec![wait(from - after, Some(from - after - 5), WaitFor::Review)],
            )],
        )
    };
    let runs = |live: i64| {
        project(
            "one",
            vec![
                stops("a", 900, 30),
                stops("b", 700, 40),
                stops("c", 500, 50),
                plain("live", "implementation", SessionStatus::Running, live, None),
                plain("other", "docs", SessionStatus::Running, 5, None),
            ],
        )
    };
    let next = expected(&[&runs(10)], noon()).unwrap();
    assert_eq!(next.left, Some(30 * MINUTE));
    assert!(next.label.starts_with("Implementation"));
    assert_eq!(expected(&[&runs(60)], noon()).unwrap().left, None, "late");
    let alone = project(
        "one",
        vec![plain("live", "docs", SessionStatus::Running, 5, None)],
    );
    assert_eq!(expected(&[&alone], noon()), None, "nothing to go by");
}

#[test]
fn the_search_finds_projects_what_waits_and_runs() {
    let one = project(
        "shop",
        vec![plain(
            "login",
            "implementation",
            SessionStatus::Completed,
            90,
            Some(80),
        )],
    );
    let all = items();
    let needs: Vec<&NeedsYouItem> = all.iter().collect();
    let projects = [one];
    assert_eq!(
        search(&projects, &needs, "SHOP"),
        [Found::Project("shop".into())]
    );
    let run = [Found::Run {
        project: "shop".into(),
        run: "login".into(),
    }];
    assert_eq!(search(&projects, &[], "the LOGIN"), run);
    assert_eq!(search(&projects, &[], "ferro"), run);
    assert!(search(&projects, &needs, "Orvalho").contains(&Found::Need(LOOP.into())));
    assert!(search(&projects, &needs, "  ").is_empty());
}

// ------------------------------------------------------------------ the strip (R74)

#[test]
fn what_waits_at_once_never_covers_each_other_on_the_strip() {
    let open = |id: &str, from: i64, kind: WaitFor, status| {
        run(
            id,
            "docs",
            status,
            (from, None),
            vec![agent(
                "Bruma",
                vec![turn(from, Some(from - 10))],
                vec![wait(from - 10, None, kind)],
            )],
        )
    };
    let only = project(
        "one",
        vec![
            open("a", 200, WaitFor::Review, SessionStatus::NeedsYou),
            open("b", 150, WaitFor::Quota, SessionStatus::WaitingQuota),
            open("c", 100, WaitFor::Answer, SessionStatus::NeedsYou),
            plain("live", "docs", SessionStatus::Running, 20, None),
            plain("old", "docs", SessionStatus::Completed, 700, Some(650)),
            plain("done", "docs", SessionStatus::Completed, 400, Some(300)),
        ],
    );
    let drawn = shapes(&only, noon(), 600.0);
    let ids: Vec<&str> = drawn
        .iter()
        .map(|shape| &*only.pulses.runs[shape.run].data.id)
        .collect();
    assert_eq!(ids, ["done", "a", "b", "c", "live"], "what runs is on top");
    let alive: Vec<_> = drawn.iter().skip(1).collect();
    for (index, one) in alive.iter().enumerate() {
        assert!(one.top() < HEIGHT);
        for other in &alive[index + 1..] {
            assert!((one.top() - other.top()).abs() >= 5.0, "{one:?} {other:?}");
        }
    }
    assert_eq!(only.now(), [1, 2, 1]);

    // The pointer finds each of them on its own line.
    let ground = HEIGHT - 4.0;
    for shape in &drawn {
        let point = [shape.to() - 2.0, ground - shape.top()];
        assert_eq!(hit(&drawn, point), Some(shape.run), "{shape:?}");
    }
    assert_eq!(hit(&drawn, [300.0, 2.0]), None);
}

#[test]
fn a_run_of_a_second_can_still_be_pointed_at() {
    let only = project(
        "one",
        vec![plain(
            "blink",
            "docs",
            SessionStatus::Completed,
            60,
            Some(60),
        )],
    );
    let drawn = shapes(&only, noon(), 500.0);
    assert!(drawn[0].to() - drawn[0].from() >= 2.9);
    assert!(drawn[0].to() < 500.0);
}

// ------------------------------------------------------------------ what is kept

#[test]
fn a_short_trip_keeps_since_you_left_and_a_real_absence_opens_a_new_one() {
    let mut home = HomeV4::default();
    home.look(ago(600));
    assert_eq!(
        home.away(),
        None,
        "the first time there was nothing to leave"
    );
    home.look(ago(580));
    home.look(ago(400));
    assert_eq!(home.visit.as_ref().unwrap().since, Some(ago(580)));
    assert_eq!(home.away(), Some(180 * MINUTE));
    let seen = &mut home.visit.as_mut().unwrap().seen;
    seen.insert("run:a".into(), ago(390));
    seen.insert("b".into(), ago(350));
    home.look(ago(371));
    assert_eq!(home.visit.as_ref().unwrap().since, Some(ago(580)));
    assert!(home.visit.as_ref().unwrap().seen.contains_key("run:a"));
    home.look(ago(341));
    assert_eq!(home.visit.as_ref().unwrap().since, Some(ago(371)));
    // What was opened on another screen while the Home was not there is still seen (`R75`).
    let seen = &home.visit.as_ref().unwrap().seen;
    assert_eq!(seen.keys().collect::<Vec<_>>(), ["b"]);
}

/// A run looked at while it still went on ended unseen.
#[test]
fn a_run_opened_before_it_ended_is_still_new() {
    let ended = plain(
        "a",
        "implementation",
        SessionStatus::Completed,
        60,
        Some(30),
    );
    let mut home = HomeV4 {
        fixed_now: Some(noon()),
        projects: vec![project("one", vec![ended])],
        ..Default::default()
    };
    home.look(noon());
    let line = tell(&home.shown(), &[], ago(400)).remove(0);
    for (at, seen) in [(ago(45), false), (ago(20), true)] {
        let known = &mut home.visit.as_mut().unwrap().seen;
        known.insert("a".into(), at);
        assert_eq!(home.has_seen(&line), seen);
    }
}

#[test]
fn what_the_home_keeps_is_read_back_whole() {
    let visit = Visit {
        since: Some(ago(5)),
        away: 7 * HOUR,
        seen_at: Some(ago(1)),
        seen: [("run:a".to_owned(), ago(4)), ("files:b".to_owned(), ago(3))].into(),
        resolved: vec![Resolved {
            at: ago(2),
            project: "one".into(),
            words: "Approved · one · “Docs” #4".into(),
        }],
    };
    assert_eq!(Visit::read(&visit.write()), Some(visit));
    assert_eq!(Visit::read("{}"), Some(Visit::default()));
    assert_eq!(Visit::read("not this"), None);
}

#[test]
fn only_what_was_answered_today_in_the_projects_shown_is_listed() {
    let resolved = |at, project: &str| Resolved {
        at,
        project: project.into(),
        words: "Approved".into(),
    };
    let mut home = HomeV4 {
        fixed_now: Some(noon()),
        visit: Some(Visit {
            resolved: vec![
                resolved(noon() - DAY, "one"),
                resolved(ago(60), "one"),
                resolved(ago(30), "two"),
            ],
            ..Default::default()
        }),
        ..Default::default()
    };
    let times =
        |home: &HomeV4| -> Vec<Ms> { home.resolved_today().iter().map(|done| done.at).collect() };
    assert_eq!(times(&home), [ago(30), ago(60)]);
    home.filter = Some("one".into());
    assert_eq!(times(&home), [ago(60)]);
}

#[test]
fn a_new_reading_never_moves_a_project_and_a_filter_ends_with_its_project() {
    let mut home = HomeV4::default();
    let empty = |id: &str| project(id, Vec::new());
    let order = ["b".to_owned(), "a".to_owned()];
    home.take_projects(vec![empty("a"), empty("b"), empty("c")], &order);
    let ids =
        |home: &HomeV4| -> String { home.projects.iter().map(|project| &*project.id).collect() };
    assert_eq!(ids(&home), "bac", "as the list of projects has them");
    home.filter = Some("a".into());
    home.take_projects(
        vec![empty("a"), empty("d"), empty("b"), empty("c")],
        &["d".to_owned(), "a".to_owned()],
    );
    assert_eq!(ids(&home), "bacd");
    assert_eq!(home.filter.as_deref(), Some("a"));
    home.take_projects(vec![empty("b")], &[]);
    assert_eq!(home.filter, None);
}
