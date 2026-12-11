<%@page session="false" import="javax.jcr.*,javax.jcr.query.*,java.util.*"%><%@taglib prefix="sling" uri="http://sling.apache.org/taglibs/sling/1.0"%><sling:defineObjects/><%!
/*
 * Plan 0013's query probe (crates/froe-cli/tests/interop/query/mod.rs):
 * one statement through the JCR query API of the admin session, as QL §14
 * asks for it.
 *
 * Parameters (POST, UTF-8):
 *   statement  the statement, verbatim (EXPLAIN and MEASURE included);
 *   language   the JCR language name, verbatim; JCR-SQL2 when absent;
 *   limit      Query.setLimit, when present;
 *   offset     Query.setOffset, when present;
 *   bind       lines `name\ttype\tvalue`, name and value base64, type a
 *              PropertyType name: Query.bindValue(name,
 *              ValueFactory.createValue(value, type)), in line order;
 *   mode       `rows` (default): every row's Row.getValues();
 *              `paths`: every row's Row.getPath(selector) for each of
 *              QueryResult.getSelectorNames();
 *              `explain`: every row's Row.getValue("plan") and
 *              Row.getValue("statement"), as `row` lines. By name,
 *              because for EXPLAIN getColumnNames() answers the explained
 *              query's columns, not `plan` and `statement` (observed in
 *              the pinned image).
 *
 * Every line is `tag` then tab-separated fields, each field escaped by
 * `esc`, so any Java string round-trips and a null is the token \N:
 *   columns   QueryResult.getColumnNames()
 *   selectors QueryResult.getSelectorNames()
 *   row       one cell per value: \N, or `PropertyType name:string`
 *   path      one field per selector: the path or \N
 *   done      the number of rows; the iteration ended without an exception
 *   exception stage, class, message: what was thrown instead of a 500
 *   cause     class, message: each cause below it, outermost first
 * The stage is `prepare` (createQuery, bindValue, setLimit, setOffset),
 * `execute` (execute, getColumnNames, getSelectorNames, getRows) or
 * `iterate` (hasNext, nextRow and the row's own calls), so an exception
 * Oak raises while iterating is told apart from one raised before any row.
 */
static String esc(String text) {
    if (text == null) return "\\N";
    StringBuilder out = new StringBuilder(text.length() + 8);
    for (int i = 0; i < text.length(); i++) {
        char c = text.charAt(i);
        boolean paired = Character.isHighSurrogate(c) && i + 1 < text.length() && Character.isLowSurrogate(text.charAt(i + 1));
        if (paired) {
            out.append(c).append(text.charAt(++i));
        } else if (c == '\\') {
            out.append("\\\\");
        } else if (c == '\t') {
            out.append("\\t");
        } else if (c == '\n') {
            out.append("\\n");
        } else if (c == '\r') {
            out.append("\\r");
        } else if (c < 0x20 || c == 0x7f || Character.isSurrogate(c)) {
            out.append(String.format("\\u%04x", (int) c));
        } else {
            out.append(c);
        }
    }
    return out.toString();
}

static void line(JspWriter out, String tag, List<String> fields) throws Exception {
    StringBuilder text = new StringBuilder(tag);
    for (String field : fields) text.append('\t').append(field);
    out.print(text.append('\n').toString());
}

static List<String> escaped(String[] values) {
    List<String> fields = new ArrayList<String>();
    for (String value : values) fields.add(esc(value));
    return fields;
}

static String text(String field) throws Exception {
    return new String(Base64.getDecoder().decode(field), "UTF-8");
}

static void report(JspWriter out, String stage, Throwable e) throws Exception {
    line(out, "exception", Arrays.asList(esc(stage), esc(e.getClass().getName()), esc(e.getMessage())));
    Set<Throwable> seen = Collections.newSetFromMap(new IdentityHashMap<Throwable, Boolean>());
    seen.add(e);
    for (Throwable c = e.getCause(); c != null && seen.add(c); c = c.getCause()) {
        line(out, "cause", Arrays.asList(esc(c.getClass().getName()), esc(c.getMessage())));
    }
}
%><%
response.setContentType("text/plain");
response.setCharacterEncoding("UTF-8");
Session s = resourceResolver.adaptTo(Session.class);
String statement = request.getParameter("statement");
String language = request.getParameter("language");
String limit = request.getParameter("limit");
String offset = request.getParameter("offset");
String bind = request.getParameter("bind");
String mode = request.getParameter("mode");
boolean paths = "paths".equals(mode);
boolean explain = "explain".equals(mode);
String stage = "prepare";
long count = 0;
try {
    Query query = s.getWorkspace().getQueryManager().createQuery(statement, language == null || language.isEmpty() ? Query.JCR_SQL2 : language);
    if (bind != null) {
        ValueFactory vf = s.getValueFactory();
        for (String binding : bind.split("\n")) {
            if (binding.isEmpty()) continue;
            String[] f = binding.split("\t", -1);
            query.bindValue(text(f[0]), vf.createValue(text(f[2]), PropertyType.valueFromName(f[1])));
        }
    }
    if (limit != null && !limit.isEmpty()) query.setLimit(Long.parseLong(limit));
    if (offset != null && !offset.isEmpty()) query.setOffset(Long.parseLong(offset));
    stage = "execute";
    QueryResult result = query.execute();
    line(out, "columns", escaped(result.getColumnNames()));
    String[] selectors = result.getSelectorNames();
    line(out, "selectors", escaped(selectors));
    RowIterator rows = result.getRows();
    stage = "iterate";
    while (rows.hasNext()) {
        Row row = rows.nextRow();
        List<String> fields = new ArrayList<String>();
        if (paths) {
            for (String selector : selectors) fields.add(esc(row.getPath(selector)));
            line(out, "path", fields);
        } else {
            Value[] values = explain ? new Value[] { row.getValue("plan"), row.getValue("statement") } : row.getValues();
            for (Value value : values) {
                fields.add(value == null ? "\\N" : esc(PropertyType.nameFromValue(value.getType()) + ":" + value.getString()));
            }
            line(out, "row", fields);
        }
        count++;
    }
    line(out, "done", Collections.singletonList(Long.toString(count)));
} catch (Throwable e) {
    report(out, stage, e);
}
%>
