//! When routines run. A routine keeps its time as a cron line, read in the time zone of the
//! service (TZ): "8 in the morning" is the owner's morning, wherever the machine stands.

use crate::runner::App;
use chrono::{DateTime, Datelike, Local, Timelike};
use std::sync::Arc;
use std::time::Duration;

/// A cron line as five sets of allowed values; bit n of a set stands for the value n.
#[derive(Debug, Clone, PartialEq)]
pub struct Schedule {
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    weekdays: u64,
    /// Both the day and the weekday were given. Cron then runs on either of them.
    either_day: bool,
}

/// The values one field allows, from text such as `5`, `1-5`, `*/15` or `1,20-30/5`.
fn values(field: &str, lowest: u32, highest: u32) -> Result<u64, String> {
    let unclear = || format!("\"{field}\" is not a cron value I can read");
    let number = |text: &str| text.parse::<u32>().map_err(|_| unclear());
    let mut set = 0;
    for item in field.split(',') {
        let (span, every) = item.split_once('/').map_or((item, None), |(span, every)| (span, Some(every)));
        let every = every.map(number).transpose()?.unwrap_or(1);
        let (first, last) = match span.split_once('-') {
            Some((first, last)) => (number(first)?, number(last)?),
            None if span == "*" => (lowest, highest),
            // "10/20" counts on from 10, while a plain "10" is just that.
            None => (number(span)?, if item.contains('/') { highest } else { number(span)? }),
        };
        if every == 0 || first > last || !(lowest..=highest).contains(&first) || last > highest {
            return Err(format!("\"{field}\" is outside {lowest} to {highest}"));
        }
        set |= (first..=last).step_by(every as usize).fold(0, |set, value| set | 1 << value);
    }
    Ok(set)
}

impl Schedule {
    fn has(set: u64, value: u32) -> bool {
        set >> value & 1 == 1
    }

    fn covers(&self, at: &DateTime<Local>) -> bool {
        let day = Self::has(self.days, at.day());
        let weekday = Self::has(self.weekdays, at.weekday().num_days_from_sunday());
        Self::has(self.minutes, at.minute())
            && Self::has(self.hours, at.hour())
            && Self::has(self.months, at.month())
            && if self.either_day { day || weekday } else { day && weekday }
    }
}

pub fn parse(line: &str) -> Result<Schedule, String> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let [minute, hour, day, month, weekday] = fields[..] else {
        return Err("A schedule has 5 parts: minute, hour, day, month and weekday".into());
    };
    let mut weekdays = values(weekday, 0, 7)?;
    // Sunday may be written 0 or 7.
    if Schedule::has(weekdays, 7) {
        weekdays |= 1;
    }
    Ok(Schedule {
        minutes: values(minute, 0, 59)?,
        hours: values(hour, 0, 23)?,
        days: values(day, 1, 31)?,
        months: values(month, 1, 12)?,
        weekdays,
        either_day: day != "*" && weekday != "*",
    })
}

pub fn matches(line: &str, at: &DateTime<Local>) -> bool {
    parse(line).is_ok_and(|schedule| schedule.covers(at))
}

/// The first run after `from`, looking one year ahead.
pub fn next_after(line: &str, from: &DateTime<Local>) -> Option<DateTime<Local>> {
    const YEAR: i64 = 366 * 24 * 60;
    let schedule = parse(line).ok()?;
    let this_minute = from.timestamp().div_euclid(60);
    (1..=YEAR)
        .filter_map(|ahead| DateTime::from_timestamp((this_minute + ahead) * 60, 0))
        .map(|at| at.with_timezone(&Local))
        .find(|at| schedule.covers(at))
}

/// The zone routines run in, for tool descriptions and results.
pub fn zone() -> String {
    std::env::var("TZ").ok().map(|z| z.trim_start_matches(':').to_string()).filter(|z| !z.is_empty()).unwrap_or_else(|| "UTC".into())
}

/// What the tools say about a schedule: its zone and its next run.
pub fn describe(line: &str) -> serde_json::Value {
    let next = next_after(line, &Local::now()).map(|at| at.format("%a %Y-%m-%d %H:%M").to_string());
    serde_json::json!({"timezone": zone(), "next_run": next})
}

