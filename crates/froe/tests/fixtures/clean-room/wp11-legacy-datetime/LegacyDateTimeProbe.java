// WP11 probe: legacy java.util date/time in the pinned image, as froe's
// Tika, PDFBox and jempbox paths use it (docs/clean-room/spec-java-legacy-datetime.md).
//
// Public API only (process.md §2.1.5): java.util.{Date, Calendar,
// GregorianCalendar, TimeZone, SimpleTimeZone}, java.text.{SimpleDateFormat,
// DateFormatSymbols, ParsePosition, ParseException} and, to propose
// candidate transition instants and the recurring yearly rules, the public
// java.time.zone API. Every zone value recorded comes from the legacy API.
//
//   java LegacyDateTimeProbe.java zones                  zone table (froe's data file)
//   java LegacyDateTimeProbe.java zone-names             English zone names (froe's data file)
//   java LegacyDateTimeProbe.java zone-digest FROM TO STEP   per-zone digest of offsets on a grid
//   java LegacyDateTimeProbe.java zone-points            offsets at hand-picked instants, every zone
//   java LegacyDateTimeProbe.java wall ZONES|all         wall time -> instant around every transition
//   java LegacyDateTimeProbe.java get-time-zone          TimeZone.getTimeZone over IDs and custom forms
//   java LegacyDateTimeProbe.java dates                  Date.toString and fields, hand-picked
//   java LegacyDateTimeProbe.java date-digest FROM TO BLOCK  Date.toString and fields, every day
//   java LegacyDateTimeProbe.java date-fuzz SEED COUNT   random instants
//   java LegacyDateTimeProbe.java compute                calendar set sequences, hand-picked
//   java LegacyDateTimeProbe.java compute-grid           the spec's year x month x day x hour grid (digests)
//   java LegacyDateTimeProbe.java week-grid              DAY_OF_WEEK without DAY_OF_MONTH: year x month x weekday x hour (digests)
//   java LegacyDateTimeProbe.java compute-fuzz SEED COUNT  random set sequences
//   java LegacyDateTimeProbe.java parse                  SimpleDateFormat.parse, hand-picked
//   java LegacyDateTimeProbe.java parse-fuzz SEED COUNT  generated parse inputs
//   java LegacyDateTimeProbe.java format                 yyyy-MM-dd'T'HH:mm:ssZ in a calendar's zone
//   java LegacyDateTimeProbe.java number                 a SimpleDateFormat's number parser: digits, exponents
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.text.DateFormatSymbols;
import java.text.NumberFormat;
import java.text.ParseException;
import java.text.ParsePosition;
import java.text.SimpleDateFormat;
import java.time.LocalDate;
import java.time.LocalDateTime;
import java.time.ZoneOffset;
import java.time.zone.ZoneOffsetTransition;
import java.time.zone.ZoneOffsetTransitionRule;
import java.time.zone.ZoneRules;
import java.time.zone.ZoneRulesProvider;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Calendar;
import java.util.Date;
import java.util.GregorianCalendar;
import java.util.HashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.SimpleTimeZone;
import java.util.Set;
import java.util.SplittableRandom;
import java.util.TimeZone;
import java.util.TreeSet;

public class LegacyDateTimeProbe {
    static final long DAY = 86_400_000L;
    static final long HOUR = 3_600_000L;

    public static void main(String[] arguments) throws IOException {
        String mode = arguments.length == 0 ? "" : arguments[0];
        try (Vectors vectors = new Vectors("LegacyDateTimeProbe")) {
            vectors.metadata("mode", String.join(" ", arguments));
            vectors.metadata("tzdata", ZoneRulesProvider.getVersions("UTC").lastKey());
            vectors.metadata("default-zone", TimeZone.getDefault().getID());
            vectors.metadata("default-locale", Locale.getDefault().toString());
            switch (mode) {
                case "zones" -> zones(vectors);
                case "zone-names" -> zoneNames(vectors);
                case "zone-digest" -> zoneDigest(vectors, Long.parseLong(arguments[1]), Long.parseLong(arguments[2]), Long.parseLong(arguments[3]));
                case "zone-points" -> zonePoints(vectors);
                case "wall" -> wall(vectors, arguments[1]);
                case "get-time-zone" -> getTimeZone(vectors);
                case "dates" -> dates(vectors);
                case "date-digest" -> dateDigest(vectors, Long.parseLong(arguments[1]), Long.parseLong(arguments[2]), Integer.parseInt(arguments[3]));
                case "date-fuzz" -> dateFuzz(vectors, seeded(vectors, arguments[1]), Integer.parseInt(arguments[2]));
                case "compute" -> compute(vectors);
                case "compute-grid" -> computeGrid(vectors);
                case "week-grid" -> weekGrid(vectors);
                case "compute-fuzz" -> computeFuzz(vectors, seeded(vectors, arguments[1]), Integer.parseInt(arguments[2]));
                case "parse" -> parse(vectors);
                case "parse-fuzz" -> parseFuzz(vectors, seeded(vectors, arguments[1]), Integer.parseInt(arguments[2]));
                case "format" -> format(vectors);
                case "number" -> number(vectors);
                default -> throw new IllegalArgumentException("unknown mode " + mode);
            }
        }
    }

    static SplittableRandom seeded(Vectors vectors, String seed) {
        vectors.metadata("seed", seed);
        return new SplittableRandom(Long.parseLong(seed));
    }

    // ---- Digests: FNV-1a 64 over the ASCII bytes of the recorded text. ----

    static final class Digest {
        long hash = 0xcbf29ce484222325L;
        long count;

        void add(String text) {
            for (int index = 0; index < text.length(); index++) {
                hash ^= text.charAt(index) & 0xff;
                hash *= 0x100000001b3L;
            }
            hash ^= '\n';
            hash *= 0x100000001b3L;
            count++;
        }

        @Override
        public String toString() {
            return count + ":" + Long.toHexString(hash);
        }
    }

    // ---- Zones ----

    /** The zone's raw and DST offsets at an instant, as a calendar in that zone reports them. */
    static int[] offsets(GregorianCalendar calendar, long instant) {
        calendar.setTimeInMillis(instant);
        return new int[] {calendar.get(Calendar.ZONE_OFFSET), calendar.get(Calendar.DST_OFFSET)};
    }

    static final long SWEEP_START = LocalDate.of(1800, 1, 1).toEpochDay() * DAY;
    /** The sweep runs to 2100: some zones keep irregular changes after 2037. */
    static final long SWEEP_END = LocalDate.of(2100, 1, 1).toEpochDay() * DAY;
    static final long RULES_FROM = LocalDate.of(2038, 1, 1).toEpochDay() * DAY;

    /**
     * The changes froe's table records: every change in (SWEEP_START,
     * SWEEP_END], less the trailing changes from 2038 on that the zone's
     * yearly rules (public `ZoneOffsetTransitionRule`) predict exactly.
     */
    static List<long[]> transitions(TimeZone zone) {
        List<long[]> found = sweep(zone);
        List<ZoneOffsetTransitionRule> rules = legacyRules(zone);
        if (!zone.useDaylightTime() || rules.isEmpty()) {
            return found;
        }
        while (!found.isEmpty()) {
            long[] last = found.get(found.size() - 1);
            if (last[0] < RULES_FROM || !predicted(rules, last)) {
                break;
            }
            found.remove(found.size() - 1);
        }
        return found;
    }

    /** Whether one of the rules makes exactly this change. */
    static boolean predicted(List<ZoneOffsetTransitionRule> rules, long[] change) {
        int year = LocalDateTime.ofEpochSecond(Math.floorDiv(change[0], 1000), 0, ZoneOffset.UTC).getYear();
        for (int candidate = year - 1; candidate <= year + 1; candidate++) {
            for (ZoneOffsetTransitionRule rule : rules) {
                ZoneOffsetTransition transition = rule.createTransition(candidate);
                long standard = rule.getStandardOffset().getTotalSeconds() * 1000L;
                long after = transition.getOffsetAfter().getTotalSeconds() * 1000L;
                if (transition.toEpochSecond() * 1000 == change[0] && change[1] == standard && change[2] == after - standard) {
                    return true;
                }
            }
        }
        return false;
    }

    /** Every instant in (SWEEP_START, SWEEP_END] where the offsets change, with the new offsets. */
    static List<long[]> sweep(TimeZone zone) {
        GregorianCalendar calendar = new GregorianCalendar(zone);
        long end = SWEEP_END;
        TreeSet<Long> points = new TreeSet<>();
        for (long instant = SWEEP_START; instant <= end; instant += DAY) {
            points.add(instant);
        }
        // Candidate instants from the public java.time rules, so that two
        // changes within one day are not missed; the values still come from
        // the legacy calendar.
        for (ZoneOffsetTransition transition : zone.toZoneId().getRules().getTransitions()) {
            long instant = transition.toEpochSecond() * 1000;
            if (instant > SWEEP_START && instant < end) {
                points.add(instant - 1);
                points.add(instant);
            }
        }
        List<long[]> found = new ArrayList<>();
        long previous = SWEEP_START;
        int[] current = offsets(calendar, SWEEP_START);
        for (long point : points) {
            if (point <= SWEEP_START) {
                continue;
            }
            int[] next = offsets(calendar, point);
            long low = previous;
            int[] lowOffsets = current;
            while (next[0] != lowOffsets[0] || next[1] != lowOffsets[1]) {
                long a = low;
                long b = point;
                while (b - a > 1) {
                    long middle = a + (b - a) / 2;
                    int[] at = offsets(calendar, middle);
                    if (at[0] == lowOffsets[0] && at[1] == lowOffsets[1]) {
                        a = middle;
                    } else {
                        b = middle;
                    }
                }
                int[] after = offsets(calendar, b);
                found.add(new long[] {b, after[0], after[1]});
                low = b;
                lowOffsets = after;
            }
            previous = point;
            current = next;
        }
        return found;
    }

