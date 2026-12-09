import java.io.PrintWriter;
import java.util.ArrayList;
import java.util.Calendar;
import java.util.List;
import java.util.Locale;
import java.util.TimeZone;

import org.apache.jempbox.impl.DateConverter;

/**
 * Writes pdf-xmp/dates.txt: jempbox's DateConverter.toCalendar over crafted
 * strings, each formatted as Tika's DateUtils.formatDate(Calendar) writes it.
 * Each line is the input as hexadecimal UTF-16 units, a tab, then the date,
 * "NULL", "IO" (an IOException) or "RT <class>" (a RuntimeException).
 * Run in the image (default Locale en_US, time zone GMT) with jempbox on the
 * class path: java -cp .:jempbox-1.8.17.jar XmpDates <out>/dates.txt
 */
public class XmpDates {
    public static void main(String[] args) throws Exception {
        List<String> inputs = new ArrayList<>();
        String[] fixed = {
            "2020", "2020-06", "2020-13-45T25:61:61", "2020-01-02T03:04:05+05:30",
            "2020-01-02T03:04:05-05:30", "2020-01-02T03:04:05Z", "20x", "", " ",
            "D:20200102030405+01'00'", "D:20200102030405-08'00'", "D:20200102030405Z00'00'",
            "2020-01-02T03:04", "2020-01-02T03:04:05+05", "1999-12-31T23:59:59-12:00",
            "01/02/2020", "12/31/1999 10:00:00", " 01/ 02/ 2020", "1/2/2020x", "13/40/2020",
            "00/00/2020", "01/02/", "01-02-2020", "01/02/20", "1E1/02/2020", "+1/02/2020",
            "Monday, January 05, 2020", "monday, JANUARY 5, 2020", "Mon, Jan 05, 2020",
            "Friday, May 1, 2020", "Sunday, March 01, 1999", "Saturday,January 05, 2020",
            "Wednesday, September 9, 2009", "Wednesday, Sep 9, 2009", "Wednesday, Sept 9, 2009",
            "Thursday, July 4, 1996", "Monday, Juy 4, 1996", "Friday, October 1, 2010",
            "Friday,  June 1, 2010", "Friday, June  1, 2010", "Friday, June 1,  2010",
            "Friday, June\t1, 2010", "Friday,\tJune 1, 2010", "Friday, June 1, 2010 at 10:00PM",
            "Fri, December 25, 2015", "fri, dec 25, 2015", "Monday, Jun 1, 2015",
            "Mondayx, June 1, 2015", "Monday , June 1, 2015", "Monday, June1, 2015",
            "2020.5", "abcd", "abcdefgh", "2020ab", "20200102030405.5Z", "2020+1", "+020",
            "2020-1-+2", "0000", "1582-10-04", "1583-01-01", "9999-12-31T23:59:59Z",
            "10000-01-01", "2020-02-30", "2020-01-02T03:04:05+99:99", "2020-01-02T03:04:05+0",
            "2020-01-02T03:04:05+", "2020-01-02T03:04:05x", "2020-01-02T03:04:05Zjunk",
            "D:2020", "D:", "D:20", "TTTT2020", "2020TTTT01", "--2020", "01/02/2020Z",
        };
        for (String input : fixed) {
            inputs.add(input);
        }
        try (PrintWriter out = new PrintWriter(args[0], "UTF-8")) {
            for (String input : inputs) {
                StringBuilder key = new StringBuilder();
                for (int i = 0; i < input.length(); i++) {
                    key.append(String.format("%04x", (int) input.charAt(i)));
                }
                String result;
                try {
                    Calendar calendar = DateConverter.toCalendar(input);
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
                out.println((key.length() == 0 ? "-" : key.toString()) + "\t" + result);
            }
        }
    }
}
