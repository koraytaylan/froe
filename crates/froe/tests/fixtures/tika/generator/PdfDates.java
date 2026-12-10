import java.io.PrintWriter;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Calendar;
import java.util.List;
import java.util.Locale;
import java.util.TimeZone;
import org.apache.pdfbox.util.DateConverter;
import org.apache.tika.utils.DateUtils;

/**
 * Writes pdf-gaps/pdfbox-dates.txt and pdf-gaps/jempbox-dates.txt: PDFBox
 * 2.0.35's and jempbox 1.8.17's DateConverter.toCalendar over crafted
 * strings.
 *
 * pdfbox-dates.txt: the input as hexadecimal UTF-16 units ("-" for the
 * empty string), a tab, then "NULL", "RT <class>", or Tika's
 * DateUtils.formatDate(calendar) and, after another tab, the calendar
 * formatted as AbstractPDF2XHTML formats a signature date
 * (SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ssZ", Locale.ROOT) in the
 * calendar's own zone).
 *
 * jempbox-dates.txt: as pdf-xmp/dates.txt (XmpDates.java).
 *
 * Two-digit years resolve against the current time less 80 years, so the
 * inputs keep them away from the years that boundary will cross soon.
 *
 * Run in the image (default locale en_US, time zone Etc/UTC) with PDFBox,
 * tika-core and jempbox on the class path:
 * java -cp .:pdfbox-2.0.35.jar:...:jempbox-1.8.17.jar PdfDates <out>/pdf-gaps
 */
public class PdfDates {
    static String key(String input) {
        StringBuilder key = new StringBuilder();
        for (int i = 0; i < input.length(); i++) {
            key.append(String.format("%04x", (int) input.charAt(i)));
        }
        return key.length() == 0 ? "-" : key.toString();
    }

