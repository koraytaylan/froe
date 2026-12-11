//! The legacy date/time rewrite against what `LegacyDateTimeProbe.java`
//! recorded in the pinned image (`tests/fixtures/clean-room/wp11-legacy-datetime/`).
//!
//! Spec: `docs/clean-room/spec-java-legacy-datetime.md`. Written
//! clean-room; no JDK or prior-port source consulted.

use std::fmt::Write as _;

use super::date_format::{self, DateFormat};
use super::gregorian::{Calendar, Field, Fields, fields_with_offsets};
use super::time_zone::{TimeZone, listed_ids};
use super::{date_to_string, format_in_zone};
use crate::clean_room::{self, Case, Outcome};

const DIRECTORY: &str = "wp11-legacy-datetime";
const DAY: i64 = 86_400_000;

fn path(name: &str) -> String {
    format!("{DIRECTORY}/{name}")
}

/// The probe's FNV-1a 64 digest: `COUNT:HEX`.
struct Digest {
    hash: u64,
    count: u64,
}

impl Digest {
    fn new() -> Self {
        Self {
            hash: 0xcbf2_9ce4_8422_2325,
            count: 0,
        }
    }

    fn add(&mut self, text: &str) {
        for unit in text.encode_utf16().chain([u16::from(b'\n')]) {
            self.hash ^= u64::from(unit & 0xff);
            self.hash = self.hash.wrapping_mul(0x0100_0000_01b3);
        }
        self.count += 1;
    }

    fn text(&self) -> String {
        format!("{}:{:x}", self.count, self.hash)
    }
}

/// The probe's `fields(calendar)` text.
fn fields_text(fields: &Fields) -> String {
    format!(
        "{} {} {} {} {} {} {} {} {} {} {}",
        fields.era,
        fields.year,
        fields.month,
        fields.day_of_month,
        fields.day_of_week,
        fields.hour_of_day,
        fields.minute,
        fields.second,
        fields.millisecond,
        fields.zone_offset,
        fields.dst_offset
    )
}

/// The probe's `instant(time)`: `Date.toString` | UTC fields.
fn instant_text(time: i64) -> String {
    format!(
        "{}|{}",
        date_to_string(time),
        fields_text(&fields_with_offsets(time, 0, 0))
    )
}

/// Prints the differing `;`-separated items of a list result (debugging).
fn explain(case: &Case, actual: &str) {
    if std::env::var_os("FROE_WP11_DEBUG").is_none() {
        return;
    }
    let Outcome::Returned { result } = &case.expected else {
        return;
    };
    let mut shown = 0;
    for (expected, actual) in result.split(';').zip(actual.split(';')) {
        if expected != actual && shown < 6 {
            eprintln!("{}: expected {expected} actual {actual}", case.identifier);
            shown += 1;
        }
    }
}

fn input(case: &Case) -> String {
    case.input_text().expect("input")
}

#[test]
fn dates_print_as_the_image_prints_them() {
    let check =
        |case: &Case| Outcome::returned(&instant_text(input(case).parse().expect("instant")));
    clean_room::load(&path("dates.tsv"))
        .compare(check)
        .assert_conforms();
    clean_room::load(&path("date-fuzz-seed-20261211.tsv.gz"))
        .compare(check)
        .assert_conforms();
}

#[test]
fn every_day_around_the_cutover_prints_as_the_image_prints_it() {
    clean_room::load(&path("date-digest.tsv"))
        .compare(|case| {
            let text = input(case);
            let (first, last) = text.split_once(',').expect("range");
            let (first, last): (i64, i64) = (first.parse().unwrap(), last.parse().unwrap());
            let mut digest = Digest::new();
            for day in first..last {
                digest.add(&instant_text(day * DAY + (day * 7919).rem_euclid(DAY)));
            }
            Outcome::returned(&digest.text())
        })
        .assert_conforms();
}

