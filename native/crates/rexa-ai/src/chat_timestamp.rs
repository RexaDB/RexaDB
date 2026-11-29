//! Port of components/studio/agents/chat-timestamp.ts (`formatChatTimestamp`,
//! t3code's formatDayAwareTimestamp) and the short form of
//! lib/format-relative.ts used by the Agents threads sidebar. en-US formats
//! (`h:mm AM`, `Jan 5`) in local time.

use chrono::{Local, TimeZone};

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn local(ts: u64) -> chrono::DateTime<Local> {
    Local.timestamp_millis_opt(ts as i64).single().unwrap_or_else(Local::now)
}

fn time_of(d: &chrono::DateTime<Local>) -> String {
    use chrono::Timelike;
    let (pm, h) = d.hour12();
    format!("{h}:{:02} {}", d.minute(), if pm { "PM" } else { "AM" })
}

fn month_day(d: &chrono::DateTime<Local>) -> String {
    use chrono::Datelike;
    format!("{} {}", MONTHS[d.month0() as usize], d.day())
}

/// `formatChatTimestamp`: today → time, yesterday → "Yesterday, time", else "Mon D".
pub fn format_chat_timestamp(ts: u64) -> String {
    let d = local(ts);
    let now = Local::now();
    if d.date_naive() == now.date_naive() {
        return time_of(&d);
    }
    if now.date_naive().pred_opt() == Some(d.date_naive()) {
        return format!("Yesterday, {}", time_of(&d));
    }
    month_day(&d)
}

/// `formatRelativeTime(ts, { dateStyle: "short" })`: now / 5m / 3h / 2d / Jan 5.
pub fn format_relative_short(ts: u64, now: u64) -> String {
    let minutes = now.saturating_sub(ts) / 60_000;
    if minutes < 1 {
        return "now".into();
    }
    if minutes < 60 {
        return format!("{minutes}m");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours}h");
    }
    let days = hours / 24;
    if days < 7 {
        return format!("{days}d");
    }
    month_day(&local(ts))
}

/// `formatWorkingDuration`: "Working 12s" / "Working 1m 5s".
pub fn format_working_duration(started_at: Option<u64>, now: u64) -> String {
    let Some(s) = started_at else { return "Working".into() };
    let secs = now.saturating_sub(s) / 1000;
    if secs < 60 {
        format!("Working {secs}s")
    } else {
        format!("Working {}m {}s", secs / 60, secs % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative() {
        let now = 10_000_000_000;
        assert_eq!(format_relative_short(now - 5_000, now), "now");
        assert_eq!(format_relative_short(now - 5 * 60_000, now), "5m");
        assert_eq!(format_relative_short(now - 3 * 3_600_000, now), "3h");
        assert_eq!(format_relative_short(now - 2 * 86_400_000, now), "2d");
        assert_eq!(format_working_duration(Some(now - 65_000), now), "Working 1m 5s");
        assert!(!format_chat_timestamp(crate::chat_store::now_ms()).contains("Yesterday"));
    }
}
