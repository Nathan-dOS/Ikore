use std::path::Path;

use sha2::{Digest, Sha256};

use crate::observatory::{self, Star, StarId, StarRevisionBase};

use super::{
    CoordinateError, CoordinateErrorCode as Code, CoordinateSlot, CoordinateSpec, CoordinateState,
    SourceFile, SymbolUpdateSelection, default_coordinates_config, error, fingerprints, resolution,
    validate_fp_shape,
};

pub(super) fn apply(
    root: &Path,
    constellation_path: &str,
    star_id: &StarId,
    expected_base: &StarRevisionBase,
    selection: Option<&SymbolUpdateSelection>,
) -> Result<StarRevisionBase, CoordinateError> {
    let snapshot = observatory::load_observatory_snapshot(root)?;
    let star = snapshot
        .constellations
        .iter()
        .find(|note| note.relative_path == constellation_path)
        .and_then(|note| note.stars.iter().find(|star| &star.id == star_id))
        .ok_or_else(|| error(Code::UnknownStar))?;
    if &star.base != expected_base {
        return Err(error(Code::StarConflict));
    }
    let mut prepared = if let Some(selection) = selection {
        let spec = selected_coordinate(star, selection.slot)
            .ok_or_else(|| error(Code::InvalidCoordinates))?;
        vec![prepare(root, selection.slot, spec)?]
    } else {
        let mut updates = Vec::new();
        let primary = star
            .primary_coordinate
            .iter()
            .map(|spec| (CoordinateSlot::Primary, spec));
        let secondary = star
            .also
            .iter()
            .enumerate()
            .map(|(index, spec)| (CoordinateSlot::Also(index), spec));
        for (slot, spec) in primary.chain(secondary) {
            if matches!(spec, CoordinateSpec::Concrete { .. }) {
                match prepare(root, slot, spec) {
                    Ok(update) if update.changed => updates.push(update),
                    Ok(_) => {}
                    Err(err)
                        if matches!(
                            err.code,
                            Code::FpNotFound
                                | Code::FpNotUnique
                                | Code::FpForbiddenFile
                                | Code::FpShape
                                | Code::FpSecret
                        ) => {}
                    Err(err) => return Err(err),
                }
            }
        }
        updates
    };

    if prepared.len() > 1 {
        return Err(error(Code::InvalidCoordinates));
    }
    let Some(update) = prepared.pop() else {
        return Ok(expected_base.clone());
    };
    if let Some(selection) = selection
        && selection.expected_resolved_symbol != update.symbol
    {
        return Err(error(Code::StarConflict));
    }
    if !update.changed {
        return Ok(expected_base.clone());
    }
    let check_source = || {
        let source = fingerprints::read_source(root, update.path)?;
        if Sha256::digest(source.as_bytes()) != update.source_digest {
            return Err(error(Code::StarConflict));
        }
        Ok(())
    };
    observatory::publish_coordinate_symbol_update(
        root,
        constellation_path,
        star_id,
        expected_base,
        super::CoordinateSymbolMutation {
            slot: update.slot,
            before: update.spec,
            symbol: update.symbol.as_deref(),
        },
        check_source,
    )
}

fn selected_coordinate(star: &Star, slot: CoordinateSlot) -> Option<&CoordinateSpec> {
    match slot {
        CoordinateSlot::Primary => star.primary_coordinate.as_ref(),
        CoordinateSlot::Also(index) => star.also.get(index),
    }
}

struct PreparedUpdate<'a> {
    slot: CoordinateSlot,
    spec: &'a CoordinateSpec,
    path: &'a str,
    symbol: Option<String>,
    changed: bool,
    source_digest: sha2::digest::Output<Sha256>,
}

