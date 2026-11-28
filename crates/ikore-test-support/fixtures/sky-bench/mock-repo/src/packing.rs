fn ceil_div(numerator: i64, denominator: i64) -> i64 {
    numerator / denominator + i64::from(numerator % denominator != 0)
}

/// Two opposing cushions reduce the usable internal span for a rigid insert, and an overlap leaves zero clearance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InsertLength {
    pub inside_mm: i64,
    pub cushion_mm: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertLengthError {
    InsideMmOutsideRange,
    CushionMmOutsideRange,
}

impl InsertLength {
    pub fn evaluate(self) -> Result<i64, InsertLengthError> {
        let Self {
            inside_mm,
            cushion_mm,
        } = self;
        if !(30..=1800).contains(&inside_mm) {
            return Err(InsertLengthError::InsideMmOutsideRange);
        }
        if !(0..=120).contains(&cushion_mm) {
            return Err(InsertLengthError::CushionMmOutsideRange);
        }
        Ok(std::cmp::max(0, inside_mm - 2 * cushion_mm))
    }
}

/// A sealing strip spans one seam and folds beyond both ends before the sealer multiplies by the number of parallel strips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TapeBudget {
    pub seam_mm: i64,
    pub overlap_mm: i64,
    pub strips: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapeBudgetError {
    SeamMmOutsideRange,
    OverlapMmOutsideRange,
    StripsOutsideRange,
}

impl TapeBudget {
    pub fn evaluate(self) -> Result<i64, TapeBudgetError> {
        let Self {
            seam_mm,
            overlap_mm,
            strips,
        } = self;
        if !(10..=2000).contains(&seam_mm) {
            return Err(TapeBudgetError::SeamMmOutsideRange);
        }
        if !(5..=120).contains(&overlap_mm) {
            return Err(TapeBudgetError::OverlapMmOutsideRange);
        }
        if !(1..=6).contains(&strips) {
            return Err(TapeBudgetError::StripsOutsideRange);
        }
        Ok((seam_mm + 2 * overlap_mm) * strips)
    }
}

/// The wrapping bench opens a final whole sheet even when the remaining face area would use only a corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SheetCount {
    pub surface_cm2: i64,
    pub sheet_cm2: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetCountError {
    SurfaceCm2OutsideRange,
    SheetCm2OutsideRange,
}

impl SheetCount {
    pub fn evaluate(self) -> Result<i64, SheetCountError> {
        let Self {
            surface_cm2,
            sheet_cm2,
        } = self;
        if !(1..=25000).contains(&surface_cm2) {
            return Err(SheetCountError::SurfaceCm2OutsideRange);
        }
        if !(25..=1200).contains(&sheet_cm2) {
            return Err(SheetCountError::SheetCm2OutsideRange);
        }
        Ok(ceil_div(surface_cm2, sheet_cm2))
    }
}

/// A divider separates adjacent layers but is absent above the top layer and below the bottom one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackHeight {
    pub layers: i64,
    pub item_mm: i64,
    pub divider_mm: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackHeightError {
    LayersOutsideRange,
    ItemMmOutsideRange,
    DividerMmOutsideRange,
}

impl StackHeight {
    pub fn evaluate(self) -> Result<i64, StackHeightError> {
        let Self {
            layers,
            item_mm,
            divider_mm,
        } = self;
        if !(1..=24).contains(&layers) {
            return Err(StackHeightError::LayersOutsideRange);
        }
        if !(1..=500).contains(&item_mm) {
            return Err(StackHeightError::ItemMmOutsideRange);
        }
        if !(0..=25).contains(&divider_mm) {
            return Err(StackHeightError::DividerMmOutsideRange);
        }
        Ok(layers * item_mm + (layers - 1) * divider_mm)
    }
}

/// The fill dispenser quotes only empty litres left inside a selected carton and emits zero if the item already occupies all its space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoidVolume {
    pub box_litres: i64,
    pub item_litres: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoidVolumeError {
    BoxLitresOutsideRange,
    ItemLitresOutsideRange,
}

impl VoidVolume {
    pub fn evaluate(self) -> Result<i64, VoidVolumeError> {
        let Self {
            box_litres,
            item_litres,
        } = self;
        if !(1..=500).contains(&box_litres) {
            return Err(VoidVolumeError::BoxLitresOutsideRange);
        }
        if !(0..=500).contains(&item_litres) {
            return Err(VoidVolumeError::ItemLitresOutsideRange);
        }
        Ok(std::cmp::max(0, box_litres - item_litres))
    }
}

use crate::weighing::MassSlip;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedCarton {
    pub number: usize,
    pub references: Vec<String>,
    pub net_grams: i64,
    pub unused_litres: u32,
}

pub fn nest(
    items: &[(MassSlip, u32)],
    capacity: u32,
    mass_limit: i64,
) -> Option<Vec<PackedCarton>> {
    let mut by_volume: Vec<_> = items.iter().collect();
    by_volume.sort_by_key(|(slip, litres)| (std::cmp::Reverse(*litres), &slip.reference));
    let mut cartons = Vec::<PackedCarton>::new();
    for (slip, litres) in by_volume {
        if *litres == 0 || *litres > capacity || slip.physical_grams > mass_limit {
            return None;
        }
        let position = cartons
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                c.unused_litres >= *litres && c.net_grams + slip.physical_grams <= mass_limit
            })
            .min_by_key(|(_, c)| (c.unused_litres, c.number))
            .map(|(i, _)| i);
        let number = position.unwrap_or_else(|| {
            let number = cartons.len();
            cartons.push(PackedCarton {
                number,
                references: Vec::new(),
                net_grams: 0,
                unused_litres: capacity,
            });
            number
        });
        let chosen = &mut cartons[number];
        chosen.unused_litres -= litres;
        chosen.net_grams += slip.physical_grams;
        chosen.references.push(slip.reference.clone());
    }
    Some(cartons)
}

#[test]
fn best_fit_shares_a_carton_only_when_mass_and_volume_fit() {
    let lot = |id: &str, weight| MassSlip {
        reference: id.into(),
        physical_grams: weight,
        chargeable_grams: weight,
    };
    let packed = nest(
        &[(lot("J", 200), 2), (lot("A", 900), 8), (lot("F", 100), 2)],
        10,
        1000,
    )
    .unwrap();
    assert_eq!(packed[0].references, ["A", "F"]);
    assert_eq!(packed[1].references, ["J"]);
}
