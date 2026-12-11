# Clean-room spec: legacy Java date/time (`Date`, `GregorianCalendar`, `SimpleDateFormat`, `TimeZone`) and Jackrabbit `ISO8601` as froe uses them

Target: the JVM in the pinned image (Temurin 21.0.10, `apache/sling@sha256:8722cd66…`),
default locale `en_US`, default time zone `Etc/UTC` *(probed: `TimeZone.getDefault().getID()`
is `Etc/UTC`)*. Behaviour only; *(verify by probe)* marks dirty-room knowledge to be
re-established; *(probed)* marks facts run in the image while writing this spec.

## 1. Scope

| Need | Consumers (`crates/froe/src/`) |
| --- | --- |
| Hybrid Julian/Gregorian calendar date ↔ day number, in UTC | `tika/javatime/mod.rs` users: `tika/dbf` (header date, Julian-day dates), `tika/ttf` (1904-epoch stamps), all PDF date paths; `Date.toString` (`tika/jlang/date.rs` before WP11, now `tika::javatime::date_to_string`) |
| Tika `DateUtils.formatDate(Calendar)`: `yyyy-MM-ddTHH:mm:ssZ` of the UTC fields | `tika/javatime::format_iso` (dbf, ttf, PDF info dates, XMP dates) |
| `new Date(ms).toString()` in `Etc/UTC` | `tika/flv/amf.rs` (AMF0 date values) |
| `SimpleDateFormat.parse(String, ParsePosition)`, English, lenient and non-lenient, for the fixed pattern lists in §5.1 | `tika/pdf/extract/dates.rs` (PDFBox 2.0.35 `DateConverter.toCalendar`), `tika/pdf/extract/xmp/date.rs` (jempbox 1.8.17 `DateConverter.toCalendar`) |
| `GregorianCalendar` field resolution, `computeTime`, non-lenient validation | the two PDF date converters (via the parser and directly: PDFBox's big-endian date reader sets fields on a non-lenient calendar; jempbox sets fields on a lenient one) |
| `TimeZone.getTimeZone(id)`, zone offsets at an instant / for a wall time, DST savings | PDF date converters (zone suffixes, `z` pattern), signature-date formatting, Jackrabbit `ISO8601` |
| `SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ssZ", Locale.ROOT).format` in a calendar's zone | `tika/pdf/extract/dates.rs` (`signature_date`) |
| Jackrabbit `ISO8601.parse` / `ISO8601.format` (jcr-commons 2.22.3, Apache-2.0) | `java/iso8601.rs` → `writer/content_edit/**` (dates in properties, `jcr:created`, constraints, conversions, version history, index `lastUpdated`), `index/lucene/documents` (DATE fields), `writer/maintenance/planning/version_storage.rs` |
| Current year / now | dbf two-digit year pivot, `SimpleDateFormat` default century |

Not needed: formatting with `SimpleDateFormat` beyond the single pattern above, any locale
other than English/ROOT, `Calendar.add/roll`, week fields (`w`, `W`, `F`, `D`, `u`, `k`, `K`, `S`,
`G`, `Y`, `X`, `Z`/`X` parsing), `java.time`.

## 2. Data that may be used as-is ("data, kept")
*Amended after WP11:* the two files below and their generators were deleted with the old
port. WP11 regenerated both through public API only, with
`tests/fixtures/clean-room/wp11-legacy-datetime/LegacyDateTimeProbe.java`, as
`crates/froe/src/tika/javatime/zones.tsv` (632 IDs, tzdata 2025b; 289 recorded as aliases of
an earlier ID with the same offsets everywhere; whole-second instants and offsets; changes
from 1900-01-01T00:00Z to 2100, minus the trailing changes the yearly rule predicts) and
`zone-names.tsv` (602 rows in `getZoneStrings()` order, §5.6). The text below describes the
deleted files and is kept for the record.
- `crates/froe/src/tika/javatime/zones.txt` — every `TimeZone.getAvailableIDs()` entry of the
  image with its legacy zone data (raw offset, DST savings, transition instants and offsets,
  and the recurring rule used after the last transition). Dumped from the running JVM by
  `crates/froe/tests/fixtures/tika/generator/TzDump.java` and compacted by `compact_zones.py`.
  Origin: IANA tzdb as compiled into the image's `tzdb.dat` (public domain). Caveat: the dumper
  reads private fields by reflection, so the file's *layout* mirrors the JDK's internal
  representation. The clean-room implementer may keep it and read it according to §4.3 (which
  is phrased in public `SimpleTimeZone` terms), or — preferred — regenerate an equivalent table
  through public API only (see §8.4) in a layout of their own.
- `crates/froe/src/tika/javatime/zone_names.txt` — English zone display names
  (`DateFormatSymbols.getInstance(Locale.ENGLISH).getZoneStrings()` rows: ID, long standard,
  short standard, long daylight, short daylight), dumped by
  `tests/fixtures/tika/generator/ZoneNames.java` (CLDR-derived, Unicode licence). The row
  **order** matters (§5.6). Same caveat: the dumper reaches a private method to get the rows in
  the order the parser scans them; regenerate through `getZoneStrings()` if that order agrees
  *(verify by probe)*.
- English month/weekday/AM-PM names (§5.4) are `DateFormatSymbols(Locale.ENGLISH)` data.

## 3. The calendar (hybrid Julian/Gregorian, UTC)

Public reference: `java.util.GregorianCalendar` class Javadoc (cutover, Julian leap rule,
lenient vs non-lenient), `Calendar` class Javadoc ("Calendar Fields Resolution", leniency).
- Day numbers are days since 1970-01-01 (proleptic arithmetic on 86 400 000 ms days, floor
  division for negative instants).
- From 1582-10-15 (day −141 427, instant −12 219 292 800 000 ms) the Gregorian calendar; before
  it the Julian calendar (leap year every 4 years, including years ≤ 0). 1582-10-04 (Julian) is
  followed by 1582-10-15.
- Years: astronomical year 0 = 1 BC. `Calendar.YEAR` is the year **of era** (1 BC → 1, 2 BC → 2)
  and `ERA` is 0 (BC) or 1 (AD).
- Weekday: 1970-01-01 is a Thursday; weekdays continue uninterrupted across the cutover.
- Range: instants over the whole `long` range are valid (`Long.MIN_VALUE` is in 292 269 055 BC,
  `Long.MAX_VALUE` in AD 292 278 994).

### 3.1 From fields to an instant (`computeTime`)
Fields relevant to froe: `ERA, YEAR, MONTH (0-based), DAY_OF_MONTH, DAY_OF_WEEK, AM_PM, HOUR,
HOUR_OF_DAY, MINUTE, SECOND, MILLISECOND, ZONE_OFFSET, DST_OFFSET`. Each field is either unset
or set, and set fields have a recency order. Behaviour (from the `Calendar` Javadoc rules,
restricted to the combinations froe produces):
- Unset `YEAR` = 1970, unset `ERA` = AD, unset `MONTH` = January, unset `DAY_OF_MONTH` = 1, unset
  time fields = 0. `ERA = BC` turns year `y` into astronomical `1 − y`; an `ERA` other than 0/1
  is an error (non-lenient) *(verify by probe for lenient)*. *Amended after WP11 by probe:* it
  fails with `Invalid era` even when lenient (`compute/0`).
- The date is year + month + day-of-month. `DAY_OF_WEEK` set together with a day of month does
  **not** move the date (the weekday is ignored by resolution; it is only *validated* in
  non-lenient mode, §3.2). `DAY_OF_WEEK` without `DAY_OF_MONTH` does not occur in froe's
  patterns; see §5 (*WP11 probe*) for how it resolves.
- Hour: `HOUR_OF_DAY` if it was set more recently than (`HOUR` and `AM_PM`); otherwise
  `HOUR + 12 × AM_PM` (an unset `AM_PM` counts as AM).
- Lenient carrying: out-of-range values carry arithmetically into the next larger unit (month 12
  → January of the next year, month −1 → December of the previous year, day 0 → last day of the
  previous month, hour 25 → next day 01:00, …). 32-bit field values wrap as Java `int`s
  *(verify by probe for extreme values)*. *Amended after WP11 by probe:*
  - `12 × AM_PM` wraps in 32 bits, but `HOUR + 12 × AM_PM` does not (`compute/fuzz/247`).
  - `ZONE_OFFSET + DST_OFFSET` is added in 32 bits, both when computing and when reading back
    (`compute/2312`).
  - The instant wraps as a `long`, but the local fields of an instant near
    `Long.MIN_VALUE`/`MAX_VALUE` do not (`compute/2604`;
    `format/America/New_York/-9223372036854775808`).
  - The year (including `1 − YEAR` for BC) and the months carried into it add as `int`s and
    wrap (`compute/fuzz/9894`: `YEAR=2064610187 MONTH=2090730061`).
- Calendar system choice: the date is computed in the Gregorian calendar if the year is after
  1582 and the result is on/after the cutover; in the Julian calendar if the year is before 1582
  and the result is before the cutover; for year 1582 (and the boundary cases) both are computed:
  a Gregorian result on/after the cutover wins, else a Julian result before the cutover, else
  (a date in the 10-day gap, e.g. 1582-10-10) the **Julian** reading in lenient mode
  (1582-10-10 → instant of 1582-10-20 Gregorian) and an error in non-lenient mode
  (`"10/10/1582"` with `M/d/yy` non-lenient → `ParseException` *(probed)*).
  *Amended after WP11 by probe* (`compute-grid/L/1582/9`, `…/L/1583/-3`; `067/17/1580` with
  `MM/dd/yyyy`):
  - A `YEAR` set (after `ERA`) before 1582 is always Julian, even when months carry the date
    past the cutover: `067/17/1580` → 1585-07-17 *Julian*.
  - Otherwise the day number decides: Gregorian if on or after the cutover, else Julian if
    before it, else the gap rule above.
  - Whole days of time-of-day overflow are added to the day of month **before** that choice:
    `1582-10-14` lenient with `HOUR_OF_DAY=24` → 1582-10-15 Gregorian.
- Zone: local wall time minus the zone offsets. If `ZONE_OFFSET`/`DST_OFFSET` are set (a parsed
  zone), those values are used; otherwise the calendar's time zone supplies the raw and DST
  offsets **for that wall time** (§4.4).

### 3.2 Non-lenient validation
- Before computing, every set field must lie in the field's overall range: `ERA` 0–1, `YEAR`
  1–292 278 994, `MONTH` 0–11, `DAY_OF_MONTH` 1–31, `DAY_OF_WEEK` 1–7, `AM_PM` 0–1, `HOUR` 0–11,
  `HOUR_OF_DAY` 0–23, `MINUTE`/`SECOND` 0–59, `MILLISECOND` 0–999, `ZONE_OFFSET`
  −13 h…+14 h, `DST_OFFSET` 0–2 h (`getMinimum`/`getMaximum` Javadoc values; *verify by probe*).
- After computing, the instant is converted back to fields (in the same zone, keeping any
  parsed offsets) and every field that was set must read back unchanged; otherwise the result
  is an error. This rejects e.g. 2001-02-29, Jan 32 (`"Monday, Jan 32, 15"` → `null`
  *(probed)*), dates in the cutover gap, and a weekday that does not match the date
  *(verify by probe: `"Tuesday, Jan 05, 15"` with `EEEE, MMM dd, yy` non-lenient → null)*.
- *Amended after WP11 by probe:* the range check runs in field order (`ERA`, `YEAR`, `MONTH`,
  …), and its message is the field's name. A date in the cutover gap fails with
  `the specified date doesn't exist`. A field that reads back differently fails with
  `FIELD: set -> read`. Read-back uses the offsets of §3.3, so a non-lenient wall time in a
  DST gap fails (`compute/3221`: `America/New_York`, 2001-04-01 02:30 → `HOUR_OF_DAY: 2 -> 3`).

### 3.3 From an instant to fields (`computeFields`)
Local time = instant + raw offset + DST offset (from the zone at that instant, unless parsed
offsets are kept); then the hybrid date (§3), hour/min/sec/ms by floor arithmetic.
*Amended after WP11 by probe:* after `computeTime`, `ZONE_OFFSET`/`DST_OFFSET` read back as set
if they were set, otherwise as the zone's offsets at the **computed** instant. A lenient wall
time in a gap therefore reads back an hour later: 03:30 with 1 h DST (`compute/3156`).

## 4. Time zones

### 4.1 `TimeZone.getTimeZone(String id)` (Javadoc of `TimeZone`)
1. An ID in the image's zone list (case-sensitive) → that zone, ID unchanged. This includes the
   legacy three-letter IDs the JDK still lists (`EST` = fixed −05:00 *(probed)*, `UTC`, `GMT0`,
   `PST`, …) with the JDK's own meaning for each; `est` → GMT *(probed)*.
2. Else a custom ID: `GMT` + `+`|`-` + `h`, `hh`, `hmm`/`hhmm` (3–4 digits: last two are
   minutes), `h:mm` or `hh:mm`; ASCII digits; hours ≤ 23, minutes ≤ 59. Result: a fixed-offset
   zone with normalized ID `GMT±hh:mm` (`GMT+5` → `GMT+05:00`, `GMT+0530` → `GMT+05:30`);
   a zero offset keeps its sign (`GMT-0` → `GMT-00:00`) *(probed)*.
3. Anything else (`GMT+24`, `GMT+5:3`, `gmt+5`, `Z`, `Foo`, empty) → the `GMT` zone, offset 0,
   ID `GMT` *(probed)*.

### 4.2 Offsets
For a zone and a UTC instant: raw offset and DST offset (ms), as `TimeZone.getOffset(long)`
(their sum) and `inDaylightTime` reveal. For table zones the data is the tzdb history *as the
legacy API exposes it*, which differs from `java.time` in two observable ways
*(verify by probe)*:
- before the first recorded transition the zone reports its earliest *standard* offset of the
  legacy table (e.g. `America/New_York` in 1653 → −05:00, DST 0), not local mean time;
- after the last recorded transition (year 2037) a recurring yearly daylight rule applies
  (e.g. `America/New_York` 2100-07-01 → −05:00 + 1 h DST).
- Negative-DST and half-hour-DST zones are reported as the legacy API reports them
  (`Australia/Lord_Howe`: raw +10:30, DST 0:30 in southern summer; *(verify by probe)* for
  `Europe/Dublin`).
`getDSTSavings()` is needed for zone-name parsing (§5.6).

*Amended after WP11 by probe* (`zone-points.tsv.gz`, `zones.tsv`); this corrects the first two
points above:
- **Before the first recorded change (1900-01-01T00:00Z)** every zone reports its *current*
  raw offset (`getRawOffset()`) with DST 0: `Asia/Kolkata` +05:30 (not +05:21:10),
  `Pacific/Apia` +13:00. If a zone's offsets at that instant differ, it has a recorded change
  there.
- **Recorded changes run to 2100, not 2037.** `Asia/Gaza` and `Asia/Hebron` keep irregular
  changes until 2086.
- **The yearly rule** applies after the recorded changes, and only to zones whose
  `useDaylightTime()` is true. `Africa/Casablanca` and `Africa/El_Aaiun` have DST 0 from 2087
  on. New York in 2100 does have DST.
- **In the last year of the `long` range** (292278994) only the changes back to standard time
  happen. New York stays on standard time all year. `Australia/Lord_Howe` keeps the DST begun
  in October 292278993 until its April change (`zone-points/Australia/Lord_Howe` at
  `9223372017090000000` and `9223372026000000000`).
- **State kept by an instance.** A `TimeZone` instance that has answered for an instant in
  year 292278994 through a calendar later reports DST for far-future instants where a fresh
  instance does not (`Australia/Lord_Howe` 2108-06-22: +10:30 fresh, +11:00 after such a
  query). `getTimeZone` returns a fresh instance on each call, so froe models the fresh
  instance with no state.

### 4.3 Recurring rule (public `SimpleTimeZone` semantics)
The post-table rule is a `SimpleTimeZone`-style rule described entirely by that class's Javadoc:
start and end each given as month + (day-of-month | n-th weekday of month (negative n counts
from the end) | first weekday on/after a day | last weekday on/before a day) + time of day in
wall, standard or UTC time; DST savings amount. Implementations may evaluate it in any way that
gives the same offsets.
*Amended after WP11 by probe:* the legacy rule is not always the public `java.time` rule. For
`Asia/Gaza` and `Asia/Hebron` it is "Saturday on or after **25** March / 25 October", one day
later than `ZoneRules.getTransitionRules()` (24th), so in years where the 24th is a Saturday
the change moves a week (`zone-digest/Asia/Gaza/2366841600000`). Fit the rule by checking the
public rule and its day shifts against 2101–2400.

### 4.4 Wall time → instant (used by `computeTime`)
For a local wall time the offsets are the zone's offsets at the instant that wall time denotes.
In a spring-forward gap and in a fall-back overlap the legacy calendar's choice must be pinned
by probe *(verify by probe: parse `"2001-04-01 02:30"` and `"2001-10-28 01:30"` in
`America/New_York` lenient, and the same around a southern-hemisphere transition)*.
*Settled by probe in WP11* (`wall-selected.tsv.gz`, `wall-all.tsv.gz`):
- The offsets are those of the last change whose own wall time (its instant plus its new
  offsets) is at or before the wall time. Before the first change's wall time, the zone's
  offsets before that change apply.
- So a wall time in a gap reads with the offsets before the change (the instant lands after
  the change and reads back moved forward). A wall time in an overlap reads with the offsets
  after the change (the later instant).
- This holds for DST changes, raw-offset changes and both at once: `wall/America/New_York/…`,
  `wall/Australia/Lord_Howe/352216800000`, `wall/Europe/Dublin/-1680471279000`,
  `wall/Asia/Kolkata/-2019705670000`, `wall/Pacific/Apia/1325239200000`.

## 5. `SimpleDateFormat.parse(text, ParsePosition)` (English, the subset froe uses)

Public reference: `java.text.SimpleDateFormat` Javadoc (pattern letters, "Number", "Year",
"Text", "General time zone" parsing rules, two-digit year rule), `DateFormat#parse`,
`DateFormat#setLenient`, `DecimalFormat` Javadoc (parsing).

### 5.1 Patterns that must work
- PDFBox: `EEEE, dd MMM yy hh:mm:ss a`, `EEEE, MMM dd, yy hh:mm:ss a`,
  `EEEE, MMM dd, yy 'at' hh:mma`, `EEEE, MMM dd, yy`, `EEEE MMM dd, yy HH:mm:ss`,
  `EEEE MMM dd HH:mm:ss z yy`, `EEEE MMM dd HH:mm:ss yy` (alpha-start); `dd MMM yy HH:mm:ss`,
  `dd MMM yy HH:mm`, `yyyy MMM d`, `yyyymmddhh:mm:ss` (sic: `mm` is minutes),
  `H:m M/d/yy`, `M/d/yy HH:mm:ss`, `M/d/yy HH:mm`, `M/d/yy` (digit-start). `Locale.ENGLISH`,
  non-lenient.
- jempbox: `EEEE, dd MMM yyyy hh:mm:ss a`, `EEEE, MMM dd, yyyy hh:mm:ss a`,
  `yyyy-MM-dd'T'HH:mm:ss'Z'`, `yyyy-MM-dd'T'HH:mm:ssz`, `MM/dd/yyyy hh:mm:ss`, `MM/dd/yyyy`,
  `EEEE, MMM dd, yyyy`, `EEEE MMM dd, yyyy HH:mm:ss`, `EEEE MMM dd HH:mm:ss z yyyy`,
  `EEEE, MMM dd, yyyy 'at' hh:mma`. Default locale `en_US`, lenient.
- Pattern syntax: ASCII letters are fields (a run of the same letter = one field of that width);
  `'…'` quotes literal text (`''` a quote); every other character is a literal.

### 5.2 General parse behaviour
- Parsing starts at the `ParsePosition` index and proceeds field by field; text after the last
  pattern element is left unparsed (the end index is reported). Literal pattern characters
  must match exactly (no case folding, no whitespace skipping). Failure → `null` with an error
  index (`parse(String)` → `ParseException("Unparseable date: \"…\"")`).
- Before each field (but not before literals) spaces and tabs are skipped. **Text fields
  (month names, weekdays, AM/PM) are matched at the position before that skip** *(verify by
  probe: `"Monday,  Jan 05, 15"` (two spaces) with `EEEE, MMM dd, yy`)*.
  *Amended after WP11 by probe* (`parse/fuzz/2535`; `parse.tsv.gz`):
  - Whitespace that runs to the end of the text fails the field at its start, before the
    skip: `"15  "` with `yyyy MMM d` → error index 3.
  - Zone *names* are matched after the skip: `10:00:00   EST 2015` parses.
- A fresh calendar per parse in the formatter's time zone (default `Etc/UTC`); the result is
  `computeTime` (§3.1) with the formatter's leniency; a non-lenient failure → `null`.

### 5.3 Numbers (`y`, `M`/`MM`, `d`, `H`, `h`, `m`, `s`)
Read like `NumberFormat.getIntegerInstance(locale)` parsing (`DecimalFormat`, integer-only, no
grouping), then truncated to `int`:
- Optional `-` (no `+`). Digits: any Unicode `Nd` code unit (as `Character.digit`), leading
  zeros skipped. Stops at the first non-digit; a `.` stops it (integer-only: `12.5` → 12, end
  after `12`).
- `NaN` → 0; `∞` (U+221E) → `Integer.MAX_VALUE` (with `-`: `Integer.MIN_VALUE`).
- An uppercase `E` followed by an optional `-` and digits is an exponent (`2E3` → 2000,
  `1E-1` → 0 consuming all four chars; `1E` → 1 ending before `E`). *Amended after WP11 by
  probe* (`number.tsv`):
  - The exponent is read as a `long`. One that overflows a `long` is not read at all, and the
    number ends before `E`.
  - Only the exponent's low 32 bits count, added in 32 bits to the number of significant
    digits: `12E3456789012` → 0.0, `1E4294967297` → 10, `1E-3456789012` → ∞
    (`Integer.MAX_VALUE`), `1E9223372036854775807` → 0.1.
  - Exponent digits may be any Unicode decimal digit: `1E١` → 10.
  - jempbox's fixture `01/02/12E3456789012` depends on this.
- Values beyond `long` saturate through `double` → `int` (`99999999999999999999` →
  `Integer.MAX_VALUE`); values within `long` but beyond `int` keep the low 32 bits
  (`4294967297` → 1).
- Width limit: when a numeric field is immediately followed by another numeric field in the
  pattern (no literal between, e.g. `yyyymmddhh`), it reads at most its pattern width in
  characters (counted from the field's start position, before whitespace skipping).
  Otherwise it reads as many digits as present. *Amended after WP11 by probe*
  (`parse/fuzz/41`: `19794` with `yyyymmddhh:mm:ss` → error 4; `parse/fuzz/187`: `206` →
  error 0):
  - Such a field needs its whole width inside the text, counted from its start before the
    skip. If the text is shorter, the field fails with the error index after the skip
    (`" 2"` → 1).
  - Inside the width the number may be shorter: in `1979 4…`, `mm` reads `4`.
- `M`/`MM`: value − 1. `h`: 1–12 with 12 → 0; outside 1–12 fails in non-lenient mode.
  `H`, `m`, `s`, `d`: as read. *(WP11 probe: a non-lenient `h` outside 1–12 fails with the
  error index at the end of the number.)*
- Year: with `y`/`yy` (width ≤ 2) and **exactly two** digit characters consumed, the
  two-digit-year rule: the year is placed in the century starting at the formatter's
  "default century start" = creation time − 80 years (`Calendar.add(YEAR, -80)`, day clamped
  to the month length). Two digits below the start year's last two digits → next century,
  above → same century, equal → ambiguous: resolved after parsing by adding 100 years if the
  parsed instant is earlier than the century start instant. Examples on 2026-12-10:
  `1/1/45` → 2045, `1/1/47` → 1947, `1/1/123` → year 123 *(probed)*. `yyyy` (and any
  non-two-digit text) takes the number literally (`"…, 2015"` with `yy` → 2015 *(probed)*).
  Tests must not rely on years that the moving pivot crosses. *(WP11 probe: the default
  century start is `now − 80 years` at millisecond precision; froe takes "now" from
  `SystemTime::now`, and the parse vectors that depend on it record the run's century
  start.)*

### 5.4 Text (`MMM`+, `EEEE`/`E`, `a`)
- Case-insensitive match (per-character upper/lower folding as `String.regionMatches(true,…)`)
  of the longest English name at the position: months `Jan…Dec` and `January…December`
  (any width ≥ 3); weekdays — full names tried first, then `Sun…Sat` (any width) — e.g.
  `"mon, JAN 5"` matches `EEEE, MMM` *(probed)*; AM/PM markers `AM`, `PM`.
- `EEEE` sets `DAY_OF_WEEK` (validated only, §3.2). `a` sets `AM_PM`.

### 5.5 `z` (general time zone)
At the field position (after whitespace skipping):
- `+` or `-`: an RFC-822-style offset `hhmm` (two hour digits ≤ 23, two minute digits ≤ 59,
  ASCII); sets the zone offset, DST 0.
- `GMT` (case-insensitive): alone → offset 0, DST 0; followed by `+`/`-` → `h:mm` or `hh:mm`
  (colon mandatory, ASCII digits, hours ≤ 23, minutes ≤ 59).
- Otherwise a zone *name* (§5.6). Failure of all → the field fails.

*Amended after WP11 by probe* (`parse.tsv.gz`: `GMT+23:60`, `GMT+05:3`, `GMT+24:00`, `+2400`;
`parse/fuzz/4459`):
- **Error indexes.** A missing digit fails at that digit. Hours over 23 or minutes over 59
  fail at the pair's **second** digit: `+2400` → at the `4`; `GMT+23:60` → at the `0`.
- **Hour digits after `GMT±`.** A second hour digit is taken only when the two-digit value is
  ≤ 23, so `GMT+24:00` then misses its `:` at the `4`.
- **Where `GMT` is recognised.** Only at the field's position *before* whitespace skipping.
  After skipped whitespace, `GMT` matches as a zone name (zone `GMT`), and a following
  `+05:30` is left to the next pattern element: `10:00:00  GMT+05:30` → error at the `+`.
- **`+`/`-` offsets** are read after the skip.

### 5.6 Zone names
- Candidates: the rows of `zone-names.tsv` (it replaced `zone_names.txt` in WP11). The row
  for the calendar's current zone is tried first, then the row of the default zone
  (`Etc/UTC`), then every row in file order; within a
  row the four names are tried in the order long-standard, short-standard, long-daylight,
  short-daylight; the first case-insensitive prefix match wins (not the longest).
- A match switches the calendar's zone to `TimeZone.getTimeZone(row ID)`. Offsets:
  a standard name → DST offset 0 (raw from the zone at the computed instant); a daylight name →
  DST offset = the zone's `getDSTSavings()`; if the matched standard name equals the
  corresponding daylight name (case-insensitively), or a daylight name matched in a zone with
  no DST savings, neither offset is forced and the zone's own rules apply *(verify by probe:
  `EST`, `EDT`, `CST`, `IST`, `GMT`, `UTC`, `PST` against `EEEE MMM dd HH:mm:ss z yyyy` in
  January and July)*.
- The zone of the calendar after parsing is observable to PDFBox (signature date formatting).
- *Settled by probe in WP11:* the file order is the order of
  `DateFormatSymbols.getZoneStrings()` (602 rows), so `BST` → `Europe/Jersey`, `IST` →
  `Asia/Jerusalem`, `SST` → `Pacific/Midway`. Only the four standard and daylight names are
  tried; generic names (`Pacific Time`, `PT`) are not. A failure after a name matched leaves
  the calendar in the matched zone (`parse/fuzz/22`).
- *WP11 probe (follow-up, implemented):* `DAY_OF_WEEK` without `DAY_OF_MONTH` resolves to
  that weekday on or before the 7th of the month, i.e. its first occurrence (the probe's `en_US` calendar: first day of week Sunday, minimal days 1; `WEEK_OF_MONTH`, `WEEK_OF_YEAR` and `DAY_OF_WEEK_IN_MONTH` are never set). `DAY_OF_WEEK − 1` wraps in 32 bits; whole days of time-of-day overflow are added after. The calendar is chosen by the 1st (plus the overflow); a strict weekday counted on the Julian side that lands past the cutover (Friday–Sunday of October 1582) fails with `the specified date doesn't exist`. froe never produces it (§3.1).

## 6. Output formats

### 6.1 `Date.toString()` (Javadoc of `java.util.Date#toString`) in `Etc/UTC`
`EEE MMM dd HH:mm:ss zzz yyyy`: English 3-letter weekday and month, two-digit day, `HH:mm:ss`,
the zone's short name `UTC`, then the year **of era without padding and without era marker**
(`Thu Jan 01 00:00:00 UTC 1970`; year 1 → `… UTC 1`; `Long.MIN_VALUE` →
`Sun Dec 02 16:47:04 UTC 292269055` (a BC year printed as positive) *(probed)*). Hybrid calendar:
`-12219292800001` → `Thu Oct 04 23:59:59 UTC 1582` *(probed)*. Pinned vectors: §9.

### 6.2 Tika `DateUtils.formatDate(Calendar)` (tika-core, Apache-2.0)
The calendar switched to UTC, then `%04d-%02d-%02dT%02d:%02d:%02dZ` of YEAR (year of era —
BC years print as their positive year of era), MONTH+1, DAY_OF_MONTH, HOUR_OF_DAY, MINUTE,
SECOND; milliseconds dropped (floor). `-1` → `1969-12-31T23:59:59Z`.

### 6.3 `SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ssZ", Locale.ROOT)` format in the calendar's zone
Fields from §3.3 in that zone; `yyyy` = year of era, zero-padded to at least 4 digits; `Z` =
`+hhmm`/`-hhmm` of raw + DST offset (zero → `+0000`).

### 6.4 Jackrabbit `ISO8601` (jcr-commons 2.22.3, Apache-2.0; behaviour already specified in
`docs/analysis/lucene-oak-analysis.md` §0.4/§8.4 and `write-session-semantics.md` §9.3)
- Parse: `[+|-]YYYY-MM-DDThh:mm:ss.SSSTZD` exactly — fixed-width fields read with
  `Integer.parseInt` (so any BMP `Nd` digit, and a sign inside a field is accepted where
  `parseInt` accepts it *(verify by probe: `"+001-01-01T…"`)*); milliseconds mandatory, exactly
  3 digits; TZD = `Z`, or the remainder used as `TimeZone.getTimeZone("GMT" + TZD)` and accepted
  only if the resulting zone's ID equals `"GMT" + TZD` — so empty TZD and `0` (`GMT0`) are UTC,
  `±hh:mm` accepted, `+0`, `+00`, `+0100`, `+1:00` rejected. Leading `-` or year `0000` means BC
  (astronomical year = −digits). Non-lenient calendar: impossible dates and the 1582 gap → null.
  Years beyond ±9999 not representable.
- Format: `[-]YYYY-MM-DDThh:mm:ss.SSS` + `Z` for a zero offset or `±hh:mm`; year astronomical
  (BC printed with `-`, year 0 as `0000`); hybrid calendar; a year outside ±9999 is an error.

### 6.5 Other helpers
- dbf: day number → hybrid date; Gregorian month start with lenient month carry; Julian-day
  dates (`JD − 2 440 588` = days since epoch); current UTC year.
- ttf: seconds since 1904-01-01 → §6.2 (wrapping 64-bit arithmetic).

## 7. Public references
- Javadoc (Java SE 21): `java.util.Date#toString`, `java.util.Calendar` (class doc: fields,
  leniency, resolution), `java.util.GregorianCalendar` (class doc: cutover, Julian rules,
  `getMinimum`/`getMaximum` table), `java.util.TimeZone` (class doc: custom IDs,
  `getTimeZone`), `java.util.SimpleTimeZone` (rule modes), `java.text.SimpleDateFormat`
  (pattern letters, parsing of Number/Year/Text/zone, default century), `java.text.DateFormat`,
  `java.text.DecimalFormat` (parsing, special values), `java.text.DateFormatSymbols`.
- IANA Time Zone Database (as shipped in Temurin 21.0.10's `tzdb.dat`; record the tzdata
  version: `java -XshowSettings:properties` or `lib/tzdb.dat` header).
- Calendrical arithmetic: E. M. Reingold & N. Dershowitz, *Calendrical Calculations*
  (fixed-day formulas for Julian/Gregorian), or H. Hinnant's public-domain `civil_from_days`.
- Jackrabbit jcr-commons 2.22.3 `org.apache.jackrabbit.util.ISO8601` (Apache-2.0 source may be read).
- PDFBox 2.0.35 `org.apache.pdfbox.util.DateConverter`, jempbox 1.8.17 `DateConverter`,
  Tika `DateUtils` (Apache-2.0).

## 8. Black-box probe plan
1. Calendar: for every day from −200 000 to +200 000 days around the cutover and 10⁵ random
   `long` instants: `new Date(t).toString()`, and a UTC `GregorianCalendar`'s
   `ERA, YEAR, MONTH, DAY_OF_MONTH, DAY_OF_WEEK, HOUR_OF_DAY…MILLISECOND`.
2. `computeTime`: lenient and non-lenient calendars with `set(Y,M,D,h,m,s)` over years
   {−5, 0, 1, 4, 100, 1500, 1582, 1583, 1900, 2000, 2001}, months −13…24, days −40…40, hours
   −25…49; record `getTimeInMillis()` or the exception class. Add weekday-mismatch,
   `HOUR`+`AM_PM` vs `HOUR_OF_DAY` recency cases, and `ERA=0`.
3. `TimeZone.getTimeZone` over: every available ID, lower/upper-cased variants, and a generated
   list of `GMT`-prefixed strings (all sign/digit/colon shapes up to 6 chars after `GMT`); record
   `getID()` and `getRawOffset()`.
4. Zone data (public API only): for every available ID, `getRawOffset`, `getDSTSavings`,
   `useDaylightTime`, and `getOffset(t)`/`inDaylightTime(new Date(t))` at every transition
   instant reported by `toZoneId().getRules().getTransitions()` ±1 ms, at hourly samples
   1900–2040 (digest per zone + full rows where they differ from java.time), and yearly samples
   2038–2200 for the recurring rule; also a few instants in 1600–1850.
5. `SimpleDateFormat.parse(text, pos)` for each pattern in §5.1 (lenient and non-lenient,
   ENGLISH and en_US) over a generated corpus: valid dates, case variants, extra/missing
   whitespace before names and numbers, Unicode digits, `-`, `NaN`, `∞`, exponents, overlong
   numbers, every zone name of `zone-names.tsv` and `GMT±…`/`±hhmm` forms, trailing text. Record
   `time`, end index, error index, and the calendar's zone ID after parsing (via
   `getCalendar().getTimeZone()`). Pin "now" by running the corpus with a fixed default-century
   start (`set2DigitYearStart`) **and** once with the default, to also test the default rule.
