use parcel_clearinghouse::packing::*;
#[test]
fn insert_length_worked_example() {
    let request = InsertLength {
        inside_mm: 400,
        cushion_mm: 25,
    };
    assert_eq!(request.evaluate(), Ok(350));
}

#[test]
fn insert_length_inside_mm_lower_limit() {
    let request = InsertLength {
        inside_mm: 30,
        cushion_mm: 25,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn insert_length_inside_mm_upper_limit() {
    let request = InsertLength {
        inside_mm: 1800,
        cushion_mm: 25,
    };
    assert_eq!(request.evaluate(), Ok(1750));
}

#[test]
fn insert_length_inside_mm_below_minimum() {
    let request = InsertLength {
        inside_mm: 29,
        cushion_mm: 25,
    };
    assert_eq!(
        request.evaluate(),
        Err(InsertLengthError::InsideMmOutsideRange)
    );
}

#[test]
fn insert_length_inside_mm_above_maximum() {
    let request = InsertLength {
        inside_mm: 1801,
        cushion_mm: 25,
    };
    assert_eq!(
        request.evaluate(),
        Err(InsertLengthError::InsideMmOutsideRange)
    );
}

#[test]
fn insert_length_cushion_mm_lower_limit() {
    let request = InsertLength {
        inside_mm: 400,
        cushion_mm: 0,
    };
    assert_eq!(request.evaluate(), Ok(400));
}

#[test]
fn insert_length_cushion_mm_upper_limit() {
    let request = InsertLength {
        inside_mm: 400,
        cushion_mm: 120,
    };
    assert_eq!(request.evaluate(), Ok(160));
}

#[test]
fn insert_length_cushion_mm_below_minimum() {
    let request = InsertLength {
        inside_mm: 400,
        cushion_mm: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(InsertLengthError::CushionMmOutsideRange)
    );
}

#[test]
fn insert_length_cushion_mm_above_maximum() {
    let request = InsertLength {
        inside_mm: 400,
        cushion_mm: 121,
    };
    assert_eq!(
        request.evaluate(),
        Err(InsertLengthError::CushionMmOutsideRange)
    );
}

#[test]
fn tape_budget_worked_example() {
    let request = TapeBudget {
        seam_mm: 200,
        overlap_mm: 20,
        strips: 2,
    };
    assert_eq!(request.evaluate(), Ok(480));
}

#[test]
fn tape_budget_seam_mm_lower_limit() {
    let request = TapeBudget {
        seam_mm: 10,
        overlap_mm: 20,
        strips: 2,
    };
    assert_eq!(request.evaluate(), Ok(100));
}

#[test]
fn tape_budget_seam_mm_upper_limit() {
    let request = TapeBudget {
        seam_mm: 2000,
        overlap_mm: 20,
        strips: 2,
    };
    assert_eq!(request.evaluate(), Ok(4080));
}

#[test]
fn tape_budget_seam_mm_below_minimum() {
    let request = TapeBudget {
        seam_mm: 9,
        overlap_mm: 20,
        strips: 2,
    };
    assert_eq!(request.evaluate(), Err(TapeBudgetError::SeamMmOutsideRange));
}

#[test]
fn tape_budget_seam_mm_above_maximum() {
    let request = TapeBudget {
        seam_mm: 2001,
        overlap_mm: 20,
        strips: 2,
    };
    assert_eq!(request.evaluate(), Err(TapeBudgetError::SeamMmOutsideRange));
}

#[test]
fn tape_budget_overlap_mm_lower_limit() {
    let request = TapeBudget {
        seam_mm: 200,
        overlap_mm: 5,
        strips: 2,
    };
    assert_eq!(request.evaluate(), Ok(420));
}

#[test]
fn tape_budget_overlap_mm_upper_limit() {
    let request = TapeBudget {
        seam_mm: 200,
        overlap_mm: 120,
        strips: 2,
    };
    assert_eq!(request.evaluate(), Ok(880));
}

#[test]
fn tape_budget_overlap_mm_below_minimum() {
    let request = TapeBudget {
        seam_mm: 200,
        overlap_mm: 4,
        strips: 2,
    };
    assert_eq!(
        request.evaluate(),
        Err(TapeBudgetError::OverlapMmOutsideRange)
    );
}

#[test]
fn tape_budget_overlap_mm_above_maximum() {
    let request = TapeBudget {
        seam_mm: 200,
        overlap_mm: 121,
        strips: 2,
    };
    assert_eq!(
        request.evaluate(),
        Err(TapeBudgetError::OverlapMmOutsideRange)
    );
}

#[test]
fn tape_budget_strips_lower_limit() {
    let request = TapeBudget {
        seam_mm: 200,
        overlap_mm: 20,
        strips: 1,
    };
    assert_eq!(request.evaluate(), Ok(240));
}

#[test]
fn tape_budget_strips_upper_limit() {
    let request = TapeBudget {
        seam_mm: 200,
        overlap_mm: 20,
        strips: 6,
    };
    assert_eq!(request.evaluate(), Ok(1440));
}

#[test]
fn tape_budget_strips_below_minimum() {
    let request = TapeBudget {
        seam_mm: 200,
        overlap_mm: 20,
        strips: 0,
    };
    assert_eq!(request.evaluate(), Err(TapeBudgetError::StripsOutsideRange));
}

#[test]
fn tape_budget_strips_above_maximum() {
    let request = TapeBudget {
        seam_mm: 200,
        overlap_mm: 20,
        strips: 7,
    };
    assert_eq!(request.evaluate(), Err(TapeBudgetError::StripsOutsideRange));
}

#[test]
fn sheet_count_worked_example() {
    let request = SheetCount {
        surface_cm2: 2100,
        sheet_cm2: 400,
    };
    assert_eq!(request.evaluate(), Ok(6));
}

#[test]
fn sheet_count_surface_cm2_lower_limit() {
    let request = SheetCount {
        surface_cm2: 1,
        sheet_cm2: 400,
    };
    assert_eq!(request.evaluate(), Ok(1));
}

#[test]
fn sheet_count_surface_cm2_upper_limit() {
    let request = SheetCount {
        surface_cm2: 25000,
        sheet_cm2: 400,
    };
    assert_eq!(request.evaluate(), Ok(63));
}

#[test]
fn sheet_count_surface_cm2_below_minimum() {
    let request = SheetCount {
        surface_cm2: 0,
        sheet_cm2: 400,
    };
    assert_eq!(
        request.evaluate(),
        Err(SheetCountError::SurfaceCm2OutsideRange)
    );
}

#[test]
fn sheet_count_surface_cm2_above_maximum() {
    let request = SheetCount {
        surface_cm2: 25001,
        sheet_cm2: 400,
    };
    assert_eq!(
        request.evaluate(),
        Err(SheetCountError::SurfaceCm2OutsideRange)
    );
}

#[test]
fn sheet_count_sheet_cm2_lower_limit() {
    let request = SheetCount {
        surface_cm2: 2100,
        sheet_cm2: 25,
    };
    assert_eq!(request.evaluate(), Ok(84));
}

#[test]
fn sheet_count_sheet_cm2_upper_limit() {
    let request = SheetCount {
        surface_cm2: 2100,
        sheet_cm2: 1200,
    };
    assert_eq!(request.evaluate(), Ok(2));
}

#[test]
fn sheet_count_sheet_cm2_below_minimum() {
    let request = SheetCount {
        surface_cm2: 2100,
        sheet_cm2: 24,
    };
    assert_eq!(
        request.evaluate(),
        Err(SheetCountError::SheetCm2OutsideRange)
    );
}

#[test]
fn sheet_count_sheet_cm2_above_maximum() {
    let request = SheetCount {
        surface_cm2: 2100,
        sheet_cm2: 1201,
    };
    assert_eq!(
        request.evaluate(),
        Err(SheetCountError::SheetCm2OutsideRange)
    );
}

#[test]
fn stack_height_worked_example() {
    let request = StackHeight {
        layers: 3,
        item_mm: 80,
        divider_mm: 5,
    };
    assert_eq!(request.evaluate(), Ok(250));
}

#[test]
fn stack_height_layers_lower_limit() {
    let request = StackHeight {
        layers: 1,
        item_mm: 80,
        divider_mm: 5,
    };
    assert_eq!(request.evaluate(), Ok(80));
}

#[test]
fn stack_height_layers_upper_limit() {
    let request = StackHeight {
        layers: 24,
        item_mm: 80,
        divider_mm: 5,
    };
    assert_eq!(request.evaluate(), Ok(2035));
}

#[test]
fn stack_height_layers_below_minimum() {
    let request = StackHeight {
        layers: 0,
        item_mm: 80,
        divider_mm: 5,
    };
    assert_eq!(
        request.evaluate(),
        Err(StackHeightError::LayersOutsideRange)
    );
}

#[test]
fn stack_height_layers_above_maximum() {
    let request = StackHeight {
        layers: 25,
        item_mm: 80,
        divider_mm: 5,
    };
    assert_eq!(
        request.evaluate(),
        Err(StackHeightError::LayersOutsideRange)
    );
}

#[test]
fn stack_height_item_mm_lower_limit() {
    let request = StackHeight {
        layers: 3,
        item_mm: 1,
        divider_mm: 5,
    };
    assert_eq!(request.evaluate(), Ok(13));
}

#[test]
fn stack_height_item_mm_upper_limit() {
    let request = StackHeight {
        layers: 3,
        item_mm: 500,
        divider_mm: 5,
    };
    assert_eq!(request.evaluate(), Ok(1510));
}

#[test]
fn stack_height_item_mm_below_minimum() {
    let request = StackHeight {
        layers: 3,
        item_mm: 0,
        divider_mm: 5,
    };
    assert_eq!(
        request.evaluate(),
        Err(StackHeightError::ItemMmOutsideRange)
    );
}

#[test]
fn stack_height_item_mm_above_maximum() {
    let request = StackHeight {
        layers: 3,
        item_mm: 501,
        divider_mm: 5,
    };
    assert_eq!(
        request.evaluate(),
        Err(StackHeightError::ItemMmOutsideRange)
    );
}

#[test]
fn stack_height_divider_mm_lower_limit() {
    let request = StackHeight {
        layers: 3,
        item_mm: 80,
        divider_mm: 0,
    };
    assert_eq!(request.evaluate(), Ok(240));
}

#[test]
fn stack_height_divider_mm_upper_limit() {
    let request = StackHeight {
        layers: 3,
        item_mm: 80,
        divider_mm: 25,
    };
    assert_eq!(request.evaluate(), Ok(290));
}

#[test]
fn stack_height_divider_mm_below_minimum() {
    let request = StackHeight {
        layers: 3,
        item_mm: 80,
        divider_mm: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(StackHeightError::DividerMmOutsideRange)
    );
}

#[test]
fn stack_height_divider_mm_above_maximum() {
    let request = StackHeight {
        layers: 3,
        item_mm: 80,
        divider_mm: 26,
    };
    assert_eq!(
        request.evaluate(),
        Err(StackHeightError::DividerMmOutsideRange)
    );
}

#[test]
fn void_volume_worked_example() {
    let request = VoidVolume {
        box_litres: 60,
        item_litres: 34,
    };
    assert_eq!(request.evaluate(), Ok(26));
}

#[test]
fn void_volume_box_litres_lower_limit() {
    let request = VoidVolume {
        box_litres: 1,
        item_litres: 34,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn void_volume_box_litres_upper_limit() {
    let request = VoidVolume {
        box_litres: 500,
        item_litres: 34,
    };
    assert_eq!(request.evaluate(), Ok(466));
}

#[test]
fn void_volume_box_litres_below_minimum() {
    let request = VoidVolume {
        box_litres: 0,
        item_litres: 34,
    };
    assert_eq!(
        request.evaluate(),
        Err(VoidVolumeError::BoxLitresOutsideRange)
    );
}

#[test]
fn void_volume_box_litres_above_maximum() {
    let request = VoidVolume {
        box_litres: 501,
        item_litres: 34,
    };
    assert_eq!(
        request.evaluate(),
        Err(VoidVolumeError::BoxLitresOutsideRange)
    );
}

#[test]
fn void_volume_item_litres_lower_limit() {
    let request = VoidVolume {
        box_litres: 60,
        item_litres: 0,
    };
    assert_eq!(request.evaluate(), Ok(60));
}

#[test]
fn void_volume_item_litres_upper_limit() {
    let request = VoidVolume {
        box_litres: 60,
        item_litres: 500,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn void_volume_item_litres_below_minimum() {
    let request = VoidVolume {
        box_litres: 60,
        item_litres: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(VoidVolumeError::ItemLitresOutsideRange)
    );
}

#[test]
fn void_volume_item_litres_above_maximum() {
    let request = VoidVolume {
        box_litres: 60,
        item_litres: 501,
    };
    assert_eq!(
        request.evaluate(),
        Err(VoidVolumeError::ItemLitresOutsideRange)
    );
}