    /**
     * One zone as froe's table holds it, every value in seconds:
     * `RAW SAVINGS USES_DST|INITIAL_RAW INITIAL_DST|T1 RAW DST,T2 RAW DST,...|RULES`.
     * `INITIAL` is what the zone reports before its first change. Each
     * transition instant is the delta in seconds from the previous one (the
     * first from the epoch). RULES are the zone's recurring yearly
     * transitions after the last recorded one, as the public
     * `ZoneOffsetTransitionRule` describes them, separated by `,`:
     * `MONTH DAY_INDICATOR WEEKDAY(0 none) SECOND_OF_DAY DEFINITION(U/W/S) STANDARD BEFORE AFTER`.
     */
    static String zoneRecord(TimeZone zone) {
        GregorianCalendar calendar = new GregorianCalendar(zone);
        StringBuilder out = new StringBuilder();
        out.append(zone.getRawOffset() / 1000).append(' ').append(zone.getDSTSavings() / 1000).append(' ')
            .append(zone.useDaylightTime() ? 1 : 0).append('|');
        int[] initial = offsets(calendar, SWEEP_START);
        for (long far : new long[] {Long.MIN_VALUE, -1_000_000_000_000_000L, -100_000_000_000_000L, -10_000_000_000_000L, SWEEP_START - DAY}) {
            int[] at = offsets(calendar, far);
            if (at[0] != initial[0] || at[1] != initial[1]) {
                throw new IllegalStateException("offsets change before 1800 at " + far);
            }
        }
        out.append(initial[0] / 1000).append(' ').append(initial[1] / 1000).append('|');
        long previous = 0;
        String separator = "";
        for (long[] transition : transitions(zone)) {
            if (transition[0] % 1000 != 0 || transition[1] % 1000 != 0 || transition[2] % 1000 != 0) {
                throw new IllegalStateException("sub-second transition " + Arrays.toString(transition));
            }
            out.append(separator).append(transition[0] / 1000 - previous).append(' ')
                .append(transition[1] / 1000).append(' ').append(transition[2] / 1000);
            previous = transition[0] / 1000;
            separator = ",";
        }
        out.append('|');
        separator = "";
        for (ZoneOffsetTransitionRule rule : legacyRules(zone)) {
            out.append(separator).append(rule.getMonth().getValue()).append(' ').append(rule.getDayOfMonthIndicator())
                .append(' ').append(rule.getDayOfWeek() == null ? 0 : rule.getDayOfWeek().getValue())
                .append(' ').append(rule.isMidnightEndOfDay() ? 86_400 : rule.getLocalTime().toSecondOfDay())
                .append(' ').append(rule.getTimeDefinition().name().charAt(0))
                .append(' ').append(rule.getStandardOffset().getTotalSeconds())
                .append(' ').append(rule.getOffsetBefore().getTotalSeconds())
                .append(' ').append(rule.getOffsetAfter().getTotalSeconds());
            separator = ",";
        }
        return out.toString();
    }

    /**
     * The yearly rules the legacy zone follows after its recorded changes:
     * the public `java.time` rules when the legacy offsets agree with them
     * in 2101-2400, else the first variant (each rule's day indicator moved
     * by -7..+7 days) that agrees. Fails when none does.
     */
    static List<ZoneOffsetTransitionRule> legacyRules(TimeZone zone) {
        List<ZoneOffsetTransitionRule> rules = zone.toZoneId().getRules().getTransitionRules();
        if (!zone.useDaylightTime() || rules.isEmpty() || followsRules(zone, rules)) {
            return rules;
        }
        List<List<ZoneOffsetTransitionRule>> candidates = new ArrayList<>();
        candidates.add(new ArrayList<>());
        for (ZoneOffsetTransitionRule rule : rules) {
            List<List<ZoneOffsetTransitionRule>> longer = new ArrayList<>();
            for (List<ZoneOffsetTransitionRule> prefix : candidates) {
                for (int shift = -7; shift <= 7; shift++) {
                    int day = rule.getDayOfMonthIndicator() + shift;
                    if (day < -28 || day > 31 || day == 0) {
                        continue;
                    }
                    List<ZoneOffsetTransitionRule> next = new ArrayList<>(prefix);
                    next.add(ZoneOffsetTransitionRule.of(rule.getMonth(), day, rule.getDayOfWeek(), rule.getLocalTime(),
                        rule.isMidnightEndOfDay(), rule.getTimeDefinition(), rule.getStandardOffset(), rule.getOffsetBefore(),
                        rule.getOffsetAfter()));
                    longer.add(next);
                }
            }
            candidates = longer;
        }
        for (List<ZoneOffsetTransitionRule> candidate : candidates) {
            if (followsRules(zone, candidate)) {
                return candidate;
            }
        }
        throw new IllegalStateException("no yearly rule matches the legacy zone");
    }

    /** Whether the legacy zone changes exactly as `rules` say in 2101-2400. */
    static boolean followsRules(TimeZone zone, List<ZoneOffsetTransitionRule> rules) {
        GregorianCalendar calendar = new GregorianCalendar(zone);
        for (int year = 2101; year <= 2400; year++) {
            for (ZoneOffsetTransitionRule rule : rules) {
                ZoneOffsetTransition transition = rule.createTransition(year);
                long instant = transition.toEpochSecond() * 1000;
                long standard = rule.getStandardOffset().getTotalSeconds() * 1000L;
                int[] before = offsets(calendar, instant - 1);
                int[] after = offsets(calendar, instant);
                if (before[0] != standard || before[1] != transition.getOffsetBefore().getTotalSeconds() * 1000L - standard
                    || after[0] != standard || after[1] != transition.getOffsetAfter().getTotalSeconds() * 1000L - standard) {
                    return false;
                }
            }
        }
        return true;
    }

    /** Every available ID; a zone whose record equals an earlier one's is written `=EARLIER`. */
    static void zones(Vectors vectors) {
        Map<String, String> first = new HashMap<>();
        for (String id : TimeZone.getAvailableIDs()) {
            vectors.run("zone/" + id, Vectors.escape(id), () -> {
                String record = zoneRecord(TimeZone.getTimeZone(id));
                String earlier = first.putIfAbsent(record, id);
                return earlier == null ? record : "=" + earlier;
            });
        }
    }

    /** `DateFormatSymbols.getInstance(Locale.ENGLISH).getZoneStrings()`, in its order. */
    static void zoneNames(Vectors vectors) {
        String[][] rows = DateFormatSymbols.getInstance(Locale.ENGLISH).getZoneStrings();
        for (int index = 0; index < rows.length; index++) {
            String[] row = rows[index];
            vectors.run("zone-names/" + index, Vectors.escape(row[0]), () -> String.join("\t", row));
        }
    }

    /** For every zone, a digest of `RAW,DST` at FROM, FROM + STEP, ... < TO (milliseconds). */
    static void zoneDigest(Vectors vectors, long from, long to, long step) {
        for (String id : TimeZone.getAvailableIDs()) {
            vectors.run("zone-digest/" + id + "/" + from, Vectors.escape(id), () -> {
                GregorianCalendar calendar = new GregorianCalendar(TimeZone.getTimeZone(id));
                Digest digest = new Digest();
                for (long instant = from; instant < to; instant += step) {
                    int[] at = offsets(calendar, instant);
                    digest.add(at[0] + "," + at[1]);
                }
                return digest;
            });
        }
    }

    static final long[] POINTS = {
        Long.MIN_VALUE, Long.MIN_VALUE + 1, -1_000_000_000_000_000L, -62_135_769_600_001L, -12_219_292_800_001L,
        -12_219_292_800_000L, -5_000_000_000_000L, -2_208_988_800_001L, -2_208_988_800_000L, -1, 0, 1,
        1_000_000_000_000L, 2_147_483_647_000L, 2_147_483_648_000L, 2_524_608_000_000L, 4_102_444_800_000L,
        7_258_118_400_000L, 32_503_680_000_000L, 253_402_300_800_000L, 1_000_000_000_000_000L,
        9_223_372_017_090_000_000L, 9_223_372_026_000_000_000L, Long.MAX_VALUE - 1,
        Long.MAX_VALUE,
    };

