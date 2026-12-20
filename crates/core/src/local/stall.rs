//! A stalled model's label: the same words on the goal page, the session's console tab and `goal_status`.

/// `review: no output since HH:MM` for a review session, else `no reply from the model since HH:MM`, in local time.
pub fn label(review: bool, since_ms: i64) -> String {
    let at = chrono::DateTime::from_timestamp_millis(since_ms)
        .map(|utc| {
            utc.with_timezone(&chrono::Local)
                .format("%H:%M")
                .to_string()
        })
        .unwrap_or_default();
    if review {
        format!("review: no output since {at}")
    } else {
        format!("no reply from the model since {at}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn labels_a_stalled_review_and_a_stalled_session_in_local_time() {
        let at = chrono::Local
            .with_ymd_and_hms(2026, 1, 2, 9, 5, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        assert_eq!(label(true, at), "review: no output since 09:05");
        assert_eq!(label(false, at), "no reply from the model since 09:05");
    }
}
