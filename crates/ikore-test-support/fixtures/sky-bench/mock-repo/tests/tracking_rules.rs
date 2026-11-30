use parcel_clearinghouse::tracking::*;
#[test]
fn epoch_bucket_worked_example() {
    let request = EpochBucket {
        unix_seconds: 122,
        width_seconds: 60,
    };
    assert_eq!(request.evaluate(), Ok(2));
}

#[test]
fn epoch_bucket_unix_seconds_lower_limit() {
    let request = EpochBucket {
        unix_seconds: 0,
        width_seconds: 60,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn epoch_bucket_unix_seconds_upper_limit() {
    let request = EpochBucket {
        unix_seconds: 2000000000,
        width_seconds: 60,
    };
    assert_eq!(request.evaluate(), Ok(33333333));
}

#[test]
fn epoch_bucket_unix_seconds_below_minimum() {
    let request = EpochBucket {
        unix_seconds: -1,
        width_seconds: 60,
    };
    assert_eq!(
        request.evaluate(),
        Err(EpochBucketError::UnixSecondsOutsideRange)
    );
}

#[test]
fn epoch_bucket_unix_seconds_above_maximum() {
    let request = EpochBucket {
        unix_seconds: 2000000001,
        width_seconds: 60,
    };
    assert_eq!(
        request.evaluate(),
        Err(EpochBucketError::UnixSecondsOutsideRange)
    );
}

#[test]
fn epoch_bucket_width_seconds_lower_limit() {
    let request = EpochBucket {
        unix_seconds: 122,
        width_seconds: 5,
    };
    assert_eq!(request.evaluate(), Ok(24));
}

#[test]
fn epoch_bucket_width_seconds_upper_limit() {
    let request = EpochBucket {
        unix_seconds: 122,
        width_seconds: 3600,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn epoch_bucket_width_seconds_below_minimum() {
    let request = EpochBucket {
        unix_seconds: 122,
        width_seconds: 4,
    };
    assert_eq!(
        request.evaluate(),
        Err(EpochBucketError::WidthSecondsOutsideRange)
    );
}

#[test]
fn epoch_bucket_width_seconds_above_maximum() {
    let request = EpochBucket {
        unix_seconds: 122,
        width_seconds: 3601,
    };
    assert_eq!(
        request.evaluate(),
        Err(EpochBucketError::WidthSecondsOutsideRange)
    );
}

#[test]
fn gap_seconds_worked_example() {
    let request = GapSeconds {
        new_tick: 340,
        old_tick: 345,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn gap_seconds_new_tick_lower_limit() {
    let request = GapSeconds {
        new_tick: 0,
        old_tick: 345,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn gap_seconds_new_tick_upper_limit() {
    let request = GapSeconds {
        new_tick: 86400,
        old_tick: 345,
    };
    assert_eq!(request.evaluate(), Ok(86055));
}

#[test]
fn gap_seconds_new_tick_below_minimum() {
    let request = GapSeconds {
        new_tick: -1,
        old_tick: 345,
    };
    assert_eq!(
        request.evaluate(),
        Err(GapSecondsError::NewTickOutsideRange)
    );
}

#[test]
fn gap_seconds_new_tick_above_maximum() {
    let request = GapSeconds {
        new_tick: 86401,
        old_tick: 345,
    };
    assert_eq!(
        request.evaluate(),
        Err(GapSecondsError::NewTickOutsideRange)
    );
}

#[test]
fn gap_seconds_old_tick_lower_limit() {
    let request = GapSeconds {
        new_tick: 340,
        old_tick: 0,
    };
    assert_eq!(request.evaluate(), Ok(340));
}

#[test]
fn gap_seconds_old_tick_upper_limit() {
    let request = GapSeconds {
        new_tick: 340,
        old_tick: 86400,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn gap_seconds_old_tick_below_minimum() {
    let request = GapSeconds {
        new_tick: 340,
        old_tick: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(GapSecondsError::OldTickOutsideRange)
    );
}

#[test]
fn gap_seconds_old_tick_above_maximum() {
    let request = GapSeconds {
        new_tick: 340,
        old_tick: 86401,
    };
    assert_eq!(
        request.evaluate(),
        Err(GapSecondsError::OldTickOutsideRange)
    );
}

#[test]
fn watermark_worked_example() {
    let request = Watermark {
        newest_minute: 90,
        lateness: 15,
    };
    assert_eq!(request.evaluate(), Ok(75));
}

#[test]
fn watermark_newest_minute_lower_limit() {
    let request = Watermark {
        newest_minute: 0,
        lateness: 15,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn watermark_newest_minute_upper_limit() {
    let request = Watermark {
        newest_minute: 525600,
        lateness: 15,
    };
    assert_eq!(request.evaluate(), Ok(525585));
}

#[test]
fn watermark_newest_minute_below_minimum() {
    let request = Watermark {
        newest_minute: -1,
        lateness: 15,
    };
    assert_eq!(
        request.evaluate(),
        Err(WatermarkError::NewestMinuteOutsideRange)
    );
}

#[test]
fn watermark_newest_minute_above_maximum() {
    let request = Watermark {
        newest_minute: 525601,
        lateness: 15,
    };
    assert_eq!(
        request.evaluate(),
        Err(WatermarkError::NewestMinuteOutsideRange)
    );
}

#[test]
fn watermark_lateness_lower_limit() {
    let request = Watermark {
        newest_minute: 90,
        lateness: 0,
    };
    assert_eq!(request.evaluate(), Ok(90));
}

#[test]
fn watermark_lateness_upper_limit() {
    let request = Watermark {
        newest_minute: 90,
        lateness: 120,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn watermark_lateness_below_minimum() {
    let request = Watermark {
        newest_minute: 90,
        lateness: -1,
    };
    assert_eq!(
        request.evaluate(),
        Err(WatermarkError::LatenessOutsideRange)
    );
}

#[test]
fn watermark_lateness_above_maximum() {
    let request = Watermark {
        newest_minute: 90,
        lateness: 121,
    };
    assert_eq!(
        request.evaluate(),
        Err(WatermarkError::LatenessOutsideRange)
    );
}

#[test]
fn sequence_page_worked_example() {
    let request = SequencePage {
        ordinal: 65,
        page_size: 32,
    };
    assert_eq!(request.evaluate(), Ok(2));
}

#[test]
fn sequence_page_ordinal_lower_limit() {
    let request = SequencePage {
        ordinal: 1,
        page_size: 32,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn sequence_page_ordinal_upper_limit() {
    let request = SequencePage {
        ordinal: 200000,
        page_size: 32,
    };
    assert_eq!(request.evaluate(), Ok(6249));
}

#[test]
fn sequence_page_ordinal_below_minimum() {
    let request = SequencePage {
        ordinal: 0,
        page_size: 32,
    };
    assert_eq!(
        request.evaluate(),
        Err(SequencePageError::OrdinalOutsideRange)
    );
}

#[test]
fn sequence_page_ordinal_above_maximum() {
    let request = SequencePage {
        ordinal: 200001,
        page_size: 32,
    };
    assert_eq!(
        request.evaluate(),
        Err(SequencePageError::OrdinalOutsideRange)
    );
}

#[test]
fn sequence_page_page_size_lower_limit() {
    let request = SequencePage {
        ordinal: 65,
        page_size: 8,
    };
    assert_eq!(request.evaluate(), Ok(8));
}

#[test]
fn sequence_page_page_size_upper_limit() {
    let request = SequencePage {
        ordinal: 65,
        page_size: 128,
    };
    assert_eq!(request.evaluate(), Ok(0));
}

#[test]
fn sequence_page_page_size_below_minimum() {
    let request = SequencePage {
        ordinal: 65,
        page_size: 7,
    };
    assert_eq!(
        request.evaluate(),
        Err(SequencePageError::PageSizeOutsideRange)
    );
}

#[test]
fn sequence_page_page_size_above_maximum() {
    let request = SequencePage {
        ordinal: 65,
        page_size: 129,
    };
    assert_eq!(
        request.evaluate(),
        Err(SequencePageError::PageSizeOutsideRange)
    );
}

#[test]
fn retention_slots_worked_example() {
    let request = RetentionSlots {
        days_kept: 7,
        samples_daily: 96,
    };
    assert_eq!(request.evaluate(), Ok(672));
}

#[test]
fn retention_slots_days_kept_lower_limit() {
    let request = RetentionSlots {
        days_kept: 1,
        samples_daily: 96,
    };
    assert_eq!(request.evaluate(), Ok(96));
}

#[test]
fn retention_slots_days_kept_upper_limit() {
    let request = RetentionSlots {
        days_kept: 60,
        samples_daily: 96,
    };
    assert_eq!(request.evaluate(), Ok(5760));
}

#[test]
fn retention_slots_days_kept_below_minimum() {
    let request = RetentionSlots {
        days_kept: 0,
        samples_daily: 96,
    };
    assert_eq!(
        request.evaluate(),
        Err(RetentionSlotsError::DaysKeptOutsideRange)
    );
}

#[test]
fn retention_slots_days_kept_above_maximum() {
    let request = RetentionSlots {
        days_kept: 61,
        samples_daily: 96,
    };
    assert_eq!(
        request.evaluate(),
        Err(RetentionSlotsError::DaysKeptOutsideRange)
    );
}

#[test]
fn retention_slots_samples_daily_lower_limit() {
    let request = RetentionSlots {
        days_kept: 7,
        samples_daily: 1,
    };
    assert_eq!(request.evaluate(), Ok(7));
}

#[test]
fn retention_slots_samples_daily_upper_limit() {
    let request = RetentionSlots {
        days_kept: 7,
        samples_daily: 288,
    };
    assert_eq!(request.evaluate(), Ok(2016));
}

#[test]
fn retention_slots_samples_daily_below_minimum() {
    let request = RetentionSlots {
        days_kept: 7,
        samples_daily: 0,
    };
    assert_eq!(
        request.evaluate(),
        Err(RetentionSlotsError::SamplesDailyOutsideRange)
    );
}

#[test]
fn retention_slots_samples_daily_above_maximum() {
    let request = RetentionSlots {
        days_kept: 7,
        samples_daily: 289,
    };
    assert_eq!(
        request.evaluate(),
        Err(RetentionSlotsError::SamplesDailyOutsideRange)
    );
}
