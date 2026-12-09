//! `java.util.Date.toString` in the image's default time zone, `Etc/UTC`
//! (`EEE MMM dd HH:mm:ss zzz yyyy`, the zone's short name `UTC`).

/// Milliseconds per day.
const DAY: i64 = 86_400_000;
/// The first day of the Gregorian calendar (1582-10-15) as days since the
/// epoch: `Date` uses the Julian calendar before it.
const GREGORIAN_CUTOVER: i64 = -141_427;
const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `new Date(millis).toString()`; `None` before the Gregorian cutover,
/// where `Date` switches to the Julian calendar, which froe does not
/// model.
pub(crate) fn date_to_string(millis: i64) -> Option<String> {
    let days = millis.div_euclid(DAY);
    if days < GREGORIAN_CUTOVER {
        return None;
    }
    let time = millis.rem_euclid(DAY) / 1000;
    let (year, month, day) = civil_from_days(days);
    let weekday = WEEKDAYS[usize::try_from(days.rem_euclid(7)).ok()?];
    Some(format!(
        "{weekday} {} {day:02} {:02}:{:02}:{:02} UTC {year}",
        MONTHS[usize::try_from(month - 1).ok()?],
        time / 3600,
        time / 60 % 60,
        time % 60
    ))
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

#[cfg(test)]
mod tests {
    use super::date_to_string;

    #[test]
    fn dates_print_as_java_prints_them() {
        assert_eq!(
            date_to_string(0).as_deref(),
            Some("Thu Jan 01 00:00:00 UTC 1970")
        );
        assert_eq!(
            date_to_string(-1).as_deref(),
            Some("Wed Dec 31 23:59:59 UTC 1969")
        );
        assert_eq!(
            date_to_string(1_000_000_000_000).as_deref(),
            Some("Sun Sep 09 01:46:40 UTC 2001")
        );
        assert_eq!(
            date_to_string(-141_427 * 86_400_000).as_deref(),
            Some("Fri Oct 15 00:00:00 UTC 1582")
        );
        assert_eq!(
            date_to_string(i64::MAX).as_deref(),
            Some("Sun Aug 17 07:12:55 UTC 292278994")
        );
        assert_eq!(date_to_string(-20_000_000_000_000), None);
    }
}
