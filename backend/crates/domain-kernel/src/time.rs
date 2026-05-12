use time::{Duration, OffsetDateTime};

pub type Timestamp = OffsetDateTime;

pub fn now_utc() -> Timestamp {
    OffsetDateTime::now_utc()
}

pub fn expires_at_after_seconds(seconds: i64) -> Timestamp {
    now_utc() + Duration::seconds(seconds)
}

#[cfg(test)]
mod tests {
    use super::{expires_at_after_seconds, now_utc};

    #[test]
    fn now_is_utc_offset() {
        let now = now_utc();
        assert_eq!(now.offset().whole_seconds(), 0);
    }

    #[test]
    fn expires_at_is_after_now_for_positive_duration() {
        let now = now_utc();
        let expires_at = expires_at_after_seconds(60);
        assert!(expires_at > now);
    }

    #[test]
    fn expires_at_can_represent_past_time() {
        let now = now_utc();
        let expires_at = expires_at_after_seconds(-60);
        assert!(expires_at < now);
    }
}