    /**
     * For every zone: `getRawOffset getDSTSavings useDaylightTime`, then
     * `RAW,DST,inDaylightTime,getOffset` at each of POINTS and at the
     * java.time-proposed transitions of 2036-2041 (+-1 ms).
     */
    static void zonePoints(Vectors vectors) {
        long from = LocalDate.of(2036, 1, 1).toEpochDay() * DAY;
        long to = LocalDate.of(2041, 1, 1).toEpochDay() * DAY;
        for (String id : TimeZone.getAvailableIDs()) {
            TimeZone zone = TimeZone.getTimeZone(id);
            vectors.run("zone-points/" + id, Vectors.escape(id), () -> {
                StringBuilder out = new StringBuilder();
                out.append(zone.getRawOffset()).append(' ').append(zone.getDSTSavings()).append(' ').append(zone.useDaylightTime());
                List<Long> instants = new ArrayList<>();
                for (long point : POINTS) {
                    instants.add(point);
                }
                ZoneRules rules = zone.toZoneId().getRules();
                ZoneOffsetTransition transition = rules.nextTransition(java.time.Instant.ofEpochMilli(from));
                while (transition != null && transition.toEpochSecond() * 1000 < to) {
                    long instant = transition.toEpochSecond() * 1000;
                    instants.add(instant - 1);
                    instants.add(instant);
                    transition = rules.nextTransition(transition.getInstant());
                }
                // A fresh zone per query: a zone instance that has answered for
                // the last year of the `long` range answers differently later.
                for (long instant : instants) {
                    int[] at = offsets(new GregorianCalendar(TimeZone.getTimeZone(id)), instant);
                    out.append(';').append(instant).append(':').append(at[0]).append(',').append(at[1]).append(',')
                        .append(TimeZone.getTimeZone(id).inDaylightTime(new Date(instant))).append(',')
                        .append(TimeZone.getTimeZone(id).getOffset(instant));
                }
                return out;
            });
        }
    }

    /** A lenient calendar in `zone` set to the wall time `wall` (milliseconds of a UTC-like clock). */
    static String wallTime(TimeZone zone, long wall, boolean lenient) {
        LocalDateTime fields = LocalDateTime.ofEpochSecond(Math.floorDiv(wall, 1000), (int) Math.floorMod(wall, 1000) * 1_000_000, ZoneOffset.UTC);
        GregorianCalendar calendar = new GregorianCalendar(zone);
        calendar.clear();
        calendar.setLenient(lenient);
        calendar.set(fields.getYear(), fields.getMonthValue() - 1, fields.getDayOfMonth(), fields.getHour(), fields.getMinute(), fields.getSecond());
        calendar.set(Calendar.MILLISECOND, fields.getNano() / 1_000_000);
        try {
            return Long.toString(calendar.getTimeInMillis());
        } catch (IllegalArgumentException failure) {
            return "!" + failure.getMessage();
        }
    }

    /**
     * For every transition T (offset before B, after A) of each zone's
     * table: wall times T+B and T+A (+-1 ms) and a 15-minute grid from
     * min(T+B, T+A) - 3 h to max + 3 h, each set on a lenient and on a
     * non-lenient calendar. One digest row per zone of `WALL:LENIENT:STRICT`;
     * with an explicit zone list, one row per transition listing them.
     */
    static void wall(Vectors vectors, String which) {
        boolean all = which.equals("all");
        String[] ids = all ? TimeZone.getAvailableIDs() : which.split(",");
        for (String id : ids) {
            TimeZone zone = TimeZone.getTimeZone(id);
            List<long[]> transitions = transitions(zone);
            if (all) {
                vectors.run("wall/" + id, Vectors.escape(id), () -> {
                    Digest digest = new Digest();
                    long[] before = initialOffsets(zone);
                    for (long[] transition : transitions) {
                        for (long wall : wallGrid(transition, before)) {
                            digest.add(wall + ":" + wallTime(zone, wall, true) + ":" + wallTime(zone, wall, false));
                        }
                        before = transition;
                    }
                    return digest;
                });
            } else {
                long[] before = initialOffsets(zone);
                for (long[] transition : transitions) {
                    long[] previous = before;
                    vectors.run("wall/" + id + "/" + transition[0], Vectors.escape(id), () -> {
                        StringBuilder out = new StringBuilder();
                        for (long wall : wallGrid(transition, previous)) {
                            out.append(wall).append(':').append(wallTime(zone, wall, true)).append(':')
                                .append(wallTime(zone, wall, false)).append(';');
                        }
                        return out;
                    });
                    before = transition;
                }
            }
        }
    }

    static long[] initialOffsets(TimeZone zone) {
        int[] at = offsets(new GregorianCalendar(zone), SWEEP_START);
        return new long[] {SWEEP_START, at[0], at[1]};
    }

    /** The wall-time grid around one transition, ascending, without duplicates. */
    static long[] wallGrid(long[] transition, long[] before) {
        long instant = transition[0];
        long wallBefore = instant + before[1] + before[2];
        long wallAfter = instant + transition[1] + transition[2];
        TreeSet<Long> walls = new TreeSet<>();
        for (long exact : new long[] {wallBefore, wallAfter}) {
            walls.add(exact - 1);
            walls.add(exact);
            walls.add(exact + 1);
        }
        long low = Math.min(wallBefore, wallAfter) - 3 * HOUR;
        long high = Math.max(wallBefore, wallAfter) + 3 * HOUR;
        long start = Math.floorDiv(low, 15 * 60_000L) * 15 * 60_000L;
        for (long wall = start; wall <= high; wall += 15 * 60_000L) {
            walls.add(wall);
        }
        return walls.stream().mapToLong(Long::longValue).toArray();
    }

    static void getTimeZone(Vectors vectors) {
        List<String> ids = new ArrayList<>(Arrays.asList(TimeZone.getAvailableIDs()));
        for (String id : TimeZone.getAvailableIDs()) {
            ids.add(id.toLowerCase(Locale.ROOT));
            ids.add(id.toUpperCase(Locale.ROOT));
            ids.add(" " + id);
            ids.add(id + " ");
        }
        ids.addAll(Arrays.asList("", "Z", "z", "Foo", "GMT", "gmt", "UTC", "utc", "UT", "Etc/GMT+5", "Etc/GMT+15",
            "GMT0", "GMT+0", "GMT-0", "GMT+00", "GMT+00:00", "GMT-00:00", "GMT+24", "GMT+23:59", "GMT+23:60", "GMT+5:3",
            "GMT+5:30", "GMT+05:30", "GMT+0530", "GMT+530", "GMT+5", "GMT-5", "GMT+12345", "GMT+1:2:3", "GMT +5",
            "GMT+٥", "GMT+５", "GMT+05:3٠", "GMT++5", "GMT+-5", "GMT+", "GMT-", "GMT:", "GMT5",
            "UTC+5", "UTC+05:00", "GMT+05:00 ", "gmt+5", "Gmt+5", "GMT+18", "GMT-18", "GMT+19", "GMT+99"));
        // Every GMT-prefixed string of up to four characters from a small alphabet.
        char[] alphabet = {'+', '-', ':', '0', '1', '5', '9', '2'};
        List<String> suffixes = new ArrayList<>(List.of(""));
        for (int length = 1; length <= 4; length++) {
            List<String> longer = new ArrayList<>();
            for (String suffix : suffixes) {
                if (suffix.length() == length - 1) {
                    for (char c : alphabet) {
                        longer.add(suffix + c);
                    }
                }
            }
            suffixes.addAll(longer);
        }
        for (String suffix : suffixes) {
            if (!suffix.isEmpty()) {
                ids.add("GMT" + suffix);
            }
        }
        SplittableRandom random = new SplittableRandom(20261211);
        char[] wide = {'+', '-', ':', '0', '1', '2', '3', '4', '5', '6', '9', '١', ' ', 'a'};
        for (int index = 0; index < 3000; index++) {
            StringBuilder id = new StringBuilder("GMT");
            int length = random.nextInt(1, 8);
            for (int k = 0; k < length; k++) {
                id.append(wide[random.nextInt(wide.length)]);
            }
            ids.add(id.toString());
        }
        TreeSet<String> seen = new TreeSet<>();
        for (String id : ids) {
            if (seen.add(id)) {
                vectors.run("get-time-zone/" + Vectors.escape(id), Vectors.escape(id), () -> {
                    TimeZone zone = TimeZone.getTimeZone(id);
                    return zone.getID() + " " + zone.getRawOffset() + " " + zone.getDSTSavings();
                });
            }
        }
    }

    // ---- Instants to text and fields ----

    static String fields(Calendar calendar) {
        return calendar.get(Calendar.ERA) + " " + calendar.get(Calendar.YEAR) + " " + calendar.get(Calendar.MONTH) + " "
            + calendar.get(Calendar.DAY_OF_MONTH) + " " + calendar.get(Calendar.DAY_OF_WEEK) + " "
            + calendar.get(Calendar.HOUR_OF_DAY) + " " + calendar.get(Calendar.MINUTE) + " " + calendar.get(Calendar.SECOND)
            + " " + calendar.get(Calendar.MILLISECOND) + " " + calendar.get(Calendar.ZONE_OFFSET) + " "
            + calendar.get(Calendar.DST_OFFSET);
    }