fn prepare<'a>(
    root: &Path,
    slot: CoordinateSlot,
    spec: &'a CoordinateSpec,
) -> Result<PreparedUpdate<'a>, CoordinateError> {
    let CoordinateSpec::Concrete { path, symbol, fp } = spec else {
        return Err(error(Code::InvalidCoordinates));
    };
    let config = default_coordinates_config();
    fingerprints::checked_file(root, path)?;
    validate_fp_shape(fp, &config)?;
    let file = SourceFile::load(root, path, &config)?;
    let result = resolution::resolve(&file, symbol.as_deref(), fp, &config)?;
    if result.state != CoordinateState::Verified {
        let failure = file
            .checked_occurrence(fp, 0..file.source.len(), &config)
            .err()
            .unwrap_or_else(|| error(Code::FpNotFound));
        return Err(failure);
    }
    Ok(PreparedUpdate {
        slot,
        spec,
        path,
        symbol: result.resolved_symbol,
        changed: result.pending_symbol_update,
        source_digest: Sha256::digest(file.source.as_bytes()),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use crate::coordinates::{
        CoordinateErrorCode, CoordinateSlot, SymbolUpdateSelection, apply_selected_symbol_update,
        apply_symbol_update,
    };
    use crate::observatory::{self, ObservatorySnapshot, StarAuthor, StarMetadataRecord};

    const NOTE: &str = "billing/order.md";
    const OLD_RUST: &str = "crate::billing::Order::total";
    const NEW_RUST: &str = "crate::billing::order::Order::total";

    fn seed(root: &Path) -> (PathBuf, String, ObservatorySnapshot) {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        fs::create_dir_all(root.join("src/billing")).expect("code directory");
        fs::create_dir_all(root.join("observatory/billing")).expect("notes directory");
        fs::create_dir_all(root.join("observatory/.sky/stars")).expect("metadata directory");
        for path in ["observatory/sky.toml", "observatory/billing/decisions.md"] {
            fs::copy(fixtures.join(path), root.join(path)).expect("copy fixture note");
        }
        let python =
            fs::read_to_string(fixtures.join("code/src/billing/order.py")).expect("python fixture");
        fs::write(
            root.join("src/billing/order.py"),
            python.replace(
                "def test_total_includes_shipping",
                "def test_amount_includes_shipping",
            ),
        )
        .expect("rename Python symbol");
        fs::copy(
            fixtures.join("code/src/billing/order.rs"),
            root.join("src/billing/order.rs"),
        )
        .expect("Rust fixture");
        let note_path = root.join("observatory").join(NOTE);
        let raw =
            fs::read_to_string(fixtures.join("observatory").join(NOTE)).expect("fixture note");
        let note = raw.replace("\r\n", "\n").replace('\n', "\r\n").replace(
            &format!("symbol: `{OLD_RUST}`"),
            &format!("symbol:  ``{OLD_RUST}``  "),
        );
        fs::write(&note_path, &note).expect("seed CRLF note");
        let snapshot = observatory::load_observatory_snapshot(root).expect("parse notes");
        for star in snapshot.constellations.iter().flat_map(|note| &note.stars) {
            let metadata = StarMetadataRecord::Live {
                star_id: star.id.clone(),
                constellation_id: star.constellation_id.clone(),
                base: star.base.clone(),
                author: StarAuthor::Agent,
                origin_pulse: Some("original-pulse".to_owned()),
                last_pulse: Some("previous-pulse".to_owned()),
            };
            fs::write(
                root.join("observatory/.sky/stars")
                    .join(format!("{}.md", star.id.0)),
                observatory::render_star_metadata_file(&metadata),
            )
            .expect("seed live metadata");
        }
        (note_path, note, snapshot)
    }

    #[test]
    fn applies_only_the_selected_symbol_and_preserves_the_note_and_provenance() {
        let root = tempfile::tempdir().expect("checkout");
        let (note_path, before, snapshot) = seed(root.path());
        let star = snapshot
            .constellations
            .iter()
            .find(|note| note.relative_path == NOTE)
            .expect("billing note")
            .stars
            .iter()
            .find(|star| !star.also.is_empty())
            .expect("Star with secondary Coordinate");
        assert_eq!(
            apply_symbol_update(root.path(), NOTE, &star.id, &star.base)
                .unwrap_err()
                .code,
            CoordinateErrorCode::InvalidCoordinates
        );
        assert_eq!(fs::read_to_string(&note_path).unwrap(), before);

        let selected = SymbolUpdateSelection {
            slot: CoordinateSlot::Also(0),
            expected_resolved_symbol: Some(NEW_RUST.to_owned()),
        };
        let published =
            apply_selected_symbol_update(root.path(), NOTE, &star.id, &star.base, &selected)
                .expect("publish only secondary Coordinate");
        assert_ne!(published, star.base);
        assert_eq!(
            fs::read_to_string(&note_path).unwrap(),
            before.replace(&format!("``{OLD_RUST}``"), &format!("`{NEW_RUST}`"))
        );

        let metadata_path = root
            .path()
            .join("observatory/.sky/stars")
            .join(format!("{}.md", star.id.0));
        let metadata = observatory::parse_star_metadata_file(
            &star.id,
            &fs::read_to_string(metadata_path).unwrap(),
        )
        .expect("published live record");
        assert!(
            matches!(metadata, StarMetadataRecord::Live { base, author: StarAuthor::Agent, origin_pulse, last_pulse, .. }
            if base == published && origin_pulse.as_deref() == Some("original-pulse") && last_pulse.as_deref() == Some("previous-pulse"))
        );
        let result =
            apply_selected_symbol_update(root.path(), NOTE, &star.id, &star.base, &selected)
                .unwrap_err();
        assert_eq!(result.code, CoordinateErrorCode::StarConflict);
    }
}