/// The probe's `get-time-zone` text.
#[test]
fn time_zone_ids_resolve_as_the_image_resolves_them() {
    clean_room::load(&path("get-time-zone.tsv.gz"))
        .compare(|case| {
            let zone = TimeZone::get(&input(case));
            Outcome::returned(&format!(
                "{} {} {}",
                zone.id(),
                zone.raw_offset(),
                zone.dst_savings()
            ))
        })
        .assert_conforms();
}

#[test]
fn zone_offsets_match_at_the_probed_points() {
    clean_room::load(&path("zone-points.tsv.gz"))
        .compare(|case| {
            let id = input(case);
            let zone = TimeZone::get(&id);
            let expected = match &case.expected {
                Outcome::Returned { result } => result.clone(),
                Outcome::Threw { .. } => String::new(),
            };
            let mut out = format!(
                "{} {} {}",
                zone.raw_offset(),
                zone.dst_savings(),
                zone.uses_daylight_time()
            );
            for point in expected.split(';').skip(1) {
                let instant: i64 = point.split(':').next().unwrap().parse().unwrap();
                let (raw, dst) = zone.offsets_at(instant);
                write!(out, ";{instant}:{raw},{dst},{},{}", dst != 0, raw + dst).unwrap();
            }
            explain(case, &out);
            Outcome::returned(&out)
        })
        .assert_conforms();
}

/// Compares the digests of `file`; with `every` > 1 only every `every`-th
/// zone (the rest keep their recorded digest), to keep debug-build CI fast.
fn zone_digest(file: &str, every: usize) {
    let mut index = 0;
    clean_room::load(&path(file))
        .compare(|case| {
            index += 1;
            if (index - 1) % every != 0 {
                return case.expected.clone();
            }
            let zone = TimeZone::get(&input(case));
            let (_, rest) = case.identifier.rsplit_once('/').expect("id");
            let from: i64 = rest.parse().unwrap();
            let arguments = file_arguments(file);
            let (to, step) = (arguments.0, arguments.1);
            assert_eq!(from, arguments.2);
            let mut digest = Digest::new();
            let mut instant = from;
            while instant < to {
                let (raw, dst) = zone.offsets_at(instant);
                digest.add(&format!("{raw},{dst}"));
                instant += step;
            }
            Outcome::returned(&digest.text())
        })
        .assert_conforms();
}

/// `(TO, STEP, FROM)` of a zone-digest file, as the manifest gives them.
fn file_arguments(file: &str) -> (i64, i64, i64) {
    match file {
        "zone-digest-1890-2045-hourly.tsv.gz" => (2_366_841_600_000, 3_600_000, -2_524_521_600_000),
        "zone-digest-2030-2045-quarter-hourly.tsv.gz" => {
            (2_366_841_600_000, 900_000, 1_893_456_000_000)
        }
        "zone-digest-2045-2500.tsv.gz" => (16_725_225_600_000, 26_000_000, 2_366_841_600_000),
        "zone-digest-long-range.tsv.gz" => (
            9_200_000_000_000_000_000,
            18_014_398_509_481_984,
            -9_200_000_000_000_000_000,
        ),
        _ => panic!("unknown digest file {file}"),
    }
}

#[test]
fn zone_offsets_match_hourly_from_1890_to_2045_in_some_zones() {
    zone_digest("zone-digest-1890-2045-hourly.tsv.gz", 37);
}

#[test]
fn zone_offsets_match_quarter_hourly_from_2030_to_2045_in_some_zones() {
    zone_digest("zone-digest-2030-2045-quarter-hourly.tsv.gz", 37);
}

/// Every zone; run with `--release --ignored` (minutes in a debug build).
#[test]
#[ignore = "slow in debug builds; run with --release --ignored"]
fn zone_offsets_match_on_the_dense_grids_in_every_zone() {
    zone_digest("zone-digest-1890-2045-hourly.tsv.gz", 1);
    zone_digest("zone-digest-2030-2045-quarter-hourly.tsv.gz", 1);
    zone_digest("zone-digest-2045-2500.tsv.gz", 1);
}

