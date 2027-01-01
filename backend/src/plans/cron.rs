use std::str::FromStr;

use chrono::{DateTime, Duration, LocalResult, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use cron::Schedule as CronSchedule;

use crate::measurement::model::Schedule;
use crate::v2::error::ApiError;

const MAX_NEXT_CANDIDATES: usize = 100_000;
const MAX_CANDIDATES_PER_CHUNK: usize = 100_000;
const MAX_LOOKBACK_DAYS: usize = 366 * 12;
const NEXT_HORIZON_DAYS: i64 = 366 * 12;

#[derive(Debug, Clone)]
pub struct PlanSchedule {
    schedule: CronSchedule,
    timezone: Tz,
}

impl PlanSchedule {
    pub fn parse(schedule: &Schedule) -> Result<Self, ApiError> {
        let expression = schedule.cron.trim();
        let fields = expression.split_whitespace().count();
        let normalized = match fields {
            5 => format!("0 {expression}"),
            6 | 7 => expression.to_string(),
            _ => {
                return Err(ApiError::invalid_request(
                    "schedule.cron must have 5, 6, or 7 fields",
                ))
            }
        };
        let parsed = CronSchedule::from_str(&normalized).map_err(|error| {
            ApiError::invalid_request(format!("schedule.cron is invalid: {error}"))
        })?;
        let timezone = Tz::from_str(schedule.timezone.trim()).map_err(|_| {
            ApiError::invalid_request("schedule.timezone must be an IANA time zone")
        })?;
        Ok(Self {
            schedule: parsed,
            timezone,
        })
    }

    pub fn validate(&self, now: DateTime<Utc>) -> Result<(), ApiError> {
        if self.next_after(now).is_none() {
            return Err(ApiError::invalid_request(
                "schedule.cron has no upcoming occurrence",
            ));
        }
        Ok(())
    }

    fn resolve_wall(&self, wall: NaiveDateTime) -> Option<DateTime<Utc>> {
        match self.timezone.from_local_datetime(&wall) {
            LocalResult::Single(value) => Some(value.with_timezone(&Utc)),
            LocalResult::Ambiguous(earliest, _latest) => Some(earliest.with_timezone(&Utc)),
            LocalResult::None => None,
        }
    }

    pub fn next_after(&self, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let wall_after = after.with_timezone(&self.timezone).naive_local();
        let cursor = Utc.from_utc_datetime(&wall_after);
        let horizon_wall = (after + Duration::days(NEXT_HORIZON_DAYS))
            .with_timezone(&self.timezone)
            .naive_local();
        for candidate in self.schedule.after(&cursor).take(MAX_NEXT_CANDIDATES) {
            let wall = candidate.naive_utc();
            if wall > horizon_wall {
                break;
            }
            let Some(resolved) = self.resolve_wall(wall) else {
                continue;
            };
            if resolved > after {
                return Some(resolved);
            }
        }
        None
    }

    pub fn latest_at_or_before(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let wall_now = now.with_timezone(&self.timezone).naive_local();
        let mut chunk_end = wall_now + Duration::days(1);
        for _ in 0..MAX_LOOKBACK_DAYS {
            let chunk_start = chunk_end - Duration::days(1);
            let cursor = Utc.from_utc_datetime(&chunk_start);
            let mut best = None;
            for candidate in self.schedule.after(&cursor).take(MAX_CANDIDATES_PER_CHUNK) {
                let wall = candidate.naive_utc();
                if wall > chunk_end {
                    break;
                }
                if let Some(resolved) = self.resolve_wall(wall) {
                    if resolved <= now {
                        best = Some(resolved);
                    }
                }
            }
            if best.is_some() {
                return best;
            }
            chunk_end = chunk_start;
        }
        None
    }
}
