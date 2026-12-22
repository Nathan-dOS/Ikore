//! `I63`: at most three blocking questions, and the rest becomes an assumption. A location
//! choice that needs a fourth question was refused with a message no agent could act on,
//! and both automatic rounds were spent repeating it.

use super::*;

#[test]
fn a_location_choice_after_the_three_questions_becomes_an_assumption() {
    let p = indexed(Some(RuleChecker::App));
    let s = &p.service;
    let c = s
        .start_feature_creation(
            &p.id,
            CreationSeed::Text {
                text: "An order receipt.".into(),
            },
        )
        .unwrap();
    let amber = p.claim(AMBER);
    let asks = "ASK {\"prompt\": \"Email?\", \"options\": []}\nASK {\"prompt\": \"Taxes?\", \"options\": []}\nASK {\"prompt\": \"Copies?\", \"options\": []}\n";
    assert!(answered(&p.answer(&amber, asks)));
    let question = p.pending().remove(0);
    for (index, request) in ["q1", "q2", "q3"].into_iter().enumerate() {
        s.answer_pipeline_question(&question.id, index, Some("Yes"), request)
            .unwrap();
    }
    let mut body: serde_json::Value = parse_json_answer(&brief(&p.billing)).unwrap();
    body["placementOptions"] = json!([
        placement("home", "domain", false),
        placement("alerts", "mail", true)
    ]);

    let amber = p.claim(AMBER);
    let back = p.answer(&amber, &body.to_string());

    assert!(answered(&back), "{:?}", rejected(&back).failed_tests);
    assert!(p.pending().is_empty(), "no fourth question");
    let brief = s.feature_creation(&c.id).unwrap().unwrap().brief.unwrap().1;
    let location = brief
        .assumptions
        .iter()
        .find(|a| a.id == "architecture-placement")
        .expect("the location is an assumption");
    assert!(location.text.contains("alerts"), "{}", location.text);
}
