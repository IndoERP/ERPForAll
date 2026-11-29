// SPDX-License-Identifier: MIT OR Apache-2.0
//! Service targets accrue only during actual elapsed working time in the team's zone.
use std::collections::BTreeSet;

use erp_sdk::prelude::*;

pub(crate) const MINUTE: i64 = 60_000_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

pub(crate) struct Calendar {
    zone: String,
    days: BTreeSet<i32>,
    start: i32,
    end: i32,
    holidays: BTreeSet<Date>,
}

impl Calendar {
    pub(crate) fn new(
        zone: &str,
        days: &str,
        start: i32,
        end: i32,
        holidays: impl IntoIterator<Item = Date>,
    ) -> Result<Self> {
        let days = days
            .split(',')
            .map(|day| {
                day.trim()
                    .parse::<i32>()
                    .ok()
                    .filter(|n| (1..=7).contains(n))
                    .ok_or_else(|| {
                        Error::validation(
                            "Enter working weekdays as numbers 1 to 7 separated by commas.",
                        )
                    })
            })
            .collect::<Result<BTreeSet<_>>>()?;
        if !(0..24).contains(&start) || end <= start || end > 24 {
            return Err(Error::validation(
                "Working hours must start and end on the same day, between 0 and 24.",
            ));
        }
        if DateTime::now().offset_seconds(zone).is_none() {
            return Err(Error::validation(
                "Choose a valid IANA time zone for the team.",
            ));
        }
        Ok(Self {
            zone: zone.into(),
            days,
            start,
            end,
            holidays: holidays.into_iter().collect(),
        })
    }

    // Resolve civil boundaries using the offsets either side of a transition. Repeated hours
    // count once for every real hour worked. Skipped boundaries begin at the transition itself.
    fn boundary(&self, local: i64, opening: bool) -> Result<i64> {
        let offset = |instant| {
            DateTime::from_micros(instant)
                .offset_seconds(&self.zone)
                .map(|s| i64::from(s) * 1_000_000)
                .ok_or_else(|| {
                    Error::validation("Service calendar date is outside the supported range.")
                })
        };
        let mut first = local - offset(local - DAY)?;
        let mut last = local - offset(local + DAY)?;
        if first > last {
            std::mem::swap(&mut first, &mut last);
        }
        let first_valid = first + offset(first)? == local;
        let last_valid = last + offset(last)? == local;
        match (first_valid, last_valid) {
            (true, true) => Ok(if opening { first } else { last }),
            (true, false) => Ok(first),
            (false, true) => Ok(last),
            (false, false) => {
                let before = offset(first)?;
                while last - first > 1 {
                    let mid = first + (last - first) / 2;
                    if offset(mid)? == before {
                        first = mid;
                    } else {
                        last = mid;
                    }
                }
                Ok(last)
            }
        }
    }

    fn interval(&self, date: Date) -> Result<Option<(i64, i64)>> {
        let weekday = (date.days() + 3).rem_euclid(7) + 1;
        if !self.days.contains(&weekday) || self.holidays.contains(&date) {
            return Ok(None);
        }
        let midnight = i64::from(date.days()) * DAY;
        Ok(Some((
            self.boundary(midnight + i64::from(self.start) * HOUR, true)?,
            self.boundary(midnight + i64::from(self.end) * HOUR, false)?,
        )))
    }

    fn local_day(&self, t: DateTime) -> Result<i32> {
        t.to_timezone(&self.zone)
            .map(|d| d.date().days())
            .ok_or_else(|| Error::validation("Invalid service calendar date."))
    }

    pub(crate) fn deadline(&self, start: DateTime, mut micros: i64) -> Result<DateTime> {
        if micros <= 0 {
            return Ok(start);
        }
        let day = self.local_day(start)?;
        for d in day..day + 3660 {
            if let Some((open, close)) = self.interval(Date::from_days(d))? {
                let begin = open.max(start.micros());
                let available = (close - begin).max(0);
                if micros <= available {
                    return Ok(DateTime::from_micros(begin + micros));
                }
                micros -= available;
            }
        }
        Err(Error::validation(
            "The service target exceeds ten years of this team's working calendar.",
        ))
    }

