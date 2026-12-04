use std::collections::HashMap;
use std::path::Path;

use crate::coordinates::{
    CoordinateError, CoordinateErrorCode, CoordinateSlot, CoordinateSpec, CoordinateState,
    CoordinatesConfig, EditCoordinateSource, StarState, aggregate_star_state,
    default_coordinates_config,
};
use crate::observatory::{Star, StarRevisionBase, callout_coordinate_specs};

use super::{HumanEditError, HumanEditErrorCode, ValidStarSnapshot, human_edit_error};

pub(super) struct HumanCoordinateSources<'a> {
    root: &'a Path,
    config: CoordinatesConfig,
    sources: HashMap<String, EditCoordinateSource>,
}

impl<'a> HumanCoordinateSources<'a> {
    pub(super) fn new(root: &'a Path) -> Self {
        Self {
            root,
            config: default_coordinates_config(),
            sources: HashMap::new(),
        }
    }

    pub(super) fn check_safety(&mut self, callout: &str) -> Result<(), HumanEditError> {
        #[cfg(test)]
        super::invoke_prepared_edit_hook(super::HumanEditCheckpoint::Code);
        for (_, spec) in callout_coordinate_specs(callout) {
            if let CoordinateSpec::Concrete { path, fp, .. } = spec {
                let file = self.sources.entry(path.clone()).or_insert_with(|| {
                    EditCoordinateSource::capture(self.root, &path, &self.config)
                });
                file.check_safety(&fp, &self.config)
                    .map_err(map_coordinate_error)?;
            }
        }
        Ok(())
    }

    pub(super) fn star_state(
        &mut self,
        star: &Star,
        previous: Option<&ValidStarSnapshot>,
        published_base: Option<&StarRevisionBase>,
    ) -> Result<StarState, HumanEditError> {
        let previous_base = previous.map(|snapshot| &snapshot.base).or(published_base);
        let unchanged = previous_base == Some(&star.base);
        let previous_coordinates = previous
            .filter(|_| !unchanged)
            .map(|snapshot| callout_coordinate_specs(&snapshot.raw_callout))
            .unwrap_or_default();

        let primary = star
            .primary_coordinate
            .iter()
            .map(|spec| (CoordinateSlot::Primary, spec));
        let secondary = star
            .also
            .iter()
            .enumerate()
            .map(|(index, spec)| (CoordinateSlot::Also(index), spec));
        let mut states = Vec::new();
        for (slot, spec) in primary.chain(secondary) {
            let CoordinateSpec::Concrete { path, symbol, fp } = spec else {
                states.push(CoordinateState::Pending);
                continue;
            };
            let file = self
                .sources
                .entry(path.clone())
                .or_insert_with(|| EditCoordinateSource::capture(self.root, path, &self.config));
            file.check_safety(fp, &self.config)
                .map_err(map_coordinate_error)?;
            let relocate = unchanged
                || previous_coordinates
                    .iter()
                    .any(|(old_slot, old_spec)| *old_slot == slot && old_spec == spec);
            let state = file
                .coordinate_state(symbol.as_deref(), fp, &self.config, relocate, unchanged)
                .map_err(map_coordinate_error)?;
            states.push(state);
        }
        Ok(aggregate_star_state(false, false, &states))
    }

    pub(super) fn matches_checkout(&self) -> bool {
        self.sources
            .iter()
            .all(|(path, source)| source.matches(self.root, path))
    }
}

fn map_coordinate_error(error: CoordinateError) -> HumanEditError {
    use CoordinateErrorCode as Coordinate;
    use HumanEditErrorCode as Human;
    let code = match error.code {
        Coordinate::InvalidCoordinates => Human::InvalidCoordinates,
        Coordinate::FpForbiddenFile => Human::FpForbiddenFile,
        Coordinate::FpShape => Human::FpShape,
        Coordinate::FpNotFound => Human::FpNotFound,
        Coordinate::FpNotUnique => Human::FpNotUnique,
        Coordinate::SymbolNotFound => Human::SymbolNotFound,
        Coordinate::FpSecret => Human::FpSecret,
        Coordinate::SanitizationFailed => Human::SanitizationFailed,
        Coordinate::StarConflict => Human::HumanEditChanged,
        Coordinate::UnknownStar => Human::UnknownStar,
        Coordinate::ObservatoryIoError => Human::ObservatoryIoError,
    };
    human_edit_error(code, &error.message)
}
