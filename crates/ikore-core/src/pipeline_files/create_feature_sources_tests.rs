//! `brief.sources`: the agent is told what the field takes, and a refusal says which entry
//! failed and what is accepted. Amber wrote "Developer feature request" there and was refused
//! three times without learning why.

use super::*;

const FORMS: [&str; 4] = ["star_", "con_", "seed:", "empty list"];

#[test]
fn a_refused_source_names_the_entry_and_the_accepted_forms() {
    let project = project();
    project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Receipts.".into(),
            },
        )
        .unwrap();
    for entry in ["Developer feature request", "../escape.rs"] {
        let amber = project.claim(AMBER);
        let back = project.answer(
            &amber,
            &brief(&project.billing)
                .replace("\"sources\":[]", &format!("\"sources\":[\"{entry}\"]")),
        );
        let refusal = rejected(&back)
            .failed_tests
            .iter()
            .find(|check| check.name == "sources")
            .expect("the sources check");
        let message = &refusal.message;
        assert!(message.contains(entry), "{message}");
        for form in FORMS {
            assert!(message.contains(form), "`{form}` missing from: {message}");
        }
    }
}

#[test]
fn amber_is_told_what_sources_accepts_and_that_it_may_be_empty() {
    let file = create_feature_definition(&CreationModels {
        amber: model(),
        compass: model(),
        prumo: model(),
        sextant: model(),
    });
    let instructions = &file.agents[0].instructions;
    assert!(instructions.contains("`sources`"), "{instructions}");
    for form in FORMS {
        assert!(instructions.contains(form), "`{form}` missing");
    }
    assert!(
        instructions.contains("developer's request is not a source"),
        "{instructions}"
    );
}

fn model() -> crate::persistence_service::pipeline_defaults::DefaultAgentChoice {
    crate::persistence_service::pipeline_defaults::DefaultAgentChoice {
        backend: "codex".into(),
        model: "gpt-5".into(),
    }
}
