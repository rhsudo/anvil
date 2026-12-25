//! A milestone's progress: whether it is finished, and when it will be at its recent pace.

/// The pace's window: the issues closed in the last this many days, today included.
pub const PACE_DAYS: i64 = 28;

/// Whether a milestone with `done` of `total` issues (parked ones left out) is finished: an empty one isn't.
pub fn finished(done: u32, total: u32) -> bool {
    total > 0 && done == total
}

/// Days are day numbers (0 is 1970-01-01).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Forecast {
    /// Nothing closed in the last [`PACE_DAYS`] days.
    NoPace,
    /// Done by its due day.
    OnTrack,
    /// Done this many days after its due day.
    Late(i64),
    /// With no due day: done on this day.
    Finish(i64),
}

/// When `left` issues are done at the pace of the `recent` ones closed in the last [`PACE_DAYS`] days, against the due
/// day.
pub fn forecast(left: u32, recent: u32, due: Option<i64>, today: i64) -> Forecast {
    if recent == 0 {
        return Forecast::NoPace;
    }
    let finish = today + (i64::from(left) * PACE_DAYS + i64::from(recent) - 1) / i64::from(recent);
    match due {
        None => Forecast::Finish(finish),
        Some(due) if finish <= due => Forecast::OnTrack,
        Some(due) => Forecast::Late(finish - due),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_forecast_compares_the_recent_pace_with_the_due_date() {
        // 4 closed in 28 days is one a week: 2 left take 14 days.
        assert_eq!(forecast(2, 4, Some(115), 100), Forecast::OnTrack);
        assert_eq!(
            forecast(2, 4, Some(114), 100),
            Forecast::OnTrack,
            "on the due day"
        );
        assert_eq!(forecast(2, 4, Some(113), 100), Forecast::Late(1));
        assert_eq!(forecast(2, 4, None, 100), Forecast::Finish(114));
        // A part of a day is a day: 1 left at 3 in 28 days takes 9.33.
        assert_eq!(forecast(1, 3, None, 100), Forecast::Finish(110));
        // Already overdue: the days gone count too.
        assert_eq!(forecast(2, 4, Some(90), 100), Forecast::Late(24));
        // Nothing closed lately: no pace, overdue or not, with a due day or not.
        assert_eq!(forecast(2, 0, Some(90), 100), Forecast::NoPace);
        assert_eq!(forecast(2, 0, None, 100), Forecast::NoPace);
        // An empty milestone is unfinished and has no pace.
        assert!(!finished(0, 0));
        assert_eq!(forecast(0, 0, Some(200), 100), Forecast::NoPace);
        assert!(finished(3, 3) && !finished(2, 3));
    }
}