#[test]
fn zone_offsets_match_from_2045_to_2500_in_some_zones() {
    zone_digest("zone-digest-2045-2500.tsv.gz", 37);
}

#[test]
fn zone_offsets_match_over_the_whole_long_range() {
    zone_digest("zone-digest-long-range.tsv.gz", 1);
}

#[test]
fn every_listed_zone_resolves_to_itself() {
    for id in listed_ids() {
        assert_eq!(TimeZone::get(&id).id(), id);
    }
}

/// The probe's `wallTime`: a calendar in `zone` set to the fields of the
/// wall time, `time` or `!message`.
fn wall_time(zone: &TimeZone, wall: i64, lenient: bool) -> String {
    let fields = fields_with_offsets(wall, 0, 0);
    let mut calendar = Calendar::new(zone.clone(), lenient);
    for (field, value) in [
        (Field::Year, fields.year),
        (Field::Month, fields.month),
        (Field::DayOfMonth, fields.day_of_month),
        (Field::HourOfDay, fields.hour_of_day),
        (Field::Minute, fields.minute),
        (Field::Second, fields.second),
        (Field::Millisecond, fields.millisecond),
    ] {
        calendar.set(field, value);
    }
    match calendar.time() {
        Ok(time) => time.to_string(),
        Err(error) => format!("!{}", error.0),
    }
}

/// The probe's `wallGrid`.
fn wall_grid(transition: (i64, i32, i32), before: (i32, i32)) -> Vec<i64> {
    const HOUR: i64 = 3_600_000;
    const QUARTER: i64 = 900_000;
    let wall_before = transition.0 + i64::from(before.0) + i64::from(before.1);
    let wall_after = transition.0 + i64::from(transition.1) + i64::from(transition.2);
    let mut walls = std::collections::BTreeSet::new();
    for exact in [wall_before, wall_after] {
        walls.extend([exact - 1, exact, exact + 1]);
    }
    let low = wall_before.min(wall_after) - 3 * HOUR;
    let high = wall_before.max(wall_after) + 3 * HOUR;
    let mut wall = low.div_euclid(QUARTER) * QUARTER;
    while wall <= high {
        walls.insert(wall);
        wall += QUARTER;
    }
    walls.into_iter().collect()
}

#[test]
fn wall_times_around_transitions_resolve_as_the_image_resolves_them() {
    clean_room::load(&path("wall-selected.tsv.gz"))
        .compare(|case| {
            let zone = TimeZone::get(&input(case));
            let at: i64 = case.identifier.rsplit_once('/').unwrap().1.parse().unwrap();
            let (initial, transitions) = zone.recorded();
            let index = transitions
                .iter()
                .position(|transition| transition.0 == at)
                .expect("recorded transition");
            let before = index.checked_sub(1).map_or(initial, |previous| {
                (transitions[previous].1, transitions[previous].2)
            });
            let mut out = String::new();
            for wall in wall_grid(transitions[index], before) {
                write!(
                    out,
                    "{wall}:{}:{};",
                    wall_time(&zone, wall, true),
                    wall_time(&zone, wall, false)
                )
                .unwrap();
            }
            explain(case, &out);
            Outcome::returned(&out)
        })
        .assert_conforms();
    clean_room::load(&path("wall-all.tsv.gz"))
        .compare(|case| {
            let zone = TimeZone::get(&input(case));
            let (mut before, transitions) = zone.recorded();
            let mut digest = Digest::new();
            for transition in transitions {
                for wall in wall_grid(transition, before) {
                    digest.add(&format!(
                        "{wall}:{}:{}",
                        wall_time(&zone, wall, true),
                        wall_time(&zone, wall, false)
                    ));
                }
                before = (transition.1, transition.2);
            }
            Outcome::returned(&digest.text())
        })
        .assert_conforms();
}

