use chrono::{DateTime as ChronoDateTime, Datelike, Utc};

/// Monthly usage periods are always evaluated in UTC and keyed as `YYYY-MM`.
pub fn current_period_key() -> String {
    let now = Utc::now();
    format!("{:04}-{:02}", now.year(), now.month())
}

pub fn period_key_from_bson_datetime(dt: &bson::DateTime) -> String {
    let chrono_dt: ChronoDateTime<Utc> = dt.to_chrono();
    format!("{:04}-{:02}", chrono_dt.year(), chrono_dt.month())
}
