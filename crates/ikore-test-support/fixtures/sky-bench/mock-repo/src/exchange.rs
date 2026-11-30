//! Text protocol for the regional clearing terminals. A request names a rule and
//! supplies named signed decimals. A dispatch can bind an earlier result by reference.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    EmptyCommand,
    InvalidName(String),
    MissingOperand(&'static str),
    ExtraOperand(String),
    DuplicateOperand(String),
    BadInteger(String),
    UnknownRule(String),
    OutOfRange {
        rule: &'static str,
        field: &'static str,
    },
    UnknownBinding(String),
    DuplicateBinding(String),
    CyclicBindings(Vec<String>),
}

impl fmt::Display for Fault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fault::EmptyCommand => write!(formatter, "empty command"),
            Fault::InvalidName(value) => write!(formatter, "invalid name {value}"),
            Fault::MissingOperand(name) => write!(formatter, "missing operand {name}"),
            Fault::ExtraOperand(name) => write!(formatter, "unexpected operand {name}"),
            Fault::DuplicateOperand(name) => write!(formatter, "operand {name} occurs twice"),
            Fault::BadInteger(value) => write!(formatter, "invalid signed integer {value}"),
            Fault::UnknownRule(rule) => write!(formatter, "unknown clearing rule {rule}"),
            Fault::OutOfRange { rule, field } => {
                write!(formatter, "{rule}: {field} outside its wire range")
            }
            Fault::UnknownBinding(key) => write!(formatter, "undefined result {key}"),
            Fault::DuplicateBinding(key) => write!(formatter, "result {key} already exists"),
            Fault::CyclicBindings(keys) => {
                write!(formatter, "unresolved dependencies: {}", keys.join(", "))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operand {
    Value(i64),
    Reference(String),
}

fn valid_name(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes.next().is_some_and(|c| c.is_ascii_alphabetic())
        && bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

impl Operand {
    fn parse(token: &str) -> Result<Self, Fault> {
        if let Some(key) = token.strip_prefix('$') {
            if !valid_name(key) {
                return Err(Fault::InvalidName(key.to_owned()));
            }
            Ok(Self::Reference(key.to_owned()))
        } else {
            token
                .parse()
                .map(Operand::Value)
                .map_err(|_| Fault::BadInteger(token.to_owned()))
        }
    }

    fn resolve(&self, published: &BTreeMap<String, i64>) -> Result<i64, Fault> {
        match self {
            Operand::Value(value) => Ok(*value),
            Operand::Reference(key) => published
                .get(key)
                .copied()
                .ok_or_else(|| Fault::UnknownBinding(key.clone())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub binding: String,
    pub rule: String,
    pub operands: BTreeMap<String, Operand>,
}

impl Command {
    pub fn parse(line: &str) -> Result<Self, Fault> {
        let (binding, request) = line.split_once(':').ok_or(Fault::EmptyCommand)?;
        let binding = binding.trim();
        if !valid_name(binding) {
            return Err(Fault::InvalidName(binding.to_owned()));
        }
        let mut tokens = request.split_whitespace();
        let rule = tokens.next().ok_or(Fault::EmptyCommand)?;
        let (department, operation) = rule
            .split_once('/')
            .ok_or_else(|| Fault::InvalidName(rule.into()))?;
        if !valid_name(department) || !valid_name(operation) {
            return Err(Fault::InvalidName(rule.into()));
        }
        let mut operands = BTreeMap::new();
        for field in tokens {
            let (key, value) = field
                .split_once('=')
                .ok_or_else(|| Fault::InvalidName(field.into()))?;
            if !valid_name(key) {
                return Err(Fault::InvalidName(key.into()));
            }
            if operands
                .insert(key.to_owned(), Operand::parse(value)?)
                .is_some()
            {
                return Err(Fault::DuplicateOperand(key.into()));
            }
        }
        Ok(Self {
            binding: binding.into(),
            rule: rule.into(),
            operands,
        })
    }

    fn dependencies(&self) -> impl Iterator<Item = &str> {
        self.operands.values().filter_map(|operand| match operand {
            Operand::Reference(key) => Some(key.as_str()),
            Operand::Value(_) => None,
        })
    }

    pub fn execute(&self, earlier: &BTreeMap<String, i64>) -> Result<i64, Fault> {
        let mut args: BTreeMap<_, _> = self
            .operands
            .iter()
            .map(|(key, operand)| Ok((key.as_str(), operand.resolve(earlier)?)))
            .collect::<Result<_, Fault>>()?;
        let value = evaluate(&self.rule, &mut args)?;
        if let Some(extra) = args.keys().next() {
            return Err(Fault::ExtraOperand((*extra).to_owned()));
        }
        Ok(value)
    }
}

fn field(args: &mut BTreeMap<&str, i64>, key: &'static str) -> Result<i64, Fault> {
    args.remove(key).ok_or(Fault::MissingOperand(key))
}

pub fn publish(
    script: &str,
    prior: &BTreeMap<String, i64>,
) -> Result<BTreeMap<String, i64>, Fault> {
    let mut commands = BTreeMap::new();
    for line in script
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let request = Command::parse(line)?;
        if prior.contains_key(&request.binding) || commands.contains_key(&request.binding) {
            return Err(Fault::DuplicateBinding(request.binding));
        }
        commands.insert(request.binding.clone(), request);
    }
    let mut waiting = BTreeMap::<String, BTreeSet<String>>::new();
    let mut followers = BTreeMap::<String, BTreeSet<String>>::new();
    let mut ready = BTreeSet::new();
    for (key, command) in &commands {
        let mut dependencies = BTreeSet::new();
        for other in command.dependencies() {
            if prior.contains_key(other) {
                continue;
            }
            if !commands.contains_key(other) {
                return Err(Fault::UnknownBinding(other.to_owned()));
            }
            dependencies.insert(other.to_owned());
            followers
                .entry(other.to_owned())
                .or_default()
                .insert(key.clone());
        }
        if dependencies.is_empty() {
            ready.insert(key.clone());
        }
        waiting.insert(key.clone(), dependencies);
    }
    let mut committed = prior.clone();
    while let Some(key) = ready.pop_first() {
        let command = commands.remove(&key).expect("scheduled request exists");
        let result = command.execute(&committed)?;
        committed.insert(key.clone(), result);
        for child in followers.remove(&key).into_iter().flatten() {
            let required = waiting.get_mut(&child).expect("dependent request exists");
            required.remove(&key);
            if required.is_empty() {
                ready.insert(child);
            }
        }
    }
    if !commands.is_empty() {
        return Err(Fault::CyclicBindings(commands.into_keys().collect()));
    }
    Ok(committed)
}

fn evaluate(rule: &str, args: &mut BTreeMap<&str, i64>) -> Result<i64, Fault> {
    match rule {
        "intake/reservation_expiry" => {
            use crate::intake::{ReservationExpiry, ReservationExpiryError};
            let request = ReservationExpiry {
                opened_minute: field(args, "opened_minute")?,
                hold_minutes: field(args, "hold_minutes")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    ReservationExpiryError::OpenedMinuteOutsideRange => "opened_minute",
                    ReservationExpiryError::HoldMinutesOutsideRange => "hold_minutes",
                };
                Fault::OutOfRange {
                    rule: "intake/reservation_expiry",
                    field,
                }
            })
        }
        "intake/label_rolls" => {
            use crate::intake::{LabelRolls, LabelRollsError};
            let request = LabelRolls {
                shipments: field(args, "shipments")?,
                labels_per_roll: field(args, "labels_per_roll")?,
                spare_labels: field(args, "spare_labels")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    LabelRollsError::ShipmentsOutsideRange => "shipments",
                    LabelRollsError::LabelsPerRollOutsideRange => "labels_per_roll",
                    LabelRollsError::SpareLabelsOutsideRange => "spare_labels",
                };
                Fault::OutOfRange {
                    rule: "intake/label_rolls",
                    field,
                }
            })
        }
        "intake/counter_staff" => {
            use crate::intake::{CounterStaff, CounterStaffError};
            let request = CounterStaff {
                walk_ins: field(args, "walk_ins")?,
                appointments: field(args, "appointments")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    CounterStaffError::WalkInsOutsideRange => "walk_ins",
                    CounterStaffError::AppointmentsOutsideRange => "appointments",
                };
                Fault::OutOfRange {
                    rule: "intake/counter_staff",
                    field,
                }
            })
        }
        "intake/open_places" => {
            use crate::intake::{OpenPlaces, OpenPlacesError};
            let request = OpenPlaces {
                bay_quota: field(args, "bay_quota")?,
                booked: field(args, "booked")?,
                reserved: field(args, "reserved")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    OpenPlacesError::BayQuotaOutsideRange => "bay_quota",
                    OpenPlacesError::BookedOutsideRange => "booked",
                    OpenPlacesError::ReservedOutsideRange => "reserved",
                };
                Fault::OutOfRange {
                    rule: "intake/open_places",
                    field,
                }
            })
        }
        "intake/receipt_sequence" => {
            use crate::intake::{ReceiptSequence, ReceiptSequenceError};
            let request = ReceiptSequence {
                business_day: field(args, "business_day")?,
                ticket_index: field(args, "ticket_index")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    ReceiptSequenceError::BusinessDayOutsideRange => "business_day",
                    ReceiptSequenceError::TicketIndexOutsideRange => "ticket_index",
                };
                Fault::OutOfRange {
                    rule: "intake/receipt_sequence",
                    field,
                }
            })
        }
        "weighing/net_mass" => {
            use crate::weighing::{NetMass, NetMassError};
            let request = NetMass {
                gross_grams: field(args, "gross_grams")?,
                tare_grams: field(args, "tare_grams")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    NetMassError::GrossGramsOutsideRange => "gross_grams",
                    NetMassError::TareGramsOutsideRange => "tare_grams",
                };
                Fault::OutOfRange {
                    rule: "weighing/net_mass",
                    field,
                }
            })
        }
        "weighing/dimensional_mass" => {
            use crate::weighing::{DimensionalMass, DimensionalMassError};
            let request = DimensionalMass {
                length_cm: field(args, "length_cm")?,
                width_cm: field(args, "width_cm")?,
                height_cm: field(args, "height_cm")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    DimensionalMassError::LengthCmOutsideRange => "length_cm",
                    DimensionalMassError::WidthCmOutsideRange => "width_cm",
                    DimensionalMassError::HeightCmOutsideRange => "height_cm",
                };
                Fault::OutOfRange {
                    rule: "weighing/dimensional_mass",
                    field,
                }
            })
        }
        "weighing/scale_ticks" => {
            use crate::weighing::{ScaleTicks, ScaleTicksError};
            let request = ScaleTicks {
                raw_grams: field(args, "raw_grams")?,
                resolution: field(args, "resolution")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    ScaleTicksError::RawGramsOutsideRange => "raw_grams",
                    ScaleTicksError::ResolutionOutsideRange => "resolution",
                };
                Fault::OutOfRange {
                    rule: "weighing/scale_ticks",
                    field,
                }
            })
        }
        "weighing/drift_band" => {
            use crate::weighing::{DriftBand, DriftBandError};
            let request = DriftBand {
                last_check: field(args, "last_check")?,
                current_check: field(args, "current_check")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    DriftBandError::LastCheckOutsideRange => "last_check",
                    DriftBandError::CurrentCheckOutsideRange => "current_check",
                };
                Fault::OutOfRange {
                    rule: "weighing/drift_band",
                    field,
                }
            })
        }
        "weighing/sample_quorum" => {
            use crate::weighing::{SampleQuorum, SampleQuorumError};
            let request = SampleQuorum {
                requested: field(args, "requested")?,
                missing: field(args, "missing")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    SampleQuorumError::RequestedOutsideRange => "requested",
                    SampleQuorumError::MissingOutsideRange => "missing",
                };
                Fault::OutOfRange {
                    rule: "weighing/sample_quorum",
                    field,
                }
            })
        }
        "sorting/belt_distance" => {
            use crate::sorting::{BeltDistance, BeltDistanceError};
            let request = BeltDistance {
                motor_ticks: field(args, "motor_ticks")?,
                ticks_per_cm: field(args, "ticks_per_cm")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    BeltDistanceError::MotorTicksOutsideRange => "motor_ticks",
                    BeltDistanceError::TicksPerCmOutsideRange => "ticks_per_cm",
                };
                Fault::OutOfRange {
                    rule: "sorting/belt_distance",
                    field,
                }
            })
        }
        "sorting/chute_index" => {
            use crate::sorting::{ChuteIndex, ChuteIndexError};
            let request = ChuteIndex {
                aisle: field(args, "aisle")?,
                side: field(args, "side")?,
                level: field(args, "level")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    ChuteIndexError::AisleOutsideRange => "aisle",
                    ChuteIndexError::SideOutsideRange => "side",
                    ChuteIndexError::LevelOutsideRange => "level",
                };
                Fault::OutOfRange {
                    rule: "sorting/chute_index",
                    field,
                }
            })
        }
        "sorting/sweep_count" => {
            use crate::sorting::{SweepCount, SweepCountError};
            let request = SweepCount {
                pending_bins: field(args, "pending_bins")?,
                arms_online: field(args, "arms_online")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    SweepCountError::PendingBinsOutsideRange => "pending_bins",
                    SweepCountError::ArmsOnlineOutsideRange => "arms_online",
                };
                Fault::OutOfRange {
                    rule: "sorting/sweep_count",
                    field,
                }
            })
        }
        "sorting/jam_limit" => {
            use crate::sorting::{JamLimit, JamLimitError};
            let request = JamLimit {
                belt_speed: field(args, "belt_speed")?,
                spacing_cm: field(args, "spacing_cm")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    JamLimitError::BeltSpeedOutsideRange => "belt_speed",
                    JamLimitError::SpacingCmOutsideRange => "spacing_cm",
                };
                Fault::OutOfRange {
                    rule: "sorting/jam_limit",
                    field,
                }
            })
        }
        "sorting/reject_share" => {
            use crate::sorting::{RejectShare, RejectShareError};
            let request = RejectShare {
                diverted: field(args, "diverted")?,
                inspected: field(args, "inspected")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    RejectShareError::DivertedOutsideRange => "diverted",
                    RejectShareError::InspectedOutsideRange => "inspected",
                };
                Fault::OutOfRange {
                    rule: "sorting/reject_share",
                    field,
                }
            })
        }
        "packing/insert_length" => {
            use crate::packing::{InsertLength, InsertLengthError};
            let request = InsertLength {
                inside_mm: field(args, "inside_mm")?,
                cushion_mm: field(args, "cushion_mm")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    InsertLengthError::InsideMmOutsideRange => "inside_mm",
                    InsertLengthError::CushionMmOutsideRange => "cushion_mm",
                };
                Fault::OutOfRange {
                    rule: "packing/insert_length",
                    field,
                }
            })
        }
        "packing/tape_budget" => {
            use crate::packing::{TapeBudget, TapeBudgetError};
            let request = TapeBudget {
                seam_mm: field(args, "seam_mm")?,
                overlap_mm: field(args, "overlap_mm")?,
                strips: field(args, "strips")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    TapeBudgetError::SeamMmOutsideRange => "seam_mm",
                    TapeBudgetError::OverlapMmOutsideRange => "overlap_mm",
                    TapeBudgetError::StripsOutsideRange => "strips",
                };
                Fault::OutOfRange {
                    rule: "packing/tape_budget",
                    field,
                }
            })
        }
        "packing/sheet_count" => {
            use crate::packing::{SheetCount, SheetCountError};
            let request = SheetCount {
                surface_cm2: field(args, "surface_cm2")?,
                sheet_cm2: field(args, "sheet_cm2")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    SheetCountError::SurfaceCm2OutsideRange => "surface_cm2",
                    SheetCountError::SheetCm2OutsideRange => "sheet_cm2",
                };
                Fault::OutOfRange {
                    rule: "packing/sheet_count",
                    field,
                }
            })
        }
        "packing/stack_height" => {
            use crate::packing::{StackHeight, StackHeightError};
            let request = StackHeight {
                layers: field(args, "layers")?,
                item_mm: field(args, "item_mm")?,
                divider_mm: field(args, "divider_mm")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    StackHeightError::LayersOutsideRange => "layers",
                    StackHeightError::ItemMmOutsideRange => "item_mm",
                    StackHeightError::DividerMmOutsideRange => "divider_mm",
                };
                Fault::OutOfRange {
                    rule: "packing/stack_height",
                    field,
                }
            })
        }
        "packing/void_volume" => {
            use crate::packing::{VoidVolume, VoidVolumeError};
            let request = VoidVolume {
                box_litres: field(args, "box_litres")?,
                item_litres: field(args, "item_litres")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    VoidVolumeError::BoxLitresOutsideRange => "box_litres",
                    VoidVolumeError::ItemLitresOutsideRange => "item_litres",
                };
                Fault::OutOfRange {
                    rule: "packing/void_volume",
                    field,
                }
            })
        }
        "dispatch/gate_closes" => {
            use crate::dispatch::{GateCloses, GateClosesError};
            let request = GateCloses {
                departure_minute: field(args, "departure_minute")?,
                safety_minutes: field(args, "safety_minutes")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    GateClosesError::DepartureMinuteOutsideRange => "departure_minute",
                    GateClosesError::SafetyMinutesOutsideRange => "safety_minutes",
                };
                Fault::OutOfRange {
                    rule: "dispatch/gate_closes",
                    field,
                }
            })
        }
        "dispatch/trailer_loads" => {
            use crate::dispatch::{TrailerLoads, TrailerLoadsError};
            let request = TrailerLoads {
                pallets: field(args, "pallets")?,
                trailer_slots: field(args, "trailer_slots")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    TrailerLoadsError::PalletsOutsideRange => "pallets",
                    TrailerLoadsError::TrailerSlotsOutsideRange => "trailer_slots",
                };
                Fault::OutOfRange {
                    rule: "dispatch/trailer_loads",
                    field,
                }
            })
        }
        "dispatch/axle_margin" => {
            use crate::dispatch::{AxleMargin, AxleMarginError};
            let request = AxleMargin {
                limit_kg: field(args, "limit_kg")?,
                gross_kg: field(args, "gross_kg")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    AxleMarginError::LimitKgOutsideRange => "limit_kg",
                    AxleMarginError::GrossKgOutsideRange => "gross_kg",
                };
                Fault::OutOfRange {
                    rule: "dispatch/axle_margin",
                    field,
                }
            })
        }
        "dispatch/dock_rotation" => {
            use crate::dispatch::{DockRotation, DockRotationError};
            let request = DockRotation {
                previous_dock: field(args, "previous_dock")?,
                closures: field(args, "closures")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    DockRotationError::PreviousDockOutsideRange => "previous_dock",
                    DockRotationError::ClosuresOutsideRange => "closures",
                };
                Fault::OutOfRange {
                    rule: "dispatch/dock_rotation",
                    field,
                }
            })
        }
        "dispatch/linehaul_minutes" => {
            use crate::dispatch::{LinehaulMinutes, LinehaulMinutesError};
            let request = LinehaulMinutes {
                route_km: field(args, "route_km")?,
                cruise_kph: field(args, "cruise_kph")?,
                break_minutes: field(args, "break_minutes")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    LinehaulMinutesError::RouteKmOutsideRange => "route_km",
                    LinehaulMinutesError::CruiseKphOutsideRange => "cruise_kph",
                    LinehaulMinutesError::BreakMinutesOutsideRange => "break_minutes",
                };
                Fault::OutOfRange {
                    rule: "dispatch/linehaul_minutes",
                    field,
                }
            })
        }
        "tracking/epoch_bucket" => {
            use crate::tracking::{EpochBucket, EpochBucketError};
            let request = EpochBucket {
                unix_seconds: field(args, "unix_seconds")?,
                width_seconds: field(args, "width_seconds")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    EpochBucketError::UnixSecondsOutsideRange => "unix_seconds",
                    EpochBucketError::WidthSecondsOutsideRange => "width_seconds",
                };
                Fault::OutOfRange {
                    rule: "tracking/epoch_bucket",
                    field,
                }
            })
        }
        "tracking/gap_seconds" => {
            use crate::tracking::{GapSeconds, GapSecondsError};
            let request = GapSeconds {
                new_tick: field(args, "new_tick")?,
                old_tick: field(args, "old_tick")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    GapSecondsError::NewTickOutsideRange => "new_tick",
                    GapSecondsError::OldTickOutsideRange => "old_tick",
                };
                Fault::OutOfRange {
                    rule: "tracking/gap_seconds",
                    field,
                }
            })
        }
        "tracking/watermark" => {
            use crate::tracking::{Watermark, WatermarkError};
            let request = Watermark {
                newest_minute: field(args, "newest_minute")?,
                lateness: field(args, "lateness")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    WatermarkError::NewestMinuteOutsideRange => "newest_minute",
                    WatermarkError::LatenessOutsideRange => "lateness",
                };
                Fault::OutOfRange {
                    rule: "tracking/watermark",
                    field,
                }
            })
        }
        "tracking/sequence_page" => {
            use crate::tracking::{SequencePage, SequencePageError};
            let request = SequencePage {
                ordinal: field(args, "ordinal")?,
                page_size: field(args, "page_size")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    SequencePageError::OrdinalOutsideRange => "ordinal",
                    SequencePageError::PageSizeOutsideRange => "page_size",
                };
                Fault::OutOfRange {
                    rule: "tracking/sequence_page",
                    field,
                }
            })
        }
        "tracking/retention_slots" => {
            use crate::tracking::{RetentionSlots, RetentionSlotsError};
            let request = RetentionSlots {
                days_kept: field(args, "days_kept")?,
                samples_daily: field(args, "samples_daily")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    RetentionSlotsError::DaysKeptOutsideRange => "days_kept",
                    RetentionSlotsError::SamplesDailyOutsideRange => "samples_daily",
                };
                Fault::OutOfRange {
                    rule: "tracking/retention_slots",
                    field,
                }
            })
        }
        "customs/assess_duty" => {
            use crate::customs::{AssessDuty, AssessDutyError};
            let request = AssessDuty {
                declared_cents: field(args, "declared_cents")?,
                exemption_cents: field(args, "exemption_cents")?,
                basis_points: field(args, "basis_points")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    AssessDutyError::DeclaredCentsOutsideRange => "declared_cents",
                    AssessDutyError::ExemptionCentsOutsideRange => "exemption_cents",
                    AssessDutyError::BasisPointsOutsideRange => "basis_points",
                };
                Fault::OutOfRange {
                    rule: "customs/assess_duty",
                    field,
                }
            })
        }
        "customs/form_pages" => {
            use crate::customs::{FormPages, FormPagesError};
            let request = FormPages {
                line_items: field(args, "line_items")?,
                annex_size: field(args, "annex_size")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    FormPagesError::LineItemsOutsideRange => "line_items",
                    FormPagesError::AnnexSizeOutsideRange => "annex_size",
                };
                Fault::OutOfRange {
                    rule: "customs/form_pages",
                    field,
                }
            })
        }
        "customs/bond_margin" => {
            use crate::customs::{BondMargin, BondMarginError};
            let request = BondMargin {
                guarantee: field(args, "guarantee")?,
                assessed: field(args, "assessed")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    BondMarginError::GuaranteeOutsideRange => "guarantee",
                    BondMarginError::AssessedOutsideRange => "assessed",
                };
                Fault::OutOfRange {
                    rule: "customs/bond_margin",
                    field,
                }
            })
        }
        "customs/sample_stride" => {
            use crate::customs::{SampleStride, SampleStrideError};
            let request = SampleStride {
                entries: field(args, "entries")?,
                inspections: field(args, "inspections")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    SampleStrideError::EntriesOutsideRange => "entries",
                    SampleStrideError::InspectionsOutsideRange => "inspections",
                };
                Fault::OutOfRange {
                    rule: "customs/sample_stride",
                    field,
                }
            })
        }
        "customs/hold_deadline" => {
            use crate::customs::{HoldDeadline, HoldDeadlineError};
            let request = HoldDeadline {
                filed_hour: field(args, "filed_hour")?,
                review_days: field(args, "review_days")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    HoldDeadlineError::FiledHourOutsideRange => "filed_hour",
                    HoldDeadlineError::ReviewDaysOutsideRange => "review_days",
                };
                Fault::OutOfRange {
                    rule: "customs/hold_deadline",
                    field,
                }
            })
        }
        "delivery/arrival_window" => {
            use crate::delivery::{ArrivalWindow, ArrivalWindowError};
            let request = ArrivalWindow {
                slot_start: field(args, "slot_start")?,
                grace_minutes: field(args, "grace_minutes")?,
                travel_minutes: field(args, "travel_minutes")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    ArrivalWindowError::SlotStartOutsideRange => "slot_start",
                    ArrivalWindowError::GraceMinutesOutsideRange => "grace_minutes",
                    ArrivalWindowError::TravelMinutesOutsideRange => "travel_minutes",
                };
                Fault::OutOfRange {
                    rule: "delivery/arrival_window",
                    field,
                }
            })
        }
        "delivery/locker_pin" => {
            use crate::delivery::{LockerPin, LockerPinError};
            let request = LockerPin {
                route_id: field(args, "route_id")?,
                stop_id: field(args, "stop_id")?,
                salt: field(args, "salt")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    LockerPinError::RouteIdOutsideRange => "route_id",
                    LockerPinError::StopIdOutsideRange => "stop_id",
                    LockerPinError::SaltOutsideRange => "salt",
                };
                Fault::OutOfRange {
                    rule: "delivery/locker_pin",
                    field,
                }
            })
        }
        "delivery/retry_delay" => {
            use crate::delivery::{RetryDelay, RetryDelayError};
            let request = RetryDelay {
                failures: field(args, "failures")?,
                base_minutes: field(args, "base_minutes")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    RetryDelayError::FailuresOutsideRange => "failures",
                    RetryDelayError::BaseMinutesOutsideRange => "base_minutes",
                };
                Fault::OutOfRange {
                    rule: "delivery/retry_delay",
                    field,
                }
            })
        }
        "delivery/proof_expiry" => {
            use crate::delivery::{ProofExpiry, ProofExpiryError};
            let request = ProofExpiry {
                signed_day: field(args, "signed_day")?,
                archive_days: field(args, "archive_days")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    ProofExpiryError::SignedDayOutsideRange => "signed_day",
                    ProofExpiryError::ArchiveDaysOutsideRange => "archive_days",
                };
                Fault::OutOfRange {
                    rule: "delivery/proof_expiry",
                    field,
                }
            })
        }
        "delivery/walk_distance" => {
            use crate::delivery::{WalkDistance, WalkDistanceError};
            let request = WalkDistance {
                outward_m: field(args, "outward_m")?,
                detour_m: field(args, "detour_m")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    WalkDistanceError::OutwardMOutsideRange => "outward_m",
                    WalkDistanceError::DetourMOutsideRange => "detour_m",
                };
                Fault::OutOfRange {
                    rule: "delivery/walk_distance",
                    field,
                }
            })
        }
        "returns/refund_window" => {
            use crate::returns::{RefundWindow, RefundWindowError};
            let request = RefundWindow {
                sale_day: field(args, "sale_day")?,
                grace_days: field(args, "grace_days")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    RefundWindowError::SaleDayOutsideRange => "sale_day",
                    RefundWindowError::GraceDaysOutsideRange => "grace_days",
                };
                Fault::OutOfRange {
                    rule: "returns/refund_window",
                    field,
                }
            })
        }
        "returns/restock_fee" => {
            use crate::returns::{RestockFee, RestockFeeError};
            let request = RestockFee {
                paid_cents: field(args, "paid_cents")?,
                fee_percent: field(args, "fee_percent")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    RestockFeeError::PaidCentsOutsideRange => "paid_cents",
                    RestockFeeError::FeePercentOutsideRange => "fee_percent",
                };
                Fault::OutOfRange {
                    rule: "returns/restock_fee",
                    field,
                }
            })
        }
        "returns/usable_stock" => {
            use crate::returns::{UsableStock, UsableStockError};
            let request = UsableStock {
                received_units: field(args, "received_units")?,
                damaged_units: field(args, "damaged_units")?,
                reserved_units: field(args, "reserved_units")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    UsableStockError::ReceivedUnitsOutsideRange => "received_units",
                    UsableStockError::DamagedUnitsOutsideRange => "damaged_units",
                    UsableStockError::ReservedUnitsOutsideRange => "reserved_units",
                };
                Fault::OutOfRange {
                    rule: "returns/usable_stock",
                    field,
                }
            })
        }
        "returns/pickup_cycles" => {
            use crate::returns::{PickupCycles, PickupCyclesError};
            let request = PickupCycles {
                reverse_bags: field(args, "reverse_bags")?,
                capacity_bags: field(args, "capacity_bags")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    PickupCyclesError::ReverseBagsOutsideRange => "reverse_bags",
                    PickupCyclesError::CapacityBagsOutsideRange => "capacity_bags",
                };
                Fault::OutOfRange {
                    rule: "returns/pickup_cycles",
                    field,
                }
            })
        }
        "returns/credit_ceiling" => {
            use crate::returns::{CreditCeiling, CreditCeilingError};
            let request = CreditCeiling {
                paid_amount: field(args, "paid_amount")?,
                prior_credit: field(args, "prior_credit")?,
                deduction: field(args, "deduction")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    CreditCeilingError::PaidAmountOutsideRange => "paid_amount",
                    CreditCeilingError::PriorCreditOutsideRange => "prior_credit",
                    CreditCeilingError::DeductionOutsideRange => "deduction",
                };
                Fault::OutOfRange {
                    rule: "returns/credit_ceiling",
                    field,
                }
            })
        }
        "claims/insured_award" => {
            use crate::claims::{InsuredAward, InsuredAwardError};
            let request = InsuredAward {
                evidence_cents: field(args, "evidence_cents")?,
                deductible: field(args, "deductible")?,
                policy_cap: field(args, "policy_cap")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    InsuredAwardError::EvidenceCentsOutsideRange => "evidence_cents",
                    InsuredAwardError::DeductibleOutsideRange => "deductible",
                    InsuredAwardError::PolicyCapOutsideRange => "policy_cap",
                };
                Fault::OutOfRange {
                    rule: "claims/insured_award",
                    field,
                }
            })
        }
        "claims/evidence_deadline" => {
            use crate::claims::{EvidenceDeadline, EvidenceDeadlineError};
            let request = EvidenceDeadline {
                incident_hour: field(args, "incident_hour")?,
                notice_hours: field(args, "notice_hours")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    EvidenceDeadlineError::IncidentHourOutsideRange => "incident_hour",
                    EvidenceDeadlineError::NoticeHoursOutsideRange => "notice_hours",
                };
                Fault::OutOfRange {
                    rule: "claims/evidence_deadline",
                    field,
                }
            })
        }
        "claims/salvage_credit" => {
            use crate::claims::{SalvageCredit, SalvageCreditError};
            let request = SalvageCredit {
                gross_award: field(args, "gross_award")?,
                recovered_value: field(args, "recovered_value")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    SalvageCreditError::GrossAwardOutsideRange => "gross_award",
                    SalvageCreditError::RecoveredValueOutsideRange => "recovered_value",
                };
                Fault::OutOfRange {
                    rule: "claims/salvage_credit",
                    field,
                }
            })
        }
        "claims/photo_quota" => {
            use crate::claims::{PhotoQuota, PhotoQuotaError};
            let request = PhotoQuota {
                faces: field(args, "faces")?,
                extra_angles: field(args, "extra_angles")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    PhotoQuotaError::FacesOutsideRange => "faces",
                    PhotoQuotaError::ExtraAnglesOutsideRange => "extra_angles",
                };
                Fault::OutOfRange {
                    rule: "claims/photo_quota",
                    field,
                }
            })
        }
        "claims/review_priority" => {
            use crate::claims::{ReviewPriority, ReviewPriorityError};
            let request = ReviewPriority {
                severity: field(args, "severity")?,
                age_days: field(args, "age_days")?,
                disputed: field(args, "disputed")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    ReviewPriorityError::SeverityOutsideRange => "severity",
                    ReviewPriorityError::AgeDaysOutsideRange => "age_days",
                    ReviewPriorityError::DisputedOutsideRange => "disputed",
                };
                Fault::OutOfRange {
                    rule: "claims/review_priority",
                    field,
                }
            })
        }
        "billing/billable_units" => {
            use crate::billing::{BillableUnits, BillableUnitsError};
            let request = BillableUnits {
                mass_grams: field(args, "mass_grams")?,
                unit_grams: field(args, "unit_grams")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    BillableUnitsError::MassGramsOutsideRange => "mass_grams",
                    BillableUnitsError::UnitGramsOutsideRange => "unit_grams",
                };
                Fault::OutOfRange {
                    rule: "billing/billable_units",
                    field,
                }
            })
        }
        "billing/fuel_charge" => {
            use crate::billing::{FuelCharge, FuelChargeError};
            let request = FuelCharge {
                freight_cents: field(args, "freight_cents")?,
                levy_bp: field(args, "levy_bp")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    FuelChargeError::FreightCentsOutsideRange => "freight_cents",
                    FuelChargeError::LevyBpOutsideRange => "levy_bp",
                };
                Fault::OutOfRange {
                    rule: "billing/fuel_charge",
                    field,
                }
            })
        }
        "billing/tax_base" => {
            use crate::billing::{TaxBase, TaxBaseError};
            let request = TaxBase {
                line_cents: field(args, "line_cents")?,
                allowance: field(args, "allowance")?,
                fee_cents: field(args, "fee_cents")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    TaxBaseError::LineCentsOutsideRange => "line_cents",
                    TaxBaseError::AllowanceOutsideRange => "allowance",
                    TaxBaseError::FeeCentsOutsideRange => "fee_cents",
                };
                Fault::OutOfRange {
                    rule: "billing/tax_base",
                    field,
                }
            })
        }
        "billing/invoice_due" => {
            use crate::billing::{InvoiceDue, InvoiceDueError};
            let request = InvoiceDue {
                posted_day: field(args, "posted_day")?,
                term_days: field(args, "term_days")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    InvoiceDueError::PostedDayOutsideRange => "posted_day",
                    InvoiceDueError::TermDaysOutsideRange => "term_days",
                };
                Fault::OutOfRange {
                    rule: "billing/invoice_due",
                    field,
                }
            })
        }
        "billing/arrears" => {
            use crate::billing::{Arrears, ArrearsError};
            let request = Arrears {
                due_cents: field(args, "due_cents")?,
                paid_cents: field(args, "paid_cents")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    ArrearsError::DueCentsOutsideRange => "due_cents",
                    ArrearsError::PaidCentsOutsideRange => "paid_cents",
                };
                Fault::OutOfRange {
                    rule: "billing/arrears",
                    field,
                }
            })
        }
        "remittance/payout_amount" => {
            use crate::remittance::{PayoutAmount, PayoutAmountError};
            let request = PayoutAmount {
                cleared_cents: field(args, "cleared_cents")?,
                holdback_bp: field(args, "holdback_bp")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    PayoutAmountError::ClearedCentsOutsideRange => "cleared_cents",
                    PayoutAmountError::HoldbackBpOutsideRange => "holdback_bp",
                };
                Fault::OutOfRange {
                    rule: "remittance/payout_amount",
                    field,
                }
            })
        }
        "remittance/bank_cutoff" => {
            use crate::remittance::{BankCutoff, BankCutoffError};
            let request = BankCutoff {
                utc_minute: field(args, "utc_minute")?,
                offset_minutes: field(args, "offset_minutes")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    BankCutoffError::UtcMinuteOutsideRange => "utc_minute",
                    BankCutoffError::OffsetMinutesOutsideRange => "offset_minutes",
                };
                Fault::OutOfRange {
                    rule: "remittance/bank_cutoff",
                    field,
                }
            })
        }
        "remittance/wire_bundles" => {
            use crate::remittance::{WireBundles, WireBundlesError};
            let request = WireBundles {
                transfers: field(args, "transfers")?,
                per_file: field(args, "per_file")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    WireBundlesError::TransfersOutsideRange => "transfers",
                    WireBundlesError::PerFileOutsideRange => "per_file",
                };
                Fault::OutOfRange {
                    rule: "remittance/wire_bundles",
                    field,
                }
            })
        }
        "remittance/reserve_delta" => {
            use crate::remittance::{ReserveDelta, ReserveDeltaError};
            let request = ReserveDelta {
                target_reserve: field(args, "target_reserve")?,
                held_cents: field(args, "held_cents")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    ReserveDeltaError::TargetReserveOutsideRange => "target_reserve",
                    ReserveDeltaError::HeldCentsOutsideRange => "held_cents",
                };
                Fault::OutOfRange {
                    rule: "remittance/reserve_delta",
                    field,
                }
            })
        }
        "remittance/reconcile_net" => {
            use crate::remittance::{ReconcileNet, ReconcileNetError};
            let request = ReconcileNet {
                credits: field(args, "credits")?,
                reversals: field(args, "reversals")?,
                bank_fee: field(args, "bank_fee")?,
            };
            request.evaluate().map_err(|error| {
                let field = match error {
                    ReconcileNetError::CreditsOutsideRange => "credits",
                    ReconcileNetError::ReversalsOutsideRange => "reversals",
                    ReconcileNetError::BankFeeOutsideRange => "bank_fee",
                };
                Fault::OutOfRange {
                    rule: "remittance/reconcile_net",
                    field,
                }
            })
        }
        other => Err(Fault::UnknownRule(other.into())),
    }
}