    /** `Date.toString` | the fields of a UTC calendar. */
    static String instant(long time) {
        GregorianCalendar calendar = new GregorianCalendar(TimeZone.getTimeZone("UTC"));
        calendar.setTimeInMillis(time);
        return new Date(time) + "|" + fields(calendar);
    }

    static void dates(Vectors vectors) {
        Set<Long> instants = new LinkedHashSet<>();
        for (long point : POINTS) {
            instants.add(point);
        }
        for (long day = -141_440; day <= -141_410; day++) {
            instants.add(day * DAY);
            instants.add(day * DAY - 1);
        }
        for (int year : new int[] {-4713, -1000, -1, 0, 1, 4, 100, 200, 300, 1000, 1500, 1582, 1583, 1600, 1700, 1800, 1900, 2000, 2100, 2400, 9999, 10000}) {
            GregorianCalendar calendar = new GregorianCalendar(TimeZone.getTimeZone("UTC"));
            calendar.clear();
            calendar.set(Calendar.ERA, year > 0 ? GregorianCalendar.AD : GregorianCalendar.BC);
            calendar.set(year > 0 ? year : 1 - year, 1, 28, 12, 0, 0);
            long time = calendar.getTimeInMillis();
            for (long offset : new long[] {0, DAY, 2 * DAY, 365 * DAY, -1}) {
                instants.add(time + offset);
            }
        }
        for (long time : instants) {
            vectors.run("dates/" + time, Long.toString(time), () -> instant(time));
        }
    }

    /**
     * Digest per block of BLOCK days in [FROM, TO): for each day d, the
     * instant d * DAY + (d * 7919 mod DAY), and the `instant` text.
     */
    static void dateDigest(Vectors vectors, long from, long to, int block) {
        for (long start = from; start < to; start += block) {
            long first = start;
            long last = Math.min(to, start + block);
            vectors.run("date-digest/" + first, first + "," + last, () -> {
                Digest digest = new Digest();
                for (long day = first; day < last; day++) {
                    digest.add(instant(day * DAY + Math.floorMod(day * 7919, DAY)));
                }
                return digest;
            });
        }
    }