    static List<String> pdfboxInputs() {
        List<String> inputs = new ArrayList<>();
        String[] dates = {
            "D:2001", "D:200102", "D:20010203", "D:2001020304", "D:200102030405", "D:20010203040506",
            "2001-02-03", "2001/02/03 04:05:06", "2001-02-03T04:05:06", "2001 02 03 04 05 06",
            "D:20010203040506.789", "D:20010203040506.", "D:20010229", "D:20000229", "D:20011301",
            "D:20010132", "D:20010203240000", "D:20010203236000", "D:20010203235960", "D:00010101",
            "D:00000101", "D:15821010", "D:15821004", "D:15821015", "D:15000229", "D:14000229",
            "D:99991231235959", "D:01000229", "D:2001020", "D:200100", "D:20010200", "D:1",
            "D:12345", "  D:20010203", "D:  20010203", "D:20010203  ", "d:20010203", "D:D:20010203",
            "D:2001-2-3", "D:2001--02", "D:2001//02 /03", "D:2001-02-03TT04", "D:20010203 T 0405",
        };
        String[] zones = {
            "", "Z", "+05'30'", "-08'00'", "+0530", "-0800", "+05", "-5", "+5:30", "+14'00'",
            "+15'00'", "-14'00", "-15", "+24'00'", "+99'99'", "+12'60'", " Z", " +01'00'", "z",
            "GMT", "UTC", "GMT+5", "UTC-03:30", "GMT 5", "GMTjunk", " EST", "EST", " PST",
            " America/New_York", " Europe/London", " Asia/Kolkata", " Australia/Lord_Howe",
            " Pacific/Kiritimati", " Etc/GMT+5", " GMT0", " UT", " CST6CDT", " Nowhere/Zone",
            "\tGMT+05:30", "\tGMT-0", " X", "'", "+01'00'junk", "-", "+", "Z+03",
        };
        for (String date : dates) {
            inputs.add(date);
        }
        String[] zoned = {"D:20010203040506", "D:20010703040506", "D:19500115120000",
            "D:18000101000000", "D:20991231235959", "D:00010101000000", "D:15821015000000",
            "2001-02-03"};
        for (String date : zoned) {
            for (String zone : zones) {
                inputs.add(date + zone);
            }
        }
        String[] fixed = {
            "", " ", "D:", " D: ", "D: ", "x", "Dx", "D:x2001",
            "26 May 2000 11:25:00", "26 May 00 11:25:00", "26 May 2000 11:25", "26 may 2000 11:25",
            "26 May 99 11:25:00 +0100", "26 May 99 11:25:00 EST", "26 May 2000 11:25:00x",
            "31 Feb 2000 11:25:00", "26 Mayo 2000 11:25", "1 May 2000 1:2:3", "2000 May 26",
            "2000 May 6", "2000 May 36", "200712172:2:3", "2007121724:2:3", "9:47 5/12/2008",
            "9:47 5/12/08", "25:47 5/12/2008", "5/12/08 09:47:00", "5/12/08 09:47", "5/12/08",
            "5/12/2008", "13/12/08", "5/32/08", "05/12/08 9:47:00", "5/12/08 09:47:00 GMT",
            "5/12/08 09:47:00 -0700", "5/12/08 09:47:00 America/Chicago", "5/12/08 junk",
            "Wednesday, 26 May 99 11:25:00 AM", "Wednesday, 26 May 99 11:25:00 PM",
            "Wed, 26 May 99 11:25:00 PM", "Monday, 26 May 99 11:25:00 AM",
            "Wednesday, 26 May 99 12:25:00 AM", "Wednesday, 26 May 99 13:25:00 PM",
            "Wednesday, 26 May 99 00:25:00 AM", "Wednesday, May 26, 99 11:25:00 AM",
            "Wednesday, May 26, 99 at 11:25PM", "Wednesday, May 26, 99 at 11:25AM",
            "Wednesday, May 26, 99", "Wednesday, May 26, 1999", "Thursday, May 26, 99",
            "Wednesday May 26, 99 23:25:00", "Wednesday May 26 23:25:00 EST 99",
            "Wednesday May 26 23:25:00 EDT 99", "Wednesday May 26 23:25:00 Eastern Daylight Time 99",
            "Wednesday May 26 23:25:00 GMT 99", "Wednesday May 26 23:25:00 GMT+05:30 99",
            "Wednesday May 26 23:25:00 +0530 99", "Wednesday May 26 23:25:00 -0800 1999",
            "Wednesday May 26 23:25:00 UTC 99", "Wednesday May 26 23:25:00 utc 99",
            "Wednesday May 26 23:25:00 PST 99", "Wednesday May 26 23:25:00 PDT 99",
            "Wednesday May 26 23:25:00 CEST 99", "Wednesday May 26 23:25:00 IST 99",
            "Wednesday May 26 23:25:00 XYZ 99", "Wednesday May 26 23:25:00 99",
            "Wednesday May 26 23:25:00 1999", "Wed May 26 23:25:00 1999 +0200",
            "Wed May 26 23:25:00 1999 Europe/Paris", "Saturday Jan 01 00:00:00 2000",
            "Friday Dec 31 23:59:59 GMT-14:00 1999", "Sunday Mar 28 02:30:00 CET 1999",
            "WEDNESDAY, MAY 26, 99", "wednesday, may 26, 99", "Wednesday,May 26, 99",
            "Wednesday, May  26, 99", "Wednesday, May 26, 99 ", " Wednesday, May 26, 99",
            "\u0661\u0662 May 2000 11:25:00", "\uff12\uff16 May 2000 11:25:00",
            "26 May \u0662\u0660\u0660\u0660 11:25:00", "D:\u0662\u0660\u0660\u0661",
            "26 May 2E3 11:25:00", "26 May 1E2 11:25:00", "26 May NaN 11:25:00",
            "26 May \u221e 11:25:00", "26 May -2000 11:25:00", "26 May 99999999999 11:25:00",
            "26 May 2000.5 11:25:00", "26 May 02000 11:25:00", "-26 May 2000 11:25:00",
            "5/12/-8", "5/12/2008 9:47", "1/1/1 1:1:1", "1/1/1", "12/31/9999",
            "Wednesday, May 26, 0", "2000 Jan 1 +0100", "2000 Jan 1 X",
        };
        for (String input : fixed) {
            inputs.add(input);
        }
        return inputs;
    }

