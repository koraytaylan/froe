//! `java.util.Date.toString` in the image's default time zone, `Etc/UTC`
//! (`EEE MMM dd HH:mm:ss zzz yyyy`, the zone's short name `UTC`).

/// Milliseconds per day.
const DAY: i64 = 86_400_000;
/// The first day of the Gregorian calendar (1582-10-15) as days since the
/// epoch: `Date` uses the Julian calendar before it.
const GREGORIAN_CUTOVER: i64 = -141_427;
/// `BaseCalendar.EPOCH_OFFSET`: the fixed date of 1970-01-01.
const EPOCH_OFFSET: i64 = 719_163;
/// `JulianCalendar.JULIAN_EPOCH`: the fixed date of January 1, 1 (Julian).
const JULIAN_EPOCH: i64 = -1;
/// Day names by `days since the epoch mod 7`.
const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `new Date(millis).toString()`: the Gregorian calendar from its cutover
/// on, the Julian calendar (`JulianCalendar`, its year of era printed
/// without the era) before it.
pub(crate) fn date_to_string(millis: i64) -> String {
    let days = millis.div_euclid(DAY);
    let time = millis.rem_euclid(DAY) / 1000;
    let (year, month, day) = if days < GREGORIAN_CUTOVER {
        julian_from_fixed(days + EPOCH_OFFSET)
    } else {
        civil_from_days(days)
    };
    // The index is in 0..7 and the month in 1..=12.
    let weekday = WEEKDAYS[days.rem_euclid(7) as usize];
    format!(
        "{weekday} {} {day:02} {:02}:{:02}:{:02} UTC {year}",
        MONTHS[(month - 1) as usize],
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

/// The proleptic Gregorian date of `days` since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// `JulianCalendar.isJulianLeapYear`.
fn julian_leap(year: i64) -> bool {
    year.rem_euclid(4) == 0
}

/// `JulianCalendar.getFixedDate(year, month, dayOfMonth)`.
fn julian_fixed(year: i64, month: i64, day: i64) -> i64 {
    let mut days = JULIAN_EPOCH - 1 + 365 * (year - 1) + day;
    days += (year - 1).div_euclid(4);
    days += (367 * month - 362).div_euclid(12);
    if month > 2 {
        days -= if julian_leap(year) { 1 } else { 2 };
    }
    days
}

/// `JulianCalendar.getCalendarDateFromFixedDate`: the year of era, month
/// and day of the fixed date `fixed`.
fn julian_from_fixed(fixed: i64) -> (i64, i64, i64) {
    let year = (4 * (fixed - JULIAN_EPOCH) + 1464).div_euclid(1461);
    let mut prior_days = fixed - julian_fixed(year, 1, 1);
    if fixed >= julian_fixed(year, 3, 1) {
        prior_days += if julian_leap(year) { 1 } else { 2 };
    }
    let month = (12 * prior_days + 373).div_euclid(367);
    let day = fixed - julian_fixed(year, month, 1) + 1;
    // `setNormalizedYear`: a year up to 0 is `1 - year` BCE.
    let year_of_era = if year <= 0 { 1 - year } else { year };
    (year_of_era, month, day)
}

#[cfg(test)]
mod tests {
    use super::date_to_string;

    #[test]
    fn dates_print_as_java_prints_them() {
        assert_eq!(date_to_string(0), "Thu Jan 01 00:00:00 UTC 1970");
        assert_eq!(date_to_string(-1), "Wed Dec 31 23:59:59 UTC 1969");
        assert_eq!(
            date_to_string(1_000_000_000_000),
            "Sun Sep 09 01:46:40 UTC 2001"
        );
        assert_eq!(
            date_to_string(-141_427 * 86_400_000),
            "Fri Oct 15 00:00:00 UTC 1582"
        );
        assert_eq!(
            date_to_string(i64::MAX),
            "Sun Aug 17 07:12:55 UTC 292278994"
        );
    }

    /// Dates before the Gregorian cutover, as the image's JDK prints them
    /// (`new Date(millis).toString()` under `Etc/UTC`).
    #[test]
    fn julian_dates_print_as_java_prints_them() {
        let cases: [(i64, &str); 18] = [
            (-12_219_292_800_001, "Thu Oct 04 23:59:59 UTC 1582"),
            (-12_220_156_800_000, "Tue Sep 25 00:00:00 UTC 1582"),
            (-62_135_596_800_000, "Mon Jan 03 00:00:00 UTC 1"),
            (-62_135_596_800_001, "Sun Jan 02 23:59:59 UTC 1"),
            (-62_198_755_200_000, "Fri Jan 03 00:00:00 UTC 2"),
            (-62_230_291_200_000, "Thu Jan 03 00:00:00 UTC 3"),
            (-100_000_000_000_000, "Thu Feb 26 14:13:20 UTC 1200"),
            (i64::MIN, "Sun Dec 02 16:47:04 UTC 292269055"),
            (i64::MIN + 1, "Sun Dec 02 16:47:04 UTC 292269055"),
            (
                -9_223_372_036_854_000_000,
                "Sun Dec 02 17:00:00 UTC 292269055",
            ),
            (-77_777_777_777_777, "Fri May 03 05:43:42 UTC 496"),
            (-12_345_678_901_234, "Fri Oct 03 04:44:58 UTC 1578"),
            (-13_000_000_000_000, "Sat Jan 08 00:53:20 UTC 1558"),
            (-50_000_000_000_000, "Thu Jul 24 07:06:40 UTC 385"),
            (-62_135_769_600_000, "Sat Jan 01 00:00:00 UTC 1"),
            (-62_167_219_200_000, "Sat Jan 03 00:00:00 UTC 1"),
            (-62_167_219_200_001, "Fri Jan 02 23:59:59 UTC 1"),
            (-200_000_000_000_000, "Fri May 07 04:26:40 UTC 4369"),
        ];
        for (millis, java) in cases {
            assert_eq!(date_to_string(millis), java, "{millis}");
        }
    }
}