    static void dateFuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            long time = switch (random.nextInt(4)) {
                case 0 -> random.nextLong();
                case 1 -> random.nextLong(-400_000_000_000_000L, 400_000_000_000_000L);
                case 2 -> random.nextLong(-70_000_000_000_000L, 260_000_000_000_000L);
                default -> random.nextLong(-12_300_000_000_000L, -12_100_000_000_000L);
            };
            vectors.run("date-fuzz/" + index, Long.toString(time), () -> instant(time));
        }
    }

    // ---- Calendar field resolution ----

    static final String[] FIELD_NAMES = {
        "ERA", "YEAR", "MONTH", "WEEK_OF_YEAR", "WEEK_OF_MONTH", "DAY_OF_MONTH", "DAY_OF_YEAR", "DAY_OF_WEEK",
        "DAY_OF_WEEK_IN_MONTH", "AM_PM", "HOUR", "HOUR_OF_DAY", "MINUTE", "SECOND", "MILLISECOND", "ZONE_OFFSET",
        "DST_OFFSET",
    };
    /** The fields froe sets, by their public `Calendar` constant values. */
    static final int[] FROE_FIELDS = {0, 1, 2, 5, 7, 9, 10, 11, 12, 13, 14, 15, 16};

    /**
     * `ZONE L|S FIELD=VALUE ...`: a calendar in ZONE (`UTC` is a
     * `SimpleTimeZone(0, "UTC")`), cleared, lenient (L) or not (S), the
     * fields set in order; the result is `getTimeInMillis()` and the
     * fields read back, or the exception.
     */
    static String computeText(String input) {
        String[] parts = input.split(" ");
        TimeZone zone = parts[0].equals("UTC") ? new SimpleTimeZone(0, "UTC") : TimeZone.getTimeZone(parts[0]);
        GregorianCalendar calendar = new GregorianCalendar(zone);
        calendar.clear();
        calendar.setLenient(parts[1].equals("L"));
        for (int index = 2; index < parts.length; index++) {
            String[] assignment = parts[index].split("=");
            calendar.set(Arrays.asList(FIELD_NAMES).indexOf(assignment[0]), Integer.parseInt(assignment[1]));
        }
        long time = calendar.getTimeInMillis();
        return time + "|" + fields(calendar);
    }

    static void computeCase(Vectors vectors, String id, String input) {
        vectors.run("compute/" + id, Vectors.escape(input), () -> computeText(input));
    }

    static void compute(Vectors vectors) {
        int[] extremes = {Integer.MIN_VALUE, Integer.MIN_VALUE + 1, -1_000_000_000, -100_000, -1, 0, 1, 99_999, 1_000_000_000, Integer.MAX_VALUE - 1, Integer.MAX_VALUE};
        int index = 0;
        for (String zone : new String[] {"UTC", "Etc/UTC", "America/New_York"}) {
            for (String mode : new String[] {"L", "S"}) {
                for (int field : FROE_FIELDS) {
                    for (int value : extremes) {
                        computeCase(vectors, (index++) + "", zone + " " + mode + " YEAR=2000 " + FIELD_NAMES[field] + "=" + value);
                    }
                    int[] near = rangeProbe(field);
                    for (int value : near) {
                        computeCase(vectors, (index++) + "", zone + " " + mode + " YEAR=2000 MONTH=6 DAY_OF_MONTH=15 " + FIELD_NAMES[field] + "=" + value);
                    }
                }
                // Recency of HOUR_OF_DAY against HOUR and AM_PM: every order of every subset.
                String[] hours = {"HOUR_OF_DAY=3", "HOUR=5", "AM_PM=1"};
                for (int mask = 0; mask < 8; mask++) {
                    List<String> chosen = new ArrayList<>();
                    for (int bit = 0; bit < 3; bit++) {
                        if ((mask & (1 << bit)) != 0) {
                            chosen.add(hours[bit]);
                        }
                    }
                    for (List<String> order : permutations(chosen)) {
                        computeCase(vectors, (index++) + "", zone + " " + mode + " YEAR=2000 " + String.join(" ", order));
                        // and set twice
                        List<String> twice = new ArrayList<>(order);
                        twice.addAll(order.subList(0, Math.min(1, order.size())));
                        computeCase(vectors, (index++) + "", zone + " " + mode + " YEAR=2000 " + String.join(" ", twice));
                    }
                }
                // Weekday with and without day of month, ERA handling.
                for (int weekday = 0; weekday <= 8; weekday++) {
                    computeCase(vectors, (index++) + "", zone + " " + mode + " YEAR=2015 MONTH=0 DAY_OF_MONTH=5 DAY_OF_WEEK=" + weekday);
                    computeCase(vectors, (index++) + "", zone + " " + mode + " DAY_OF_WEEK=" + weekday + " YEAR=2015 MONTH=0 DAY_OF_MONTH=5");
                    computeCase(vectors, (index++) + "", zone + " " + mode + " YEAR=2015 MONTH=0 DAY_OF_WEEK=" + weekday);
                }
                for (int era = -1; era <= 2; era++) {
                    for (int year : new int[] {0, 1, 2, 1582, 2000}) {
                        computeCase(vectors, (index++) + "", zone + " " + mode + " ERA=" + era + " YEAR=" + year);
                        computeCase(vectors, (index++) + "", zone + " " + mode + " YEAR=" + year + " ERA=" + era + " MONTH=9 DAY_OF_MONTH=10");
                    }
                }
                for (int day = 1; day <= 31; day++) {
                    computeCase(vectors, (index++) + "", zone + " " + mode + " YEAR=1582 MONTH=9 DAY_OF_MONTH=" + day);
                    computeCase(vectors, (index++) + "", zone + " " + mode + " YEAR=2001 MONTH=1 DAY_OF_MONTH=" + day);
                    computeCase(vectors, (index++) + "", zone + " " + mode + " YEAR=2000 MONTH=1 DAY_OF_MONTH=" + day);
                    computeCase(vectors, (index++) + "", zone + " " + mode + " YEAR=1500 MONTH=1 DAY_OF_MONTH=" + day);
                }
                for (int year : new int[] {292_278_993, 292_278_994, 292_278_995, 292_269_054, 292_269_055, 292_269_056}) {
                    for (String era : new String[] {"0", "1"}) {
                        for (String date : new String[] {"MONTH=0 DAY_OF_MONTH=1", "MONTH=7 DAY_OF_MONTH=17 HOUR_OF_DAY=7 MINUTE=12 SECOND=55 MILLISECOND=807",
                            "MONTH=7 DAY_OF_MONTH=17 HOUR_OF_DAY=7 MINUTE=12 SECOND=55 MILLISECOND=808", "MONTH=11 DAY_OF_MONTH=2 HOUR_OF_DAY=16 MINUTE=47 SECOND=4 MILLISECOND=192",
                            "MONTH=11 DAY_OF_MONTH=2 HOUR_OF_DAY=16 MINUTE=47 SECOND=4 MILLISECOND=191", "MONTH=11 DAY_OF_MONTH=31"}) {
                            computeCase(vectors, (index++) + "", zone + " " + mode + " ERA=" + era + " YEAR=" + year + " " + date);
                        }
                    }
                }
                // Several invalid fields at once: which one is named.
                computeCase(vectors, (index++) + "", zone + " " + mode + " YEAR=2001 MONTH=1 DAY_OF_MONTH=29 HOUR_OF_DAY=3 HOUR=5 AM_PM=1");
                computeCase(vectors, (index++) + "", zone + " " + mode + " HOUR_OF_DAY=24 MONTH=12 YEAR=0");
                computeCase(vectors, (index++) + "", zone + " " + mode + " MILLISECOND=1000 SECOND=60");
                computeCase(vectors, (index++) + "", zone + " " + mode + " DST_OFFSET=-1 ZONE_OFFSET=99999999");
                computeCase(vectors, (index++) + "", zone + " " + mode + " YEAR=2015 MONTH=0 DAY_OF_MONTH=5 DAY_OF_WEEK=3 MINUTE=61");
                computeCase(vectors, (index++) + "", zone + " " + mode + " YEAR=2015 MONTH=0 DAY_OF_MONTH=32 DAY_OF_WEEK=3");
            }
        }
        // Offsets set explicitly, around New York's 2001 transitions and in Lord Howe.
        for (String zone : new String[] {"America/New_York", "Australia/Lord_Howe", "Europe/Dublin", "UTC"}) {
            for (String mode : new String[] {"L", "S"}) {
                for (String date : new String[] {"YEAR=2001 MONTH=3 DAY_OF_MONTH=1 HOUR_OF_DAY=2 MINUTE=30", "YEAR=2001 MONTH=9 DAY_OF_MONTH=28 HOUR_OF_DAY=1 MINUTE=30",
                    "YEAR=2001 MONTH=0 DAY_OF_MONTH=15 HOUR_OF_DAY=12", "YEAR=2001 MONTH=6 DAY_OF_MONTH=15 HOUR_OF_DAY=12", "YEAR=1850 MONTH=6 DAY_OF_MONTH=15"}) {
                    for (String offsets : new String[] {"", "ZONE_OFFSET=0", "DST_OFFSET=0", "DST_OFFSET=3600000", "ZONE_OFFSET=-18000000 DST_OFFSET=0",
                        "DST_OFFSET=1800000", "ZONE_OFFSET=3600000", "DST_OFFSET=3600000 ZONE_OFFSET=-18000000", "ZONE_OFFSET=50400000", "ZONE_OFFSET=-46800000",
                        "ZONE_OFFSET=50400001", "DST_OFFSET=7200000", "DST_OFFSET=7200001"}) {
                        computeCase(vectors, (index++) + "", zone + " " + mode + " " + date + (offsets.isEmpty() ? "" : " " + offsets));
                    }
                }
            }
        }
    }

    static int[] rangeProbe(int field) {
        return switch (field) {
            case 0 -> new int[] {-1, 0, 1, 2};
            case 1 -> new int[] {-1, 0, 1, 2, 292_278_994, 292_278_995};
            case 2 -> new int[] {-13, -12, -1, 0, 11, 12, 13, 24};
            case 5 -> new int[] {-1, 0, 1, 28, 29, 30, 31, 32};
            case 7 -> new int[] {-1, 0, 1, 7, 8};
            case 9 -> new int[] {-1, 0, 1, 2};
            case 10, 11 -> new int[] {-25, -1, 0, 11, 12, 23, 24, 25, 49};
            case 12, 13 -> new int[] {-61, -1, 0, 59, 60, 61};
            case 14 -> new int[] {-1001, -1, 0, 999, 1000};
            case 15 -> new int[] {-46_800_001, -46_800_000, -43_200_000, 0, 50_400_000, 50_400_001};
            default -> new int[] {-3_600_000, -1, 0, 1_800_000, 7_200_000, 7_200_001};
        };
    }

    static List<List<String>> permutations(List<String> items) {
        List<List<String>> result = new ArrayList<>();
        if (items.isEmpty()) {
            result.add(new ArrayList<>());
            return result;
        }
        for (int index = 0; index < items.size(); index++) {
            List<String> rest = new ArrayList<>(items);
            String head = rest.remove(index);
            for (List<String> tail : permutations(rest)) {
                tail.add(0, head);
                result.add(tail);
            }
        }
        return result;
    }

    /**
     * The spec's grid: years x months -13..24 x days -40..40 x hours -25..49,
     * set as YEAR MONTH DAY_OF_MONTH HOUR_OF_DAY on a UTC calendar; one
     * digest per (mode, year, month) over the days and hours of
     * `time` or `!message`.
     */
    /**
     * `DAY_OF_WEEK` set without `DAY_OF_MONTH` (week-based resolution in a
     * default `en_US` calendar): per mode, year and month, a digest over
     * weekdays (in range, near it and extreme), hours and set orders.
     */
    static void weekGrid(Vectors vectors) {
        int[] years = {-5, 0, 1, 4, 100, 1500, 1582, 1583, 1900, 2000, 2024, 2026, 292278994};
        int[] weekdays = {Integer.MIN_VALUE, Integer.MIN_VALUE + 1, Integer.MIN_VALUE + 6, -1_000_000_007, -15, -8, -7, -6, -1, 0, 1, 2, 3, 4, 5, 6, 7, 8,
            9, 14, 15, 1_000_000_007, Integer.MAX_VALUE - 6, Integer.MAX_VALUE - 1, Integer.MAX_VALUE};
        int[] hours = {-49, -25, -1, 0, 23, 24, 49};
        for (String mode : new String[] {"L", "S"}) {
            for (int year : years) {
                for (int month = -13; month <= 24; month++) {
                    int y = year;
                    int m = month;
                    vectors.run("week-grid/" + mode + "/" + year + "/" + month, mode + " " + year + " " + month, () -> {
                        Digest digest = new Digest();
                        for (int weekday : weekdays) {
                            for (int hour : hours) {
                                for (boolean weekdayFirst : new boolean[] {true, false}) {
                                    GregorianCalendar calendar = new GregorianCalendar(new SimpleTimeZone(0, "UTC"));
                                    calendar.clear();
                                    calendar.setLenient(mode.equals("L"));
                                    if (weekdayFirst) {
                                        calendar.set(Calendar.DAY_OF_WEEK, weekday);
                                    }
                                    calendar.set(Calendar.YEAR, y);
                                    calendar.set(Calendar.MONTH, m);
                                    calendar.set(Calendar.HOUR_OF_DAY, hour);
                                    if (!weekdayFirst) {
                                        calendar.set(Calendar.DAY_OF_WEEK, weekday);
                                    }
                                    try {
                                        digest.add(Long.toString(calendar.getTimeInMillis()));
                                    } catch (IllegalArgumentException failure) {
                                        digest.add("!" + failure.getMessage());
                                    }
                                }
                            }
                        }
                        return digest;
                    });
                }
            }
        }
    }

    static void computeGrid(Vectors vectors) {
        int[] years = {-5, 0, 1, 4, 100, 1500, 1582, 1583, 1900, 2000, 2001};
        for (String mode : new String[] {"L", "S"}) {
            for (int year : years) {
                for (int month = -13; month <= 24; month++) {
                    int y = year;
                    int m = month;
                    vectors.run("compute-grid/" + mode + "/" + year + "/" + month, mode + " " + year + " " + month, () -> {
                        Digest digest = new Digest();
                        for (int day = -40; day <= 40; day++) {
                            for (int hour = -25; hour <= 49; hour++) {
                                GregorianCalendar calendar = new GregorianCalendar(new SimpleTimeZone(0, "UTC"));
                                calendar.clear();
                                calendar.setLenient(mode.equals("L"));
                                calendar.set(Calendar.YEAR, y);
                                calendar.set(Calendar.MONTH, m);
                                calendar.set(Calendar.DAY_OF_MONTH, day);
                                calendar.set(Calendar.HOUR_OF_DAY, hour);
                                try {
                                    digest.add(Long.toString(calendar.getTimeInMillis()));
                                } catch (IllegalArgumentException failure) {
                                    digest.add("!" + failure.getMessage());
                                }
                            }
                        }
                        return digest;
                    });
                }
            }
        }
    }

    static final String[] FUZZ_ZONES = {"UTC", "Etc/UTC", "America/New_York", "Australia/Lord_Howe", "Europe/Dublin", "Asia/Kolkata", "Pacific/Apia", "America/Sao_Paulo", "GMT+05:30"};

    static int fuzzValue(SplittableRandom random, int field) {
        return switch (random.nextInt(6)) {
            case 0 -> random.nextInt();
            case 1 -> random.nextInt(-100, 100);
            case 2 -> {
                int[] near = rangeProbe(field);
                yield near[random.nextInt(near.length)];
            }
            case 3 -> random.nextInt(-3_000_000, 3_000_000);
            default -> switch (field) {
                case 0 -> random.nextInt(0, 2);
                case 1 -> random.nextInt(1, 3000);
                case 2 -> random.nextInt(0, 12);
                case 5 -> random.nextInt(1, 32);
                case 7 -> random.nextInt(1, 8);
                case 9 -> random.nextInt(0, 2);
                case 10 -> random.nextInt(0, 12);
                case 11 -> random.nextInt(0, 24);
                case 12, 13 -> random.nextInt(0, 60);
                case 14 -> random.nextInt(0, 1000);
                case 15 -> random.nextInt(-12, 15) * 1_800_000;
                default -> random.nextInt(0, 5) * 1_800_000;
            };
        };
    }

    static void computeFuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            StringBuilder input = new StringBuilder(FUZZ_ZONES[random.nextInt(FUZZ_ZONES.length)]);
            input.append(random.nextBoolean() ? " L" : " S");
            int sets = random.nextInt(1, 10);
            for (int k = 0; k < sets; k++) {
                int field = FROE_FIELDS[random.nextInt(FROE_FIELDS.length)];
                input.append(' ').append(FIELD_NAMES[field]).append('=').append(fuzzValue(random, field));
            }
            computeCase(vectors, "fuzz/" + index, input.toString());
        }
    }

    // ---- SimpleDateFormat.parse ----

    static final String[] PATTERNS = {
        // PDFBox 2.0.35 DateConverter, Locale.ENGLISH, not lenient.
        "EEEE, dd MMM yy hh:mm:ss a", "EEEE, MMM dd, yy hh:mm:ss a", "EEEE, MMM dd, yy 'at' hh:mma", "EEEE, MMM dd, yy",
        "EEEE MMM dd, yy HH:mm:ss", "EEEE MMM dd HH:mm:ss z yy", "EEEE MMM dd HH:mm:ss yy", "dd MMM yy HH:mm:ss",
        "dd MMM yy HH:mm", "yyyy MMM d", "yyyymmddhh:mm:ss", "H:m M/d/yy", "M/d/yy HH:mm:ss", "M/d/yy HH:mm", "M/d/yy",
        // jempbox 1.8.17 DateConverter, default locale, lenient.
        "EEEE, dd MMM yyyy hh:mm:ss a", "EEEE, MMM dd, yyyy hh:mm:ss a", "yyyy-MM-dd'T'HH:mm:ss'Z'", "yyyy-MM-dd'T'HH:mm:ssz",
        "MM/dd/yyyy hh:mm:ss", "MM/dd/yyyy", "EEEE, MMM dd, yyyy", "EEEE MMM dd, yyyy HH:mm:ss", "EEEE MMM dd HH:mm:ss z yyyy",
        "EEEE, MMM dd, yyyy 'at' hh:mma",
    };

    /** The century start the parse corpora pin with `set2DigitYearStart`: 1937-03-15T12:34:56.789Z. */
    static final long CENTURY_START = -1_034_514_303_211L;

    /**
     * `PATTERN_INDEX L|S U|D START CENTURY TEXT` (TEXT escaped in the input
     * column): the pattern, leniency, the calendar's zone (U: a
     * `SimpleTimeZone(0, "UTC")`, D: the default zone), the start index
     * and the two-digit-year start (`now` for the formatter's own).
     * Result: `TIME|INDEX|ERROR_INDEX|ZONE_ID` then, for start 0,
     * `|parse(String)`'s `TIME` or `!MESSAGE@OFFSET`.
     */
    static String parseText(int pattern, boolean lenient, boolean utc, int start, long century, String text) {
        SimpleDateFormat format = new SimpleDateFormat(PATTERNS[pattern], Locale.ENGLISH);
        format.setLenient(lenient);
        if (utc) {
            format.setTimeZone(new SimpleTimeZone(0, "UTC"));
        }
        if (century != Long.MIN_VALUE) {
            format.set2DigitYearStart(new Date(century));
        }
        ParsePosition position = new ParsePosition(start);
        Date date = format.parse(text, position);
        StringBuilder out = new StringBuilder();
        out.append(date == null ? "null" : Long.toString(date.getTime())).append('|').append(position.getIndex()).append('|')
            .append(position.getErrorIndex()).append('|').append(format.getCalendar().getTimeZone().getID());
        if (start == 0) {
            SimpleDateFormat again = new SimpleDateFormat(PATTERNS[pattern], Locale.ENGLISH);
            again.setLenient(lenient);
            if (utc) {
                again.setTimeZone(new SimpleTimeZone(0, "UTC"));
            }
            if (century != Long.MIN_VALUE) {
                again.set2DigitYearStart(new Date(century));
            }
            try {
                out.append('|').append(again.parse(text).getTime());
            } catch (ParseException failure) {
                out.append("|!").append(failure.getMessage()).append('@').append(failure.getErrorOffset());
            }
        }
        if (century == Long.MIN_VALUE) {
            out.append("|start=").append(format.get2DigitYearStart().getTime());
        }
        return out.toString();
    }

    static void parseCase(Vectors vectors, String id, int pattern, boolean lenient, boolean utc, int start, long century, String text) {
        String input = pattern + " " + (lenient ? "L" : "S") + " " + (utc ? "U" : "D") + " " + start + " "
            + (century == Long.MIN_VALUE ? "now" : Long.toString(century)) + " " + Vectors.escape(text);
        vectors.run("parse/" + id, input, () -> parseText(pattern, lenient, utc, start, century, text));
    }

    /** Every pattern in all four (leniency, zone) settings. */
    static void parseAll(Vectors vectors, String id, int pattern, int start, long century, String text) {
        parseCase(vectors, id + "/LU", pattern, true, true, start, century, text);
        parseCase(vectors, id + "/LD", pattern, true, false, start, century, text);
        parseCase(vectors, id + "/SU", pattern, false, true, start, century, text);
        parseCase(vectors, id + "/SD", pattern, false, false, start, century, text);
    }

    static String formatted(int pattern, long time, TimeZone zone) {
        SimpleDateFormat format = new SimpleDateFormat(PATTERNS[pattern], Locale.ENGLISH);
        format.setTimeZone(zone);
        return format.format(new Date(time));
    }

    static void parse(Vectors vectors) {
        String[] zoneNames = {"EST", "EDT", "CST", "CDT", "IST", "GMT", "UTC", "PST", "PDT", "BST", "CET", "CEST", "MST", "MDT",
            "AST", "HST", "JST", "SST", "WET", "EET", "Eastern Standard Time", "Pacific Daylight Time", "Coordinated Universal Time",
            "Greenwich Mean Time", "British Summer Time", "Irish Standard Time", "Central European Summer Time", "Pacific Time",
            "est", "eSt", "ESTX", "ES", "E", "GMT+5:30", "GMT+05:30", "GMT-5:30", "GMT+0530", "GMT+5", "GMT+24:00", "GMT+23:59",
            "GMT+23:60", "GMT+05:3", "GMT+٥:30", "GMT+5:٣٠", "gmt+5:30", "GMT+", "GMT-", "+0530", "-0530", "+05",
            "+05:30", "+2400", "+2359", "+2360", "+٠٥٣٠", "-0000", "+0000", "Z", "UT", "Utc", "utc", "GMTX",
            "Etc/UTC", "AEDT", "ACST", "NZDT", "ChST", "Lord Howe Standard Time", "Lord Howe Daylight Time", "Samoa Standard Time",
            "MEZ", "", " ", "  EST", "EST5EDT", "Australian Eastern Daylight Time", "Israel Daylight Time"};
        int alphaZone = 5;
        int jempboxZone = 23;
        int index = 0;
        for (String name : zoneNames) {
            for (String date : new String[] {"Monday Jan 05 10:00:00 ", "Sunday Jul 05 10:00:00 ", "Sunday Apr 01 02:30:00 ", "Sunday Oct 28 01:30:00 ", "Sunday Mar 11 02:30:00 "}) {
                String year = date.startsWith("Sunday Apr") || date.startsWith("Sunday Oct") ? "01" : date.startsWith("Sunday Mar") ? "18" : "15";
                parseAll(vectors, "zone/" + (index++), alphaZone, 0, CENTURY_START, date + name + " " + year);
                parseAll(vectors, "zone/" + (index++), jempboxZone, 0, CENTURY_START, date + name + " 20" + year);
            }
        }
        index = 0;
        String[][] hand = {
            {"14", "1/1/45"}, {"14", "1/1/46"}, {"14", "1/1/37"}, {"14", "3/15/37"}, {"14", "3/16/37"}, {"14", "1/1/36"},
            {"14", "1/1/38"}, {"14", "1/1/123"}, {"14", "1/1/-5"}, {"14", "1/1/05"}, {"14", "1/1/5"}, {"14", "1/1/+5"},
            {"14", "1/1/ 5"}, {"14", " 1/1/5"}, {"14", "1/1/2E3"}, {"14", "1/1/1E-1"}, {"14", "1/1/1E"}, {"14", "1/1/1E+1"},
            {"14", "1/1/1e1"}, {"14", "1/1/NaN"}, {"14", "1/1/nan"}, {"14", "1/1/∞"}, {"14", "1/1/-∞"},
            {"14", "1/1/99999999999999999999"}, {"14", "1/1/4294967297"}, {"14", "1/1/9223372036854775807"},
            {"14", "1/1/9223372036854775808"}, {"14", "1/1/-9223372036854775808"}, {"14", "1/1/12.5"}, {"14", "1/1/12."},
            {"14", "1/1/١٢"}, {"14", "1/1/1,000"}, {"14", "13/1/01"}, {"14", "1/1/"}, {"14", "x"}, {"14", ""},
            {"14", "10/10/1582"}, {"14", "10/4/1582"}, {"14", "10/15/1582"}, {"14", "1/1/0"}, {"14", "1/1/00"}, {"14", "1/1/-0"},
            {"14", "1/1/--5"}, {"14", "1/1/-"}, {"14", "1/1/1E5"}, {"14", "1/1/1E10"}, {"14", "1/1/1E400"}, {"14", "1/1/5E-400"},
            {"14", "1/1/2E-0"}, {"14", "1/1/2E٣"}, {"14", "1/1/0002"}, {"14", "1/1/02"}, {"14", "1/1/๑๒"},
            {"14", "1/1/𝟎𝟏"}, {"14", "2/29/00"}, {"14", "2/29/01"}, {"14", "2/30/00"}, {"14", "0/1/01"},
            {"14", "1/0/01"}, {"14", "12/31/99"}, {"14", "1\t/1/01"}, {"14", "1/\t1/01"}, {"14", "1/ \t 1/01"},
            {"3", "Monday,  Jan 05, 15"}, {"3", "Tuesday, Jan 05, 15"}, {"3", "mon, JAN 5, 15"}, {"3", "Monday, Jan 32, 15"},
            {"3", " Monday, Jan 05, 15"}, {"3", "Monday , Jan 05, 15"}, {"3", "Monday,Jan 05, 15"}, {"3", "Monday,\tJan 05, 15"},
            {"3", "Monday, January 05, 15"}, {"3", "Monday, Janu 05, 15"}, {"3", "Mondayy, Jan 05, 15"}, {"3", "Mon, Jan 05, 15"},
            {"3", "Mo, Jan 05, 15"}, {"3", "MONDAY, JANUARY 05, 15"}, {"3", "Monday, Sept 05, 15"}, {"3", "Monday, Sep 05, 15"},
            {"3", "Monday, May 05, 15"}, {"3", "Sunday, Jan 04, 15"}, {"3", "Sun, Jan 04, 15"}, {"3", "Thursday, Jan 01, 15"},
            {"3", "Thu, Jan 01, 15"}, {"3", "Thurs, Jan 01, 15"}, {"3", "Wed, Dec 31, 14"}, {"3", "Monday, Jan 05, 2015"},
            {"3", "Monday, Jan 5, 15 trailing"}, {"3", "Monday, Jan 05, 15"},
            {"10", "2015010210:11:12"}, {"10", "20150102 10:11:12"}, {"10", " 2015010210:11:12"}, {"10", "201501021:11:12"},
            {"10", "2015 1 2 10:11:12"}, {"10", "2015-1-210:11:12"}, {"10", "15010210:11:12"}, {"10", "٢٠١٥010210:11:12"},
            {"10", "2E30010210:11:12"}, {"10", "201501021011:12:13"},
            {"0", "Monday, 05 Jan 15 12:00:00 AM"}, {"0", "Monday, 05 Jan 15 13:00:00 PM"}, {"0", "Monday, 05 Jan 15 00:00:00 am"},
            {"0", "Monday, 05 Jan 15 01:00:00  PM"}, {"0", "Monday, 05 Jan 15 12:00:00 PM"}, {"0", "Monday, 05 Jan 15 11:59:59 pm"},
            {"0", "Monday, 05 Jan 15 01:00:00 P"}, {"0", "Monday, 05 Jan 15 01:00:00 PMX"}, {"0", "Monday, 05 Jan 15 01:00:00 A.M."},
            {"2", "Monday, Jan 05, 15 at 10:30PM"}, {"2", "Monday, Jan 05, 15 at 10:30 PM"}, {"2", "Monday, Jan 05, 15 At 10:30PM"},
            {"2", "Monday, Jan 05, 15 at10:30PM"}, {"2", "Monday, Jan 05, 15 at 12:30AM"},
            {"9", "2015 Jan 5"}, {"9", "2015 Jan 05"}, {"9", "2015 jan 5"}, {"9", "2015 Januar 5"}, {"9", "15 Jan 5"},
            {"11", "10:30 1/2/15"}, {"11", "25:61 1/2/15"}, {"11", "1:2 3/4/05"},
            {"17", "2015-01-05T10:00:00Z"}, {"17", "2015-01-05T10:00:00z"}, {"17", "2015-01-05T10:00:00"},
            {"18", "2015-01-05T10:00:00+0100"}, {"18", "2015-01-05T10:00:00Z"}, {"18", "2015-01-05T10:00:00GMT+01:00"},
            {"18", "2015-01-05T10:00:00 EST"}, {"18", "2015-01-05T10:00:00EST"}, {"18", "2015-01-05T10:00:00CEST"},
            {"20", "13/45/2015"}, {"20", "-1/-1/-1"}, {"20", "1/1/2147483647"}, {"20", "1/1/2147483648"}, {"20", "1/1/-2147483648"},
            {"20", "99/99/9999"}, {"20", "12/31/292278994"}, {"20", "1/1/292278995"},
            {"19", "01/05/2015 12:00:00"}, {"19", "01/05/2015 00:00:00"}, {"19", "01/05/2015 13:00:00"},
        };
        for (String[] entry : hand) {
            parseAll(vectors, "hand/" + (index++), Integer.parseInt(entry[0]), 0, CENTURY_START, entry[1]);
        }
        // Start positions inside the text.
        String[] prefixed = {"xx1/2/03", "D:1/2/03", "  Monday, Jan 05, 15", "ab2015 Jan 5"};
        int[] prefixPatterns = {14, 14, 3, 9};
        for (int k = 0; k < prefixed.length; k++) {
            for (int start = 0; start <= 3; start++) {
                parseAll(vectors, "start/" + (index++), prefixPatterns[k], start, CENTURY_START, prefixed[k]);
            }
        }
        // The formatter's own two-digit-year start (now - 80 years); results recorded with it.
        for (String[] entry : new String[][] {{"14", "1/1/45"}, {"14", "1/1/05"}, {"14", "1/1/99"}, {"14", "1/1/70"}, {"3", "Monday, Jan 05, 15"}}) {
            parseAll(vectors, "now/" + (index++), Integer.parseInt(entry[0]), 0, Long.MIN_VALUE, entry[1]);
        }
        // Every pattern over formatted instants in a few zones.
        long[] instants = {0, 1_420_452_000_000L, 1_436_090_400_000L, -12_219_292_800_000L, -62_135_769_600_000L, 986_106_600_000L,
            1_004_247_000_000L, 951_782_400_000L, -2_208_988_800_000L, 4_102_444_800_000L};
        String[] zones = {"UTC", "America/New_York", "Asia/Kolkata", "Australia/Lord_Howe", "Europe/London", "Pacific/Apia"};
        for (int pattern = 0; pattern < PATTERNS.length; pattern++) {
            for (long time : instants) {
                for (String zone : zones) {
                    parseAll(vectors, "formatted/" + (index++), pattern, 0, CENTURY_START, formatted(pattern, time, TimeZone.getTimeZone(zone)));
                }
            }
        }
    }

    static final String[] MUTATION_TEXTS = {"NaN", "∞", "-", "2E3", "1E-1", "E", "99999999999999999999", "4294967297", ".", ",",
        "١", "１", " ", "\t", "  ", "'", "at", "AM", "pm", "GMT", "+0100", "-1130", "GMT+5:30", "EST", "PDT", "CEST", "Z",
        " ", "0", "00", "000", "12", "31", "60", "Jan", "May", "Sept", "Monday", "Tue", "x"};

    static String mutate(SplittableRandom random, String text) {
        StringBuilder out = new StringBuilder(text);
        int edits = random.nextInt(0, 4);
        for (int k = 0; k < edits; k++) {
            int at = out.length() == 0 ? 0 : random.nextInt(out.length() + 1);
            switch (random.nextInt(9)) {
                case 0 -> out.insert(at, MUTATION_TEXTS[random.nextInt(MUTATION_TEXTS.length)]);
                case 1 -> {
                    if (at < out.length()) {
                        out.deleteCharAt(at);
                    }
                }
                case 2 -> {
                    if (at < out.length()) {
                        char c = out.charAt(at);
                        out.setCharAt(at, Character.isUpperCase(c) ? Character.toLowerCase(c) : Character.toUpperCase(c));
                    }
                }
                case 3 -> {
                    if (at < out.length() && Character.isDigit(out.charAt(at))) {
                        int digit = out.charAt(at) - '0';
                        char[] zeros = {'٠', '۰', '०', '０', '๐'};
                        if (digit >= 0 && digit <= 9) {
                            out.setCharAt(at, (char) (zeros[random.nextInt(zeros.length)] + digit));
                        }
                    }
                }
                case 4 -> out.setLength(Math.min(out.length(), at));
                case 5 -> {
                    if (at < out.length() && Character.isDigit(out.charAt(at))) {
                        out.setCharAt(at, (char) ('0' + random.nextInt(10)));
                    }
                }
                case 6 -> out.insert(at, ' ');
                case 7 -> out.append(MUTATION_TEXTS[random.nextInt(MUTATION_TEXTS.length)]);
                default -> {
                    if (at < out.length() && Character.isDigit(out.charAt(at))) {
                        out.insert(at, (char) ('0' + random.nextInt(10)));
                    }
                }
            }
        }
        return out.toString();
    }

    static void parseFuzz(Vectors vectors, SplittableRandom random, int count) {
        String[] ids = TimeZone.getAvailableIDs();
        String[][] names = DateFormatSymbols.getInstance(Locale.ENGLISH).getZoneStrings();
        for (int index = 0; index < count; index++) {
            int pattern = random.nextInt(PATTERNS.length);
            long time = switch (random.nextInt(4)) {
                case 0 -> random.nextLong(-2_300_000_000_000L, 4_200_000_000_000L);
                case 1 -> random.nextLong(-70_000_000_000_000L, 260_000_000_000_000L);
                case 2 -> random.nextLong(-12_300_000_000_000L, -12_100_000_000_000L);
                default -> random.nextLong(900_000_000_000L, 1_800_000_000_000L);
            };
            TimeZone zone = TimeZone.getTimeZone(ids[random.nextInt(ids.length)]);
            String text = formatted(pattern, time, zone);
            if (random.nextInt(4) == 0) {
                // Swap in another zone name or offset form.
                String[] row = names[random.nextInt(names.length)];
                String replacement = switch (random.nextInt(4)) {
                    case 0 -> row[1 + random.nextInt(row.length - 1)];
                    case 1 -> String.format("GMT%s%d:%02d", random.nextBoolean() ? "+" : "-", random.nextInt(0, 26), random.nextInt(0, 62));
                    case 2 -> String.format("%s%02d%02d", random.nextBoolean() ? "+" : "-", random.nextInt(0, 26), random.nextInt(0, 62));
                    default -> row[0];
                };
                text = text.replaceFirst("(GMT[+-][0-9:]+|[A-Z][A-Za-z]*T|[+-][0-9]{4})(?=( [0-9]+)?$)", java.util.regex.Matcher.quoteReplacement(replacement));
            }
            text = mutate(random, text);
            boolean lenient = random.nextBoolean();
            boolean utc = random.nextBoolean();
            int start = random.nextInt(8) == 0 ? random.nextInt(0, 3) : 0;
            long century = random.nextInt(8) == 0 ? random.nextLong(-3_000_000_000_000L, 2_000_000_000_000L) : CENTURY_START;
            parseCase(vectors, "fuzz/" + index, pattern, lenient, utc, start, century, text);
        }
    }

    // ---- Formatting in a calendar's zone ----

    /** `SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ssZ", Locale.ROOT)` of an instant in a zone. */
    /**
     * The number parser a `SimpleDateFormat` reads numeric fields with:
     * `intValue()` and the end index, or `null` and the error index.
     */
    static void number(Vectors vectors) {
        String infinity = String.valueOf((char) 0x221E);
        String arabicOne = String.valueOf((char) 0x0661);
        String arabicTwo = String.valueOf((char) 0x0662);
        String wideOne = String.valueOf((char) 0xFF11);
        String wideTwo = String.valueOf((char) 0xFF12);
        List<String> texts = List.of("0", "-0", "00012", "-12", "NaN", infinity, "-" + infinity, "2147483648", "4294967297", "9223372036854775807",
            "9223372036854775808", "-9223372036854775808", "-9223372036854775809", "99999999999999999999", "12,5", "12.5", arabicOne + arabicTwo, wideOne + wideTwo,
            "1E", "1E-", "1E+5", "1e5", "-1E3", "1E-0", "1E0", "5E-1", "15E-1", "1E9", "1E10", "1E18", "1E19", "100E-2", "12E3456789012", "1E2147483647",
            "1E2147483648", "1E2147483649", "1E4294967295", "1E4294967296", "1E4294967297", "1E4294967306", "1E-2147483648", "1E-2147483649", "1E-4294967296",
            "1E-4294967286", "1E9223372036854775807", "1E9223372036854775808", "1E-9223372036854775807", "1E-9223372036854775808", "1E-9223372036854775809",
            "1E99999999999999999999", "1E-3456789012", "12E-3456789012", "1E3000000000", "1E1294967296", "1E-1294967296", "1E3294967296", "1E308", "1E309",
            "17E308", "1E-324", "-1E400", "000E5", "1E" + arabicOne, "x", "-", "-x", "");
        for (String text : texts) {
            vectors.run("number/" + Vectors.escape(text), Vectors.escape(text), () -> {
                NumberFormat format = new SimpleDateFormat("y", Locale.US).getNumberFormat();
                ParsePosition position = new ParsePosition(0);
                Number value = format.parse(text, position);
                return value == null ? "null " + position.getErrorIndex() : value.intValue() + " " + position.getIndex();
            });
        }
    }

    static void format(Vectors vectors) {
        String[] zones = {"UTC", "Etc/UTC", "America/New_York", "Asia/Kolkata", "Australia/Lord_Howe", "Europe/Dublin", "Africa/Casablanca",
            "Pacific/Apia", "Pacific/Kiritimati", "America/St_Johns", "GMT+05:30", "GMT-00:00", "Asia/Kathmandu", "Europe/Amsterdam"};
        List<Long> instants = new ArrayList<>();
        for (long point : POINTS) {
            instants.add(point);
        }
        SplittableRandom random = new SplittableRandom(20261211);
        for (int k = 0; k < 200; k++) {
            instants.add(random.nextLong(-5_000_000_000_000L, 5_000_000_000_000L));
        }
        for (String zoneId : zones) {
            for (long time : instants) {
                vectors.run("format/" + zoneId + "/" + time, Vectors.escape(zoneId) + " " + time, () -> {
                    SimpleDateFormat format = new SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ssZ", Locale.ROOT);
                    // A fresh zone per case (see zonePoints).
                    format.setTimeZone(TimeZone.getTimeZone(zoneId));
                    return format.format(new Date(time));
                });
            }
        }
    }

    // ---- Copy everything below into a new probe unchanged. ----

    /**
     * Writes the harness TSV: `# key: value` metadata lines, one header line,
     * one row per case, and an `# end: COUNT` trailer the loader checks.
     */
    static final class Vectors implements AutoCloseable {
        static final String NULL = "\\N";

        interface Action {
            Object run() throws Throwable;
        }

        private final Writer out =
            new BufferedWriter(new OutputStreamWriter(System.out, StandardCharsets.US_ASCII), 1 << 16);
        private long cases;
        private boolean headerWritten;

        Vectors(String probe) {
            metadata("probe", probe);
            metadata("java.version", System.getProperty("java.version"));
            metadata("java.vendor", System.getProperty("java.vendor"));
            metadata("java.runtime.version", System.getProperty("java.runtime.version"));
        }

        void metadata(String key, String value) {
            if (headerWritten) {
                throw new IllegalStateException("metadata after the first case");
            }
            write("# " + key + ": " + escape(value) + "\n");
        }

        /** Runs one case; `input` is already in its column form (escaped or hex). */
        void run(String caseId, String input, Action action) {
            Object result;
            try {
                result = action.run();
            } catch (Throwable thrown) {
                String message = thrown.getMessage();
                row(caseId, input, NULL, thrown.getClass().getName(),
                    message == null ? NULL : escape(message));
                return;
            }
            row(caseId, input, result == null ? NULL : escape(String.valueOf(result)), NULL, NULL);
        }

        private void row(String caseId, String input, String result, String exception, String message) {
            if (!headerWritten) {
                write("case_id\tinput\tresult\texception_class\texception_message\n");
                headerWritten = true;
            }
            write(escape(caseId) + "\t" + input + "\t" + result + "\t" + exception + "\t" + message + "\n");
            cases++;
        }

        @Override
        public void close() throws IOException {
            write("# end: " + cases + "\n");
            out.flush();
        }

        private void write(String text) {
            try {
                out.write(text);
            } catch (IOException failure) {
                throw new UncheckedIOException(failure);
            }
        }

        /** Printable ASCII stays; `\\`, `\t`, `\n`, `\r`; every other UTF-16 unit is `\\uXXXX`. */
        static String escape(String text) {
            StringBuilder escaped = new StringBuilder(text.length());
            for (int index = 0; index < text.length(); index++) {
                char unit = text.charAt(index);
                switch (unit) {
                    case '\\' -> escaped.append("\\\\");
                    case '\t' -> escaped.append("\\t");
                    case '\n' -> escaped.append("\\n");
                    case '\r' -> escaped.append("\\r");
                    default -> {
                        if (unit >= 0x20 && unit < 0x7f) {
                            escaped.append(unit);
                        } else {
                            escaped.append(String.format("\\u%04X", (int) unit));
                        }
                    }
                }
            }
            return escaped.toString();
        }

        /** Lower-case hex, for byte-array inputs and results. */
        static String hex(byte[] bytes) {
            StringBuilder hex = new StringBuilder(bytes.length * 2);
            for (byte value : bytes) {
                hex.append(Character.forDigit((value >> 4) & 0xf, 16)).append(Character.forDigit(value & 0xf, 16));
            }
            return hex.toString();
        }
    }
}