6. Jackrabbit `ISO8601.parse/format` corpus (jcr-commons on the class path): designators,
   signs, Unicode digits, gap dates, ±9999 boundaries.
7. Existing generators `tests/fixtures/tika/generator/PdfDates.java` and `XmpDates.java`
   already produce black-box vectors for the PDF converters; re-run and diff.

## 9. Existing froe tests/fixtures that pin this behaviour (keep passing)
- `crates/froe/src/tika/jlang/date.rs` tests (`dates_print_as_java_prints_them`,
  `julian_dates_print_as_java_prints_them`). That file was deleted in WP11:
  `Date.toString` is now `tika::javatime::date_to_string`, pinned by the WP11 probe vectors.
- `crates/froe/src/tika/javatime/{mod.rs, calendar.rs, zone.rs, simple_date.rs}` tests
  (deleted with the old port in WP11; now `tika/javatime/{mod,gregorian,time_zone,date_format}.rs`
  and `tika/javatime/probe_tests.rs` over `tests/fixtures/clean-room/wp11-legacy-datetime/`).
- `crates/froe/src/tika/pdf/extract/dates.rs` (`dates_follow_the_images_pdfbox`, fixture
  `tests/fixtures/tika/pdf-gaps/pdfbox-dates.txt`, packed in the fixtures archive) and
  `tika/pdf/extract/xmp/date.rs` (`dates_follow_the_images_jempbox`, fixtures
  `pdf-xmp/dates.txt`, `pdf-gaps/jempbox-dates.txt`) — black-box vectors.
- `crates/froe/src/java/iso8601.rs` tests; writer/index tests using `parse_epoch_milliseconds`
  (`writer/content_edit/index_maintenance/*_tests.rs`), session value/constraint tests.
- Tika corpora for dbf, ttf, flv, pdf (`tests/fixtures/tika/{dbf,ttf,flv,pdf*}`).
Test inputs in the javatime unit tests are mostly hand-computed expectations stated in public
terms (dates, offsets); none restate JDK internals except the field-index constants and
`Fields::set/replace` API the tests drive — those tests must be rewritten against the new API,
keeping their input/expected pairs.

## 10. Acceptance criteria
1. Every corpus of §8 reproduces the image byte for byte (strings) or value for value
   (instants, offsets, end/error indices, zone IDs).
2. The PDF date fixtures (≥400 PDFBox lines, ≥120 jempbox lines) and all tests in §9 pass.
3. No pattern letter, zone or locale beyond §1/§5.1 is implemented without a consumer.
4. If `zones.txt` is replaced (WP11 replaced it with `zones.tsv`), the replacement is generated by a black-box program using only
   public API and its output agrees with §8.4 at every sampled instant.
