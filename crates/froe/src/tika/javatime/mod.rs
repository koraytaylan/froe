//! `java.util.GregorianCalendar` as the small parsers use it: UTC, the
//! default (hybrid) calendar — Julian before 15 October 1582, Gregorian
//! from then on — and the formats Tika writes dates in.
//!
//! The legacy `java.util`/`java.text` date classes froe's PDF, XMP and FLV
//! paths need are clean-room rewrites (spec:
//! `docs/clean-room/spec-java-legacy-datetime.md`): [`time_zone`]
//! (`TimeZone`), [`gregorian`] (`GregorianCalendar` field arithmetic),
//! [`date_format`] (`SimpleDateFormat` parsing) and [`date_to_string`]
//! (`Date.toString`).

pub(crate) mod date_format;
pub(crate) mod gregorian;
#[cfg(test)]
mod probe_tests;
pub(crate) mod time_zone;

/// Days from 1970-01-01 to the Gregorian cutover, 1582-10-15.
pub(crate) const CUTOVER_DAY: i64 = -141_427;

/// A date's fields in the hybrid calendar: the proleptic year (0 is 1 BC),
/// the month (1–12) and the day of the month.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Date {
    pub(crate) year: i64,
    pub(crate) month: u32,
    pub(crate) day: u32,
}

impl Date {
    /// `Calendar.YEAR`: the year of the era (BC years count up from 1).
    pub(crate) fn year_of_era(self) -> i64 {
        if self.year > 0 {
            self.year
        } else {
            1 - self.year
        }
    }
}

/// The date `days` days after 1970-01-01 (UTC).
pub(crate) fn date_of_day(days: i64) -> Date {
    if days >= CUTOVER_DAY {
        // Howard Hinnant's civil_from_days.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let day_of_year = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        Date {
            year,
            month: u32::try_from(month).unwrap_or(1),
            day: u32::try_from(day).unwrap_or(1),
        }
    } else {
        // The Julian calendar: 1461-day cycles from 1 March of year 0.
        let z = days + 719_470;
        let cycle = z.div_euclid(1461);
        let doc = z.rem_euclid(1461);
        let yoc = (doc - doc / 1460) / 365;
        let day_of_year = doc - 365 * yoc;
        let mp = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoc + cycle * 4 + i64::from(month <= 2);
        Date {
            year,
            month: u32::try_from(month).unwrap_or(1),
            day: u32::try_from(day).unwrap_or(1),
        }
    }
}

/// Days from 1970-01-01 to the first of `month` (0-based, any value: the
/// lenient calendar carries it into the year) of `year`, for years the
/// hybrid calendar counts as Gregorian (after 1582).
pub(crate) fn gregorian_month_start(year: i64, month: i64) -> i64 {
    let year = year + month.div_euclid(12);
    let month = month.rem_euclid(12) + 1;
    let (y, m) = if month <= 2 {
        (year - 1, month + 9)
    } else {
        (year, month - 3)
    };
    let doy = (153 * m + 2) / 5;
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// Days from 1970-01-01 to `year`-`month`-`day` (month 1–12) in the
/// proleptic Gregorian calendar.
pub(crate) fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    gregorian_month_start(year, i64::from(month) - 1) + i64::from(day) - 1
}

/// English weekday and month abbreviations, as `Date.toString` and the
/// `EEE`/`MMM` patterns write them.
pub(crate) const SHORT_WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
pub(crate) const SHORT_MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `new Date(millis).toString()` in the image's default zone, `Etc/UTC`:
/// `EEE MMM dd HH:mm:ss zzz yyyy`, the year being the year of the era
/// without an era marker (Javadoc of `Date.toString`; probed in
/// `dates.tsv`, `date-digest.tsv`, `date-fuzz-*.tsv.gz`).
pub(crate) fn date_to_string(millis: i64) -> String {
    let fields = gregorian::fields_with_offsets(millis, 0, 0);
    format!(
        "{} {} {:02} {:02}:{:02}:{:02} UTC {}",
        SHORT_WEEKDAYS[usize::try_from(fields.day_of_week - 1).unwrap_or(0)],
        SHORT_MONTHS[usize::try_from(fields.month).unwrap_or(0)],
        fields.day_of_month,
        fields.hour_of_day,
        fields.minute,
        fields.second,
        fields.year
    )
}

/// `SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ssZ", Locale.ROOT).format` of
/// `millis` in `zone`: the zone's fields, the year of the era padded to
/// four digits, and `±hhmm` of the whole offset (probed in `format.tsv.gz`).
pub(crate) fn format_in_zone(millis: i64, zone: &time_zone::TimeZone) -> String {
    let fields = gregorian::fields_at(millis, zone);
    let offset = (fields.zone_offset + fields.dst_offset) / 60_000;
    let sign = if offset < 0 { '-' } else { '+' };
    let offset = offset.abs();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{sign}{:02}{:02}",
        fields.year,
        fields.month + 1,
        fields.day_of_month,
        fields.hour_of_day,
        fields.minute,
        fields.second,
        offset / 60,
        offset % 60
    )
}

/// `DateUtils.formatDate`: `%04d-%02d-%02dT%02d:%02d:%02dZ` of the UTC
/// fields of `millis` after the epoch.
pub(crate) fn format_iso(millis: i64) -> String {
    let days = millis.div_euclid(86_400_000);
    let of_day = millis.rem_euclid(86_400_000) / 1000;
    let date = date_of_day(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        date.year_of_era(),
        date.month,
        date.day,
        of_day / 3600,
        of_day / 60 % 60,
        of_day % 60
    )
}

/// The current year in UTC (`Calendar.getInstance(UTC).get(YEAR)`).
pub(crate) fn current_year() -> i64 {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(0));
    date_of_day(seconds.div_euclid(86_400)).year
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hybrid_calendar_dates() {
        assert_eq!(
            date_of_day(0),
            Date {
                year: 1970,
                month: 1,
                day: 1
            }
        );
        assert_eq!(
            date_of_day(CUTOVER_DAY),
            Date {
                year: 1582,
                month: 10,
                day: 15
            }
        );
        assert_eq!(
            date_of_day(CUTOVER_DAY - 1),
            Date {
                year: 1582,
                month: 10,
                day: 4
            }
        );
        // Julian day 0: 1 January 4713 BC.
        assert_eq!(
            date_of_day(-2_440_588),
            Date {
                year: -4712,
                month: 1,
                day: 1
            }
        );
        assert_eq!(gregorian_month_start(1970, 0), 0);
        assert_eq!(gregorian_month_start(1970, 12), 365);
        assert_eq!(gregorian_month_start(2000, -1), 10_926);
        assert_eq!(format_iso(-1), "1969-12-31T23:59:59Z");
    }
}