    static List<String> jempboxInputs() {
        String[] fixed = {
            "\u0662\u0660\u0662\u0660-\u0660\u0661-\u0660\u0662",
            "\uff12\uff10\uff12\uff10-\uff10\uff16", "\u0968\u0966\u0968\u0966",
            "2020-\u0661\u0662", "2020-01-02T03:04:05+\u0660\u0665:30",
            "1500-01-01", "1000-02-29", "0001-01-01", "0000-01-01", "-999", "+999-01-01",
            "1582-10-05", "1582-10-14", "1582-10-15T00:00:00", "1582-10-04T23:59:59",
            "1582-12-31", "1583-00-01", "1582-13-01", "0400-03-01", "0004-02-29",
            "9999-13-01", "9999-12-32", "2020-99-99T99:99:99", "0000-00-00",
            "D:15000101120000Z", "1200-06-15T12:00:00+05:00",
            "01/02/NaN", "NaN/02/2020", "01/NaN/2020", "01/02/2E3", "1E1/02/2E1",
            "01/02/1E19", "01/02/99999999999999999999", "01/02/123456789012345678",
            "01/02/1234567890123456789", "01/02/9223372036854775807",
            "01/02/9223372036854775808", "01/02/\u221e", "01/02/-2020", "01/02/1E-1",
            "01/02/1E", "01/02/1EE2", "01/02/1E+2", "01/02/12E3456789012",
            "01/02/\u0662\u0660\u0662\u0660", "\u0660\u0661/02/2020", "01/02/2020.5",
            "01/02/0", "01/02/1", "13/45/2020", "01/02/2147483648", "01/02/4294967297",
            "Monday, January 05, NaN", "Monday, January NaN, 2020", "Monday, January 1E1, 2020",
            "Monday, January 05, 1500",
        };
        List<String> inputs = new ArrayList<>();
        for (String input : fixed) {
            inputs.add(input);
        }
        return inputs;
    }

    public static void main(String[] args) throws Exception {
        SimpleDateFormat signature = new SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ssZ", Locale.ROOT);
        try (PrintWriter out = new PrintWriter(args[0] + "/pdfbox-dates.txt", "UTF-8")) {
            for (String input : pdfboxInputs()) {
                String result;
                try {
                    Calendar calendar = DateConverter.toCalendar(input);
                    if (calendar == null) {
                        result = "NULL";
                    } else {
                        signature.setTimeZone(calendar.getTimeZone());
                        String signed = signature.format(calendar.getTime());
                        result = DateUtils.formatDate(calendar) + "\t" + signed;
                    }
                } catch (RuntimeException e) {
                    result = "RT " + e.getClass().getName();
                }
                out.println(key(input) + "\t" + result);
            }
        }
        try (PrintWriter out = new PrintWriter(args[0] + "/jempbox-dates.txt", "UTF-8")) {
            for (String input : jempboxInputs()) {
                String result;
                try {
                    Calendar calendar = org.apache.jempbox.impl.DateConverter.toCalendar(input);
                    if (calendar == null) {
                        result = "NULL";
                    } else {
                        calendar.setTimeZone(TimeZone.getTimeZone("UTC"));
                        result = String.format(Locale.ROOT, "%04d-%02d-%02dT%02d:%02d:%02dZ",
                            calendar.get(Calendar.YEAR), calendar.get(Calendar.MONTH) + 1,
                            calendar.get(Calendar.DAY_OF_MONTH), calendar.get(Calendar.HOUR_OF_DAY),
                            calendar.get(Calendar.MINUTE), calendar.get(Calendar.SECOND));
                        if (calendar.get(Calendar.ERA) == 0) {
                            result = "BC " + result;
                        }
                    }
                } catch (java.io.IOException e) {
                    result = "IO";
                } catch (RuntimeException e) {
                    result = "RT " + e.getClass().getName();
                }
                out.println(key(input) + "\t" + result);
            }
        }
    }
}