    /// Working time before a due instant, including weekends and holidays in between.
    pub(crate) fn before(&self, due: DateTime, mut micros: i64) -> Result<DateTime> {
        if micros <= 0 {
            return Ok(due);
        }
        let day = self.local_day(due)?;
        for d in (day - 3660..=day).rev() {
            if let Some((open, close)) = self.interval(Date::from_days(d))? {
                let end = close.min(due.micros());
                let available = (end - open).max(0);
                if micros <= available {
                    return Ok(DateTime::from_micros(end - micros));
                }
                micros -= available;
            }
        }
        Err(Error::validation(
            "The SLA warning exceeds ten years of the team's working calendar.",
        ))
    }

    pub(crate) fn work_between(&self, from: DateTime, to: DateTime) -> Result<i64> {
        if to <= from {
            return Ok(0);
        }
        let mut total = 0;
        for d in self.local_day(from)?..=self.local_day(to)? {
            if let Some((open, close)) = self.interval(Date::from_days(d))? {
                total += (close.min(to.micros()) - open.max(from.micros())).max(0);
            }
        }
        Ok(total)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test fixtures")]
mod tests {
    use super::*;
    fn at(s: &str) -> DateTime {
        DateTime::parse_odoo(s).unwrap()
    }
    fn standard() -> Calendar {
        Calendar::new("Europe/Paris", "1,2,3,4,5", 9, 17, []).unwrap()
    }

    #[test]
    fn skips_weekends_holidays_and_uses_the_offset_after_the_dst_change() {
        let mut schedule = standard();
        schedule
            .holidays
            .insert(Date::parse_odoo("2026-03-30").unwrap());
        let start = at("2026-03-27 15:30:00");
        let due = at("2026-03-31 08:30:00");
        assert_eq!(schedule.deadline(start, 120 * MINUTE).unwrap(), due);
        assert_eq!(schedule.work_between(start, due).unwrap(), 120 * MINUTE);
        assert_eq!(schedule.before(due, 120 * MINUTE).unwrap(), start);
    }

    #[test]
    fn targets_can_end_at_closing_and_keep_partial_minutes() {
        let start = at("2026-03-24 15:59:30");
        assert_eq!(
            standard().deadline(start, MINUTE / 2).unwrap(),
            at("2026-03-24 16:00:00")
        );
        assert_eq!(
            standard().deadline(start, MINUTE).unwrap(),
            at("2026-03-25 08:00:30")
        );
    }

    #[test]
    fn sunday_windows_cover_real_time_across_both_clock_changes() {
        let schedule = Calendar::new("Europe/Paris", "7", 1, 4, []).unwrap();
        // Paris advances 01:59 to 03:00 in March and repeats the 02:00 hour in October.
        assert_eq!(
            schedule
                .work_between(at("2026-03-29 00:00:00"), at("2026-03-29 02:00:00"))
                .unwrap(),
            120 * MINUTE
        );
        assert_eq!(
            schedule
                .work_between(at("2026-10-24 23:00:00"), at("2026-10-25 03:00:00"))
                .unwrap(),
            240 * MINUTE
        );
        let missing_open = Calendar::new("Europe/Paris", "7", 2, 4, []).unwrap();
        assert_eq!(
            missing_open
                .deadline(at("2026-03-29 00:00:00"), 60 * MINUTE)
                .unwrap(),
            at("2026-03-29 02:00:00")
        );
    }

    #[test]
    fn rejects_non_working_calendars() {
        assert!(Calendar::new("UTC", "", 0, 24, []).is_err());
        assert!(Calendar::new("not/a/zone", "1", 0, 24, []).is_err());
        assert!(Calendar::new("UTC", "1", 17, 9, []).is_err());
    }
}