/// The probe's field names, by `Calendar` constant value.
fn field_named(name: &str) -> Field {
    match name {
        "ERA" => Field::Era,
        "YEAR" => Field::Year,
        "MONTH" => Field::Month,
        "DAY_OF_MONTH" => Field::DayOfMonth,
        "DAY_OF_WEEK" => Field::DayOfWeek,
        "AM_PM" => Field::AmPm,
        "HOUR" => Field::Hour,
        "HOUR_OF_DAY" => Field::HourOfDay,
        "MINUTE" => Field::Minute,
        "SECOND" => Field::Second,
        "MILLISECOND" => Field::Millisecond,
        "ZONE_OFFSET" => Field::ZoneOffset,
        "DST_OFFSET" => Field::DstOffset,
        _ => panic!("unknown field {name}"),
    }
}

/// The probe's zone argument: `UTC` is `new SimpleTimeZone(0, "UTC")`.
fn probe_zone(id: &str) -> TimeZone {
    if id == "UTC" {
        TimeZone::fixed("UTC", 0)
    } else {
        TimeZone::get(id)
    }
}

fn compute(case: &Case) -> Outcome {
    let text = input(case);
    let mut parts = text.split(' ');
    let zone = probe_zone(parts.next().unwrap());
    let lenient = parts.next() == Some("L");
    let mut calendar = Calendar::new(zone, lenient);
    // A case may end in a space (a set of no fields).
    for assignment in parts.filter(|part| !part.is_empty()) {
        let (name, value) = assignment.split_once('=').unwrap();
        calendar.set(field_named(name), value.parse().unwrap());
    }
    match calendar.time_and_offsets() {
        Ok((time, zone_offset, dst_offset)) => Outcome::returned(&format!(
            "{time}|{}",
            fields_text(&fields_with_offsets(time, zone_offset, dst_offset))
        )),
        Err(error) => Outcome::threw("java.lang.IllegalArgumentException", &error.0),
    }
}

#[test]
fn calendar_fields_resolve_as_the_image_resolves_them() {
    for file in ["compute.tsv.gz", "compute-fuzz-seed-20261211.tsv.gz"] {
        clean_room::load(&path(file))
            .compare(compute)
            .assert_conforms();
    }
}

#[test]
fn the_calendar_grid_resolves_as_the_image_resolves_it() {
    clean_room::load(&path("compute-grid.tsv"))
        .compare(|case| {
            let text = input(case);
            let mut parts = text.split(' ');
            let lenient = parts.next() == Some("L");
            let year: i32 = parts.next().unwrap().parse().unwrap();
            let month: i32 = parts.next().unwrap().parse().unwrap();
            let mut digest = Digest::new();
            for day in -40..=40 {
                for hour in -25..=49 {
                    let mut calendar = Calendar::new(TimeZone::fixed("UTC", 0), lenient);
                    calendar.set(Field::Year, year);
                    calendar.set(Field::Month, month);
                    calendar.set(Field::DayOfMonth, day);
                    calendar.set(Field::HourOfDay, hour);
                    match calendar.time() {
                        Ok(time) => digest.add(&time.to_string()),
                        Err(error) => digest.add(&format!("!{}", error.0)),
                    }
                }
            }
            Outcome::returned(&digest.text())
        })
        .assert_conforms();
}

