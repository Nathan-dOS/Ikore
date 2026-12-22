//! The agent's proposal limit is 12 per step. The app's own first layer, one Constellation per
//! Region, was held to it, and a full batch of 12 Stars never fit beside their Constellations.

use super::*;
use crate::pipeline_files::sky_matrix::{DefaultAgentRole, InitialSkyAccess, initial_sky_access};

#[test]
fn the_first_layer_covers_more_regions_than_an_agent_may_propose() {
    let repo = setup();
    for index in 0..14 {
        let folder = repo.root.join(format!("src/area{index:02}"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("rules.py"),
            format!("def area_{index:02}_rate(value):\n    return value * {index}\n"),
        )
        .unwrap();
    }
    git(&repo.root, &["add", "."]);
    git(&repo.root, &["commit", "-q", "-m", "areas"]);
    repo.app.ensure_project(&repo.project, &repo.root).unwrap();
    repo.consent();
    repo.limit(1);
    let id = repo.started(repo.service.load_the_rest(&repo.project, true).unwrap());
    sample(&repo);
    repo.service.confirm_project_charge(&id).unwrap();

    assert!(repo.advance(), "{:?}", repo.charge().pause_reason);

    assert_eq!(repo.charge().state, ChargeState::Layer2);
}

#[test]
fn a_full_batch_fits_one_step_with_a_constellation_for_each_star() {
    let InitialSkyAccess::Grant(grant) = initial_sky_access(DefaultAgentRole::SkyChart) else {
        panic!("the chart has Sky access");
    };
    let batch = i64::from(crate::persistence_service::sky_chart::DEFAULT_MAX_SYMBOLS);
    assert!(
        grant.proposal_limit >= Some(2 * batch),
        "{:?}",
        grant.proposal_limit
    );
}