/// Sends every routine that is due at `now` to its bot, once per minute at most.
fn run_due(app: &Arc<App>, now: DateTime<Local>) {
    let minute_of = |ms: i64| ms.div_euclid(60_000);
    let at = now.timestamp_millis();
    let due = app.db.routines(None).into_iter().filter(|routine| {
        let ran_already = routine.last_run_at.map(minute_of) == Some(minute_of(at));
        routine.enabled && !ran_already && matches(&routine.cron, &now)
    });
    for routine in due {
        app.db.routine_ran(&routine.id, at);
        let task = format!("{}: {}", routine.name, routine.instruction);
        // A slow routine is not piled up: while its last run waits or works, this one is left out.
        if !app.db.routine_pending(&routine.bot_id, &task) {
            let message = app.db.add_message(&routine.bot_id, "routine", &task, None, false, Some("queued"));
            app.push_message(&message);
            app.enqueue(message);
        }
    }
}

/// Looks at the clock four times a minute, so that no minute is ever missed.
pub fn start(app: Arc<App>) {
    tokio::spawn(async move {
        let mut clock = tokio::time::interval(Duration::from_secs(15));
        loop {
            clock.tick().await;
            run_due(&app, Local::now());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn reads_lists_spans_steps_and_both_sundays() {
        let monday = Local.with_ymd_and_hms(2026, 3, 2, 18, 45, 0).unwrap();
        for line in ["45 18 * * *", "*/15 * * * *", "5/20 18 * * *", "0,45 17-19 * 3 *", "45 18 * * 1-5", "45 18 9 * 1"] {
            assert!(matches(line, &monday), "{line}");
        }
        for line in ["46 18 * * *", "45 18 * * 0,7", "45 18 9 * *", "45 18 * 4 *"] {
            assert!(!matches(line, &monday), "{line}");
        }
        let sunday = Local.with_ymd_and_hms(2026, 3, 1, 9, 0, 0).unwrap();
        assert!(matches("0 9 * * 0", &sunday) && matches("0 9 * * 7", &sunday));
        for wrong in ["", "0 9 * *", "0 24 * * *", "60 9 * * *", "0 9 0 * *", "*/0 * * * *", "9-3 * * * *", "a * * * *"] {
            assert!(parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn next_run_follows_the_owner_hours() {
        // The content routines, written in the service's local time as the owner said them.
        let t = Local.with_ymd_and_hms(2026, 11, 24, 4, 45, 0).unwrap(); // a Tuesday
        let next = |e: &str| next_after(e, &t).unwrap().format("%a %H:%M").to_string();
        assert_eq!(next("*/30 8-23 * * *"), "Tue 08:00");
        assert_eq!(next("0 9 * * *"), "Tue 09:00");
        assert_eq!(next("0 10 * * 1,4"), "Thu 10:00");
        assert_eq!(next("0 11 * * 1"), "Mon 11:00");
        assert_eq!(next("0 21 * * *"), "Tue 21:00");
        assert_eq!(next("0 22 * * 3"), "Wed 22:00");
        let late = Local.with_ymd_and_hms(2026, 11, 24, 23, 30, 0).unwrap();
        assert_eq!(next_after("*/30 8-23 * * *", &late).unwrap().format("%H:%M").to_string(), "08:00");
        for h in 0..8 {
            let night = Local.with_ymd_and_hms(2026, 11, 24, h, 30, 0).unwrap();
            assert!(!matches("*/30 8-23 * * *", &night), "fired at {h}:30");
        }
        assert!(next_after("0 10 1 12 *", &t).is_some(), "a yearly reminder is found");
        assert!(next_after("bad", &t).is_none());
    }

    #[test]
    fn routine_descriptions_name_the_zone() {
        let d = describe("0 9 * * *");
        assert!(d["timezone"].as_str().is_some_and(|z| !z.is_empty()));
        assert!(d["next_run"].as_str().is_some());
    }
}