#[test]
fn weekdays_without_a_day_of_the_month_resolve_as_the_image_resolves_them() {
    const WEEKDAYS: [i32; 25] = [
        i32::MIN,
        i32::MIN + 1,
        i32::MIN + 6,
        -1_000_000_007,
        -15,
        -8,
        -7,
        -6,
        -1,
        0,
        1,
        2,
        3,
        4,
        5,
        6,
        7,
        8,
        9,
        14,
        15,
        1_000_000_007,
        i32::MAX - 6,
        i32::MAX - 1,
        i32::MAX,
    ];
    clean_room::load(&path("week-grid.tsv"))
        .compare(|case| {
            let text = input(case);
            let mut parts = text.split(' ');
            let lenient = parts.next() == Some("L");
            let year: i32 = parts.next().unwrap().parse().unwrap();
            let month: i32 = parts.next().unwrap().parse().unwrap();
            let mut digest = Digest::new();
            for weekday in WEEKDAYS {
                for hour in [-49, -25, -1, 0, 23, 24, 49] {
                    for weekday_first in [true, false] {
                        let mut calendar = Calendar::new(TimeZone::fixed("UTC", 0), lenient);
                        if weekday_first {
                            calendar.set(Field::DayOfWeek, weekday);
                        }
                        calendar.set(Field::Year, year);
                        calendar.set(Field::Month, month);
                        calendar.set(Field::HourOfDay, hour);
                        if !weekday_first {
                            calendar.set(Field::DayOfWeek, weekday);
                        }
                        match calendar.time() {
                            Ok(time) => digest.add(&time.to_string()),
                            Err(error) => digest.add(&format!("!{}", error.0)),
                        }
                    }
                }
            }
            Outcome::returned(&digest.text())
        })
        .assert_conforms();
}

#[test]
fn signature_dates_format_as_the_image_formats_them() {
    clean_room::load(&path("format.tsv.gz"))
        .compare(|case| {
            let text = input(case);
            let (zone, time) = text.rsplit_once(' ').unwrap();
            Outcome::returned(&format_in_zone(time.parse().unwrap(), &TimeZone::get(zone)))
        })
        .assert_conforms();
}

/// The patterns `LegacyDateTimeProbe.java` numbers.
const PATTERNS: [&str; 25] = [
    "EEEE, dd MMM yy hh:mm:ss a",
    "EEEE, MMM dd, yy hh:mm:ss a",
    "EEEE, MMM dd, yy 'at' hh:mma",
    "EEEE, MMM dd, yy",
    "EEEE MMM dd, yy HH:mm:ss",
    "EEEE MMM dd HH:mm:ss z yy",
    "EEEE MMM dd HH:mm:ss yy",
    "dd MMM yy HH:mm:ss",
    "dd MMM yy HH:mm",
    "yyyy MMM d",
    "yyyymmddhh:mm:ss",
    "H:m M/d/yy",
    "M/d/yy HH:mm:ss",
    "M/d/yy HH:mm",
    "M/d/yy",
    "EEEE, dd MMM yyyy hh:mm:ss a",
    "EEEE, MMM dd, yyyy hh:mm:ss a",
    "yyyy-MM-dd'T'HH:mm:ss'Z'",
    "yyyy-MM-dd'T'HH:mm:ssz",
    "MM/dd/yyyy hh:mm:ss",
    "MM/dd/yyyy",
    "EEEE, MMM dd, yyyy",
    "EEEE MMM dd, yyyy HH:mm:ss",
    "EEEE MMM dd HH:mm:ss z yyyy",
    "EEEE, MMM dd, yyyy 'at' hh:mma",
];

/// The probe's `parseText`.
fn parse(case: &Case) -> Outcome {
    let raw = case.input.clone();
    let mut parts = raw.splitn(6, ' ');
    let pattern: usize = parts.next().unwrap().parse().unwrap();
    let lenient = parts.next() == Some("L");
    let utc = parts.next() == Some("U");
    let start: usize = parts.next().unwrap().parse().unwrap();
    let century = parts.next().unwrap();
    let text: Vec<u16> =
        crate::clean_room::escape::unescape_utf16(parts.next().unwrap_or_default()).expect("text");
    let expected = match &case.expected {
        Outcome::Returned { result } => result.clone(),
        Outcome::Threw { .. } => String::new(),
    };
    let century_start = if century == "now" {
        // The run's own `now - 80 years`, as recorded.
        expected
            .rsplit_once("|start=")
            .expect("start")
            .1
            .parse()
            .unwrap()
    } else {
        century.parse().unwrap()
    };
    let elements = date_format::compile(PATTERNS[pattern]);
    let format = DateFormat {
        elements: &elements,
        lenient,
        century_start,
        zone: if utc {
            TimeZone::fixed("UTC", 0)
        } else {
            TimeZone::default_zone()
        },
    };
    let mut out = match format.parse(&text, start) {
        Ok(parsed) => format!("{}|{}|-1|{}", parsed.time, parsed.end, parsed.zone.id()),
        Err(failure) => format!("null|{start}|{}|{}", failure.index, failure.zone.id()),
    };
    if start == 0 {
        match format.parse(&text, 0) {
            Ok(parsed) => write!(out, "|{}", parsed.time).unwrap(),
            Err(failure) => write!(
                out,
                "||!Unparseable date: \"{}\"@{}",
                String::from_utf16_lossy(&text),
                failure.index
            )
            .unwrap(),
        }
    }
    if century == "now" {
        write!(out, "|start={century_start}").unwrap();
    }
    Outcome::returned_utf16(&out.encode_utf16().collect::<Vec<_>>())
}

#[test]
fn dates_parse_as_the_image_parses_them() {
    clean_room::load(&path("parse.tsv.gz"))
        .compare(parse)
        .assert_conforms();
}

#[test]
fn generated_dates_parse_as_the_image_parses_them() {
    clean_room::load(&path("parse-fuzz-seed-20261211.tsv.gz"))
        .compare(parse)
        .assert_conforms();
}

#[test]
fn numbers_read_as_the_image_reads_them() {
    clean_room::load(&path("number.tsv"))
        .compare(|case| {
            let text = crate::clean_room::escape::unescape_utf16(&case.input).expect("text");
            Outcome::returned(&match date_format::parse_integer(&text, 0) {
                Some((value, end)) => format!("{value} {end}"),
                None => "null 0".to_owned(),
            })
        })
        .assert_conforms();
}

/// The full local corpora (`date-fuzz`, `compute-fuzz`, `parse-fuzz`
/// written by the probe into `$FROE_WP11_CORPUS`); see provenance.md, WP11.
#[test]
#[ignore = "needs the locally generated corpora in $FROE_WP11_CORPUS"]
fn the_full_local_corpora_match() {
    let directory = std::env::var("FROE_WP11_CORPUS").expect("FROE_WP11_CORPUS");
    let date =
        |case: &Case| Outcome::returned(&instant_text(input(case).parse().expect("instant")));
    clean_room::load(&format!("{directory}/date-fuzz.tsv.gz"))
        .compare(date)
        .assert_conforms();
    clean_room::load(&format!("{directory}/compute-fuzz.tsv.gz"))
        .compare(compute)
        .assert_conforms();
    clean_room::load(&format!("{directory}/parse-fuzz.tsv.gz"))
        .compare(parse)
        .assert_conforms();
}

#[test]
fn the_default_century_starts_eighty_years_back() {
    // 2026-12-11T00:56:40.123Z -> 1946-12-11T00:56:40.123Z.
    assert_eq!(
        date_format::default_century_start(1_796_950_600_123),
        -727_657_399_877
    );
    // 2028-02-29T12:00Z -> 1948-02-29T12:00Z.
    assert_eq!(
        date_format::default_century_start(1_835_438_400_000),
        -689_169_600_000
    );
}

#[test]
fn date_to_string_examples() {
    assert_eq!(date_to_string(0), "Thu Jan 01 00:00:00 UTC 1970");
    assert_eq!(
        date_to_string(i64::MIN),
        "Sun Dec 02 16:47:04 UTC 292269055"
    );
    assert_eq!(
        date_to_string(-12_219_292_800_001),
        "Thu Oct 04 23:59:59 UTC 1582"
    );
}
