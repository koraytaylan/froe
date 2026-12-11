//! `XPath` → SQL-2: the `XPath` tokenizer, prefixes, the location path,
//! selectors, predicates, operands and functions, path unions, ISO 9075
//! name decoding, the statement optimisation and the rendering of the
//! converted statement as SQL-2 text.
//!
//! QL §7.1–§7.7, §7.9, §7.10 and §15 specify the conversion; QL §7.8
//! specifies the optimisation. Task 1324 `convert-xpath-to-sql2` of
//! plan 0013 fills this module; task 1325 `optimise-xpath-statements`
//! fills its `optimise` child.
//!
//! [`convert`] is `XPathToSQL2Converter.convert`: the converted text is the
//! SQL-2 statement the engine parses with
//! `includeSelectorNameInWildcardColumns = false`. It is Java text, as
//! UTF-16 units, because an ISO 9075 escape such as `_xD800_` decodes to an
//! unpaired surrogate that Oak passes on to the SQL-2 parser.
//!
//! Errors: a `ParseException` for a syntax error (`Query:\n…(*)…`), an
//! `IllegalArgumentException` for a name compared with a non-literal, an
//! unknown `option(traversal …)` value or an absolute path appended to a
//! path, `R-query-stack-depth` past a nesting bound and `R-query-heap`
//! past the converted-size bound (see `parser`).
//! A message holding an unpaired surrogate shows it as U+FFFD.

#![allow(
    dead_code,
    reason = "the conversion is called by run-the-engine (1338) and filled by 1325"
)]

pub(crate) mod iso9075;
mod optimise;
mod parser;
mod render;
mod tokenizer;

use crate::query::QueryError;
use crate::query::model::settings::Settings;
use render::Selectors;

/// The refusal past the heap the image's JVM would need.
const HEAP: &str = "R-query-heap";

/// The bounds the converter refuses past.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    /// Recursion of Oak's parser: parentheses, `not(…)`, function
    /// arguments, `+n` and nested path unions (`Settings`'
    /// `nesting_depth_limit`).
    pub(crate) parse_depth: usize,
    /// Depth of the trees Oak builds without parser recursion — left-deep
    /// `and`/`or` chains and `|` lists — which its `optimize`, `toString`
    /// and `getCommonLeftPart` then recurse over, one frame per level.
    pub(crate) tree_depth: usize,
    /// UTF-16 units of the converted SQL-2 text, all union parts together.
    pub(crate) converted_units: usize,
}

/// The tree-depth bound of [`Limits::tree_depth`], measured in the image
/// (task 1318, QL §13.5) on its default 1 MiB request stack: an `or` chain
/// over distinct properties and a `|` list answered at 500 and overflowed
/// at 1000, an `and` chain at 1000 / 2000, nested path unions at 256 / 1024
/// statements. 250 stays safely below each.
pub(crate) const TREE_DEPTH_LIMIT: usize = 250;

/// The converted-text bound of [`Limits::converted_units`]: Java's array
/// limit, `Integer.MAX_VALUE - 8` chars. The image overflows its stack on
/// nested path unions (1024 statements) before its heap runs out (1318),
/// so under [`TREE_DEPTH_LIMIT`] this bound never binds.
pub(crate) const CONVERTED_UNITS_LIMIT: usize = 0x7FFF_FFF7;

impl Limits {
    /// The image's bounds.
    pub(super) fn image(settings: &Settings) -> Self {
        Self {
            parse_depth: settings.nesting_depth_limit,
            tree_depth: TREE_DEPTH_LIMIT,
            converted_units: CONVERTED_UNITS_LIMIT,
        }
    }
}

/// The refusal past [`Limits::converted_units`].
pub(super) fn too_large(limits: &Limits) -> QueryError {
    QueryError::refused(
        HEAP,
        format!(
            "the XPath statement converts to more than {} units of SQL-2",
            limits.converted_units
        ),
    )
}

/// The stack per level of [`Limits::parse_depth`]: the descent
/// spends several frames per level, and unoptimised builds spend up to
/// about 32 KiB on them (measured); the rest is headroom.
const STACK_PER_PARSE_LEVEL: usize = 128 * 1024;

/// The stack per level of [`Limits::tree_depth`]: one frame of
/// `optimize_expression`, `Expression::text` or `common_left_part` per
/// level, at most about 1.6 KiB in unoptimised builds (measured on a
/// 5,000-term `or` chain); the rest is headroom. The stack is reserved,
/// not committed: only the levels a statement reaches are touched.
const STACK_PER_TREE_LEVEL: usize = 4 * 1024;

/// The stack below the nesting levels.
const STACK_BASE: usize = 4 * 1024 * 1024;

/// `XPathToSQL2Converter(settings).convert(statement)`: the statement as
/// SQL-2 text (UTF-16 units).
///
/// The conversion recurses up to the nesting bounds, so it runs on a
/// thread of its own whose stack is sized from them, whatever the caller's
/// thread and the build profile.
pub(crate) fn convert(statement: &str, settings: &Settings) -> Result<Vec<u16>, QueryError> {
    convert_with(statement, settings, Limits::image(settings))
}

/// [`convert`] under `limits`.
fn convert_with(
    statement: &str,
    settings: &Settings,
    limits: Limits,
) -> Result<Vec<u16>, QueryError> {
    let stack = STACK_BASE
        .saturating_add(limits.parse_depth.saturating_mul(STACK_PER_PARSE_LEVEL))
        .saturating_add(limits.tree_depth.saturating_mul(STACK_PER_TREE_LEVEL));
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("froe-xpath".to_owned())
            .stack_size(stack)
            .spawn_scoped(scope, || convert_here(statement, settings, limits));
        match worker {
            Ok(worker) => worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            // No thread to be had: convert on this one.
            Err(_) => convert_here(statement, settings, limits),
        }
    })
}

/// [`convert_with`] on the calling thread.
///
/// The text's length is known before it is rendered
/// ([`render::Statement::units`]); its buffer is reserved whole first, and
/// a reservation the process cannot satisfy is refused as `R-query-heap`.
fn convert_here(
    statement: &str,
    settings: &Settings,
    limits: Limits,
) -> Result<Vec<u16>, QueryError> {
    let mut arena = Selectors::default();
    let query: Vec<u16> = statement.encode_utf16().collect();
    let converted =
        parser::Converter::new(settings, limits, &mut arena, 0).convert_to_statement(&query)?;
    let optimised = optimise::optimise(converted, settings, limits, &mut arena)?;
    if optimised.units > limits.converted_units {
        return Err(too_large(&limits));
    }
    let mut out = Vec::new();
    if out.try_reserve_exact(optimised.units).is_err() {
        return Err(QueryError::refused(
            HEAP,
            format!(
                "froe cannot allocate the {} units of the converted SQL-2 text",
                optimised.units
            ),
        ));
    }
    optimised.write_text(&arena, &mut out)?;
    if out.len() > limits.converted_units {
        return Err(too_large(&limits));
    }
    Ok(out)
}

/// `QueryEngineImpl.parseQuery`'s wrapping of a `ParseException` the SQL-2
/// parser raised on the converted text (QL §7.10):
/// `<statement> converted to SQL-2 <message>`, with the original as cause.
pub(crate) fn converted_to_sql2(statement: &str, error: QueryError) -> QueryError {
    if error.refusal.is_some() || error.java_class != tokenizer::PARSE_EXCEPTION {
        return error;
    }
    QueryError::new(
        tokenizer::PARSE_EXCEPTION,
        format!("{statement} converted to SQL-2 {}", error.message),
    )
    .caused_by(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `convert`, as Rust text.
    fn sql(xpath: &str) -> String {
        let converted =
            convert(xpath, &Settings::IMAGE).unwrap_or_else(|error| panic!("{xpath}: {error}"));
        String::from_utf16(&converted).unwrap()
    }

    /// The error `convert` raises.
    fn error(xpath: &str) -> QueryError {
        match convert(xpath, &Settings::IMAGE) {
            Ok(converted) => panic!(
                "{xpath}: converted to {}",
                String::from_utf16_lossy(&converted)
            ),
            Err(error) => error,
        }
    }

    /// The `ParseException` text `convert` raises.
    fn parse_error(xpath: &str) -> String {
        let error = error(xpath);
        assert_eq!(error.java_class, tokenizer::PARSE_EXCEPTION, "{xpath}");
        error.message
    }

    /// The `IllegalArgumentException` text `convert` raises.
    fn illegal_argument(xpath: &str) -> String {
        let error = error(xpath);
        assert_eq!(
            error.java_class,
            render::ILLEGAL_ARGUMENT_EXCEPTION,
            "{xpath}"
        );
        error.message
    }

    /// `AbstractQueryTest.formatSQL`'s comment shortening; its line breaks
    /// are undone, as the vectors below are kept on one line.
    fn shorten_comments(sql: &str) -> String {
        let trim = |text: &str| text.trim_matches(|c: char| c <= ' ').to_owned();
        let mut sql = sql.to_owned();
        let mut start = 0;
        while let Some(index) = sql
            .get(start..)
            .and_then(|rest| rest.find("/* "))
            .map(|at| at + start)
        {
            let end = sql[index..].find(" */").map_or(sql.len(), |at| at + index);
            sql = trim(&format!(
                "{} /* xpath ... {}",
                trim(&sql[..index]),
                trim(&sql[end..])
            ));
            start = index + 7;
        }
        sql
    }

    /// The vectors below: an `XPath` line, then its expected line.
    fn pairs(vectors: &str) -> Vec<(&str, &str)> {
        let lines: Vec<&str> = vectors
            .strip_prefix('\n')
            .unwrap_or(vectors)
            .lines()
            .collect();
        lines.chunks(2).map(|pair| (pair[0], pair[1])).collect()
    }

    #[test]
    fn oak_conversions_before_optimisation() {
        for (xpath, expected) in pairs(VALID) {
            assert_eq!(shorten_comments(&sql(xpath)), expected, "{xpath}");
        }
    }

    #[test]
    fn oak_invalid_vectors() {
        for (xpath, expected) in pairs(INVALID) {
            assert_eq!(parse_error(xpath).replace('\n', " "), expected, "{xpath}");
        }
    }

    // Oak's `xpath.txt` (oak-core test resources at jackrabbit-oak-1.90.0,
    // Apache-2.0): every `xpath2sql` vector whose result the statement
    // optimisation of QL §7.8 (task 1325) leaves alone — no union split, no
    // `jcr:primaryType` equality moved into the selector, no
    // `order by @jcr:score descending` — with `formatSQL`'s line breaks
    // joined back, and every `invalid:` vector, its line break a space.
    // Task 1325 runs them all.
    const VALID: &str = r#"
/jcr:root/content//element(*, nt:base)[fn:path() >= $lastValue] order by fn:path()
select [jcr:path], [jcr:score], * from [nt:base] as a where path(a) >= @lastValue and isdescendantnode(a, '/content') order by path(a) /* xpath ... */
/jcr:root/content//element(*, nt:base)[jcr:first(@vanityPath) >= $lastValue] order by jcr:first(@vanityPath), @jcr:path
select [jcr:path], [jcr:score], * from [nt:base] as a where first([vanityPath]) >= @lastValue and isdescendantnode(a, '/content') order by first([vanityPath]), [jcr:path] /* xpath ... */
/jcr:root/content//element(*, nt:base)[@jcr:lastModified >= $lastModified] order by @jcr:lastModified, @jcr:path
select [jcr:path], [jcr:score], * from [nt:base] as a where [jcr:lastModified] >= @lastModified and isdescendantnode(a, '/content') order by [jcr:lastModified], [jcr:path] /* xpath ... */
/jcr:root//element(*, nt:base)[jcr:contains(., 'hello')]/rep:excerpt()
select [jcr:path], [jcr:score], [rep:excerpt] from [nt:base] as a where contains(*, 'hello') and isdescendantnode(a, '/') /* xpath ... */
/jcr:root//element(*, nt:base)[jcr:contains(., 'hello')]/rep:excerpt(.)
select [jcr:path], [jcr:score], [rep:excerpt] from [nt:base] as a where contains(*, 'hello') and isdescendantnode(a, '/') /* xpath ... */
/jcr:root//element(*, nt:base)[jcr:contains(., 'hello')]/rep:excerpt(@jcr:title)
select [jcr:path], [jcr:score], [rep:excerpt(jcr:title)] from [nt:base] as a where contains(*, 'hello') and isdescendantnode(a, '/') /* xpath ... */
/jcr:root//element(*, nt:base)[jcr:contains(., 'hello')]/rep:excerpt(par1/@title)
select [jcr:path], [jcr:score], [rep:excerpt(par1/title)] from [nt:base] as a where contains(*, 'hello') and isdescendantnode(a, '/') /* xpath ... */
/jcr:root//element(*, nt:base)[jcr:contains(., 'hello')]/(rep:excerpt())
select [jcr:path], [jcr:score], [rep:excerpt] from [nt:base] as a where contains(*, 'hello') and isdescendantnode(a, '/') /* xpath ... */
/jcr:root//element(*, nt:base)[jcr:contains(., 'hello')]/(rep:excerpt(.))
select [jcr:path], [jcr:score], [rep:excerpt] from [nt:base] as a where contains(*, 'hello') and isdescendantnode(a, '/') /* xpath ... */
/jcr:root//element(*, nt:base)[jcr:contains(., 'hello')]/(rep:excerpt(jcr:content/@jcr:description) | | rep:excerpt(@jcr:title) | rep:excerpt(.))
select [jcr:path], [jcr:score], [rep:excerpt(jcr:content/jcr:description)], [rep:excerpt(jcr:title)], [rep:excerpt] from [nt:base] as a where contains(*, 'hello') and isdescendantnode(a, '/') /* xpath ... */
//*[@a='b']/rep:excerpt(.)
select [jcr:path], [jcr:score], [rep:excerpt] from [nt:base] as a where [a] = 'b' /* xpath ... */
//*[@a='b']/(rep:excerpt(.))
select [jcr:path], [jcr:score], [rep:excerpt] from [nt:base] as a where [a] = 'b' /* xpath ... */
//*[@a='b']/rep:excerpt(@a)
select [jcr:path], [jcr:score], [rep:excerpt(a)] from [nt:base] as a where [a] = 'b' /* xpath ... */
//*[@a='b']/(rep:excerpt(@a))
select [jcr:path], [jcr:score], [rep:excerpt(a)] from [nt:base] as a where [a] = 'b' /* xpath ... */
//*[@a='b']/rep:excerpt(a/@b)
select [jcr:path], [jcr:score], [rep:excerpt(a/b)] from [nt:base] as a where [a] = 'b' /* xpath ... */
//*[@a='b']/(rep:excerpt(a/@b))
select [jcr:path], [jcr:score], [rep:excerpt(a/b)] from [nt:base] as a where [a] = 'b' /* xpath ... */
//*[@a='b']/rep:excerpt(a/b/@c)
select [jcr:path], [jcr:score], [rep:excerpt(a/b/c)] from [nt:base] as a where [a] = 'b' /* xpath ... */
//*[@a='b']/(rep:excerpt(a/b/@c))
select [jcr:path], [jcr:score], [rep:excerpt(a/b/c)] from [nt:base] as a where [a] = 'b' /* xpath ... */
//*[@a='b']/(rep:excerpt(@a) | rep:excerpt(@b))
select [jcr:path], [jcr:score], [rep:excerpt(a)], [rep:excerpt(b)] from [nt:base] as a where [a] = 'b' /* xpath ... */
//*[@a='b']/(rep:excerpt(@a) | rep:excerpt(@b) | rep:excerpt(@c))
select [jcr:path], [jcr:score], [rep:excerpt(a)], [rep:excerpt(b)], [rep:excerpt(c)] from [nt:base] as a where [a] = 'b' /* xpath ... */
//*[@a='b']/(rep:excerpt(rel/@a) | rep:excerpt(rel/@b))
select [jcr:path], [jcr:score], [rep:excerpt(rel/a)], [rep:excerpt(rel/b)] from [nt:base] as a where [a] = 'b' /* xpath ... */
//*[@a='b']/(rep:excerpt(.) | rep:excerpt(@a))
select [jcr:path], [jcr:score], [rep:excerpt], [rep:excerpt(a)] from [nt:base] as a where [a] = 'b' /* xpath ... */
//*[@a='b']/(rep:excerpt(.) | rep:excerpt(rel/@a) | rep:excerpt(rel/@b))
select [jcr:path], [jcr:score], [rep:excerpt], [rep:excerpt(rel/a)], [rep:excerpt(rel/b)] from [nt:base] as a where [a] = 'b' /* xpath ... */
/jcr:root//*/(rep:facet(jcr:data/jcr:createdBy))
select [jcr:path], [jcr:score], [rep:facet(jcr:data/jcr:createdBy)] from [nt:base] as a where isdescendantnode(a, '/') /* xpath ... */
/jcr:root//*/(rep:facet(jcr:createdBy))
select [jcr:path], [jcr:score], [rep:facet(jcr:createdBy)] from [nt:base] as a where isdescendantnode(a, '/') /* xpath ... */
/jcr:root/content//* option(index tag a, index name b)
select [jcr:path], [jcr:score], * from [nt:base] as a where isdescendantnode(a, '/content') option(index name [b], index tag [a]) /* xpath ... */
/jcr:root/home//element(*,rep:Authorizable)[jcr:like(@rep:authorizableId,'@')]
select [jcr:path], [jcr:score], * from [rep:Authorizable] as a where [rep:authorizableId] like '@' and isdescendantnode(a, '/home') /* xpath ... */
/jcr:root/content/text/element/rep:excerpt/jcr:content//element(*,nt:unstructured)
select [jcr:path], [jcr:score], * from [nt:unstructured] as a where isdescendantnode(a, '/content/text/element/rep:excerpt/jcr:content') /* xpath ... */
//element(*, oak:QueryIndexDefinition)/*
select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.* from [oak:QueryIndexDefinition] as a inner join [nt:base] as b on ischildnode(b, a) /* xpath ... */
//element(*, oak:QueryIndexDefinition)//*
select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.* from [oak:QueryIndexDefinition] as a inner join [nt:base] as b on isdescendantnode(b, a) /* xpath ... */
/jcr:root/content//*[jcr:contains(., 'x')] order by @jcr:score ascending
select [jcr:path], [jcr:score], * from [nt:base] as a where contains(*, 'x') and isdescendantnode(a, '/content') order by [jcr:score] /* xpath ... */
/jcr:root/content//*[jcr:contains(., 'x')] order by @title
select [jcr:path], [jcr:score], * from [nt:base] as a where contains(*, 'x') and isdescendantnode(a, '/content') order by [title] /* xpath ... */
/jcr:root/testroot//b/c/d/*[@jcr:uuid='1' or @jcr:uuid='2']
select d.[jcr:path] as [jcr:path], d.[jcr:score] as [jcr:score], d.* from [nt:base] as a inner join [nt:base] as b on ischildnode(b, a) inner join [nt:base] as c on ischildnode(c, b) inner join [nt:base] as d on ischildnode(d, c) where name(a) = 'b' and isdescendantnode(a, '/testroot') and name(b) = 'c' and name(c) = 'd' and d.[jcr:uuid] in('1', '2') /* xpath ... */
/jcr:root/test/*[@a='1' and b='2'and jcr:contains(c, '3')and jcr:contains(., '4')and jcr:contains(@d, '5')]order by e
select [jcr:path], [jcr:score], * from [nt:base] as a where [a] = '1' and [b] = '2' and contains([c/*], '3') and contains(*, '4') and contains([d], '5') and ischildnode(a, '/test') order by [e] /* xpath ... */
/jcr:root//_x002e_test/element(*,rep:User)[_x002e_tokens/@jcr:primaryType]
select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.* from [nt:base] as a inner join [rep:User] as b on ischildnode(b, a) where name(a) = '.test' and isdescendantnode(a, '/') and b.[.tokens/jcr:primaryType] is not null /* xpath ... */
//*[@x = 1 or @x = 2]
select [jcr:path], [jcr:score], * from [nt:base] as a where [x] in(1, 2) /* xpath ... */
//*[@x = 1 or @x = 2 or @x = 3]
select [jcr:path], [jcr:score], * from [nt:base] as a where [x] in(1, 2, 3) /* xpath ... */
//My_x0020_Documents
select [jcr:path], [jcr:score], * from [nt:base] as a where name(a) = 'My Documents' /* xpath ... */
//*[fn:name() = 'My Documents']
select [jcr:path], [jcr:score], * from [nt:base] as a where upper(name(a)) = 'never matches' /* xpath ... */
//*[fn:name() = 'My_x0020_Documents']
select [jcr:path], [jcr:score], * from [nt:base] as a where name(a) = 'My Documents' /* xpath ... */
//*[fn:name() <> 'My_x0020_Documents']
select [jcr:path], [jcr:score], * from [nt:base] as a where name(a) <> 'My Documents' /* xpath ... */
//*[fn:upper-case(fn:name()) > 'MY_x0020_DOCS']
select [jcr:path], [jcr:score], * from [nt:base] as a where upper(name(a)) > 'MY DOCS' /* xpath ... */
//*[fn:lower-case(fn:name()) < 'my_x0020_docs']
select [jcr:path], [jcr:score], * from [nt:base] as a where lower(name(a)) < 'my docs' /* xpath ... */
//*[fn:lower-case(fn:upper-case(fn:name())) >= 'my_x0020_docs']
select [jcr:path], [jcr:score], * from [nt:base] as a where lower(upper(name(a))) >= 'my docs' /* xpath ... */
//*[fn:upper-case(fn:lower-case(fn:name())) <= 'MY_x0020_DOCS']
select [jcr:path], [jcr:score], * from [nt:base] as a where upper(lower(name(a))) <= 'MY DOCS' /* xpath ... */
//*[jcr:like(fn:name(), '%My Documents%')]
select [jcr:path], [jcr:score], * from [nt:base] as a where name(a) like '%My Documents%' /* xpath ... */
/*[jcr:contains(., 'hello')]/rep:excerpt(.)
select [jcr:path], [jcr:score], [rep:excerpt] from [nt:base] as a where contains(*, 'hello') and issamenode(a, '/') /* xpath ... */
testroot//child/..[@foo1]
select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.* from [nt:base] as a inner join [nt:base] as b on ischildnode(a, b) where name(a) = 'child' and isdescendantnode(a, '/testroot') and b.[foo1] is not null /* xpath ... */
//*[@jcr:uuid='1' or @jcr:uuid='2']//*[@jcr:uuid]/(@jcr:uuid)
select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.[jcr:uuid] as [jcr:uuid] from [nt:base] as a inner join [nt:base] as b on isdescendantnode(b, a) where a.[jcr:uuid] in('1', '2') and b.[jcr:uuid] is not null /* xpath ... */
testroot//child/.[@foo1]
select [jcr:path], [jcr:score], * from [nt:base] as a where [foo1] is not null and name(a) = 'child' and isdescendantnode(a, '/testroot') /* xpath ... */
testroot//child[@foo1]
select [jcr:path], [jcr:score], * from [nt:base] as a where [foo1] is not null and name(a) = 'child' and isdescendantnode(a, '/testroot') /* xpath ... */
test.root//ch.ild[@fo.o1]
select [jcr:path], [jcr:score], * from [nt:base] as a where [fo.o1] is not null and name(a) = 'ch.ild' and isdescendantnode(a, '/test.root') /* xpath ... */
/jcr:root/testroot/node11
select [jcr:path], [jcr:score], * from [nt:base] as a where issamenode(a, '/testroot/node11') /* xpath ... */
/jcr:root/testroot/./node11
select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.* from [nt:base] as a inner join [nt:base] as b on ischildnode(b, a) where ischildnode(a, '/testroot') and name(b) = 'node11' /* xpath ... */
/jcr:root/testroot/././node11
select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.* from [nt:base] as a inner join [nt:base] as b on ischildnode(b, a) where ischildnode(a, '/testroot') and name(b) = 'node11' /* xpath ... */
/test
select [jcr:path], [jcr:score], * from [nt:base] as a where name(a) = 'test' and issamenode(a, '/') /* xpath ... */
test
select [jcr:path], [jcr:score], * from [nt:base] as a where issamenode(a, '/test') /* xpath ... */
jcr:root
select [jcr:path], [jcr:score], * from [nt:base] as a where issamenode(a, '/jcr:root') /* xpath ... */
/jcr:root
select [jcr:path], [jcr:score], * from [nt:base] as a where issamenode(a, '/') /* xpath ... */
//jcr:root
select [jcr:path], [jcr:score], * from [nt:base] as a where name(a) = 'jcr:root' /* xpath ... */
*
select [jcr:path], [jcr:score], * from [nt:base] as a where ischildnode(a, '/') /* xpath ... */
/*
select [jcr:path], [jcr:score], * from [nt:base] as a where issamenode(a, '/') /* xpath ... */
//*
select [jcr:path], [jcr:score], * from [nt:base] as a /* xpath ... */
//element(hello, nt:base)
select [jcr:path], [jcr:score], * from [nt:base] as a where name(a) = 'hello' /* xpath ... */
test/*
select [jcr:path], [jcr:score], * from [nt:base] as a where ischildnode(a, '/test') /* xpath ... */
element(*, nt:folder)
select [jcr:path], [jcr:score], * from [nt:folder] as a where ischildnode(a, '/') /* xpath ... */
//test
select [jcr:path], [jcr:score], * from [nt:base] as a where name(a) = 'test' /* xpath ... */
/jcr:root[@foo = 'does-not-exist']
select [jcr:path], [jcr:score], * from [nt:base] as a where [foo] = 'does-not-exist' and issamenode(a, '/') /* xpath ... */

select [jcr:path], [jcr:score], * from [nt:base] as a where name(a) = 'jcr:root' /* xpath ... */
/jcr:root/testroot/*/node11
select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.* from [nt:base] as a inner join [nt:base] as b on ischildnode(b, a) where ischildnode(a, '/testroot') and name(b) = 'node11' /* xpath ... */
//testRoot/*[@text = 'foo']
select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.* from [nt:base] as a inner join [nt:base] as b on ischildnode(b, a) where name(a) = 'testRoot' and b.[text] = 'foo' /* xpath ... */
/jcr:root/testroot/*[jcr:contains(., '"quick brown" -cat')]
select [jcr:path], [jcr:score], * from [nt:base] as a where contains(*, '"quick brown" -cat') and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot//*[jcr:contains(@jcr:data, 'lazy')]
select [jcr:path], [jcr:score], * from [nt:base] as a where contains([jcr:data], 'lazy') and isdescendantnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[jcr:contains(jcr:content, 'lazy')]
select [jcr:path], [jcr:score], * from [nt:base] as a where contains([jcr:content/*], 'lazy') and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[jcr:contains(*, 'lazy')]
select [jcr:path], [jcr:score], * from [nt:base] as a where contains([*/*], 'lazy') and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[jcr:contains(*/@jcr:data, 'lazy')]
select [jcr:path], [jcr:score], * from [nt:base] as a where contains([*/jcr:data], 'lazy') and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[jcr:contains(*/@*, 'lazy')]
select [jcr:path], [jcr:score], * from [nt:base] as a where contains([*/*], 'lazy') and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[@prop1 = 1 and jcr:like(fn:name(), 'F%')]
select [jcr:path], [jcr:score], * from [nt:base] as a where [prop1] = 1 and name(a) like 'F%' and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[jcr:contains(., 'jackrabbit')]/(@my:title|@my:x)
select [jcr:path], [jcr:score], [my:title], [my:x] from [nt:base] as a where contains(*, 'jackrabbit') and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[jcr:contains(., 'jackrabbit')]/@my:title
select [jcr:path], [jcr:score], [my:title] from [nt:base] as a where contains(*, 'jackrabbit') and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[jcr:contains(., 'jackrabbit')]/rep:excerpt(.)
select [jcr:path], [jcr:score], [rep:excerpt] from [nt:base] as a where contains(*, 'jackrabbit') and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[fn:lower-case(@prop1) = 'foo']
select [jcr:path], [jcr:score], * from [nt:base] as a where lower([prop1]) = 'foo' and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[fn:lower-case(@prop1) != 'foo']
select [jcr:path], [jcr:score], * from [nt:base] as a where lower([prop1]) <> 'foo' and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[fn:lower-case(@prop1) <= 'foo']
select [jcr:path], [jcr:score], * from [nt:base] as a where lower([prop1]) <= 'foo' and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[fn:lower-case(@prop1) >= 'foo']
select [jcr:path], [jcr:score], * from [nt:base] as a where lower([prop1]) >= 'foo' and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[fn:lower-case(@prop1) < 'foo']
select [jcr:path], [jcr:score], * from [nt:base] as a where lower([prop1]) < 'foo' and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[fn:lower-case(@prop1) > 'foo']
select [jcr:path], [jcr:score], * from [nt:base] as a where lower([prop1]) > 'foo' and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[fn:lower-case(@prop1) <> 'foo']
select [jcr:path], [jcr:score], * from [nt:base] as a where lower([prop1]) <> 'foo' and ischildnode(a, '/testroot') /* xpath ... */
/jcr:root/testroot/*[@prop1 = 1 and fn:name() = 'node1']
select [jcr:path], [jcr:score], * from [nt:base] as a where [prop1] = 1 and name(a) = 'node1' and ischildnode(a, '/testroot') /* xpath ... */
//element(*,mix:language)[fn:lower-case(@jcr:language)='en']//element(*,sling:Message)[@sling:message]/(@sling:key|@sling:message)
select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.[sling:key] as [sling:key], b.[sling:message] as [sling:message] from [mix:language] as a inner join [sling:Message] as b on isdescendantnode(b, a) where lower(a.[jcr:language]) = 'en' and b.[sling:message] is not null /* xpath ... */
//element(*,mix:language)[fn:upper-case(@jcr:language)='en']//element(*,sling:Message)[@sling:message]/(@sling:key|@sling:message)
select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.[sling:key] as [sling:key], b.[sling:message] as [sling:message] from [mix:language] as a inner join [sling:Message] as b on isdescendantnode(b, a) where upper(a.[jcr:language]) = 'en' and b.[sling:message] is not null /* xpath ... */
//element(*,my:type)
select [jcr:path], [jcr:score], * from [my:type] as a /* xpath ... */
//element(*,my:type)/rep:excerpt(.)
select [jcr:path], [jcr:score], [rep:excerpt] from [my:type] as a /* xpath ... */
//element(*,my:type)/@my:title
select [jcr:path], [jcr:score], [my:title] from [my:type] as a /* xpath ... */
//element(*,my:type)/(@my:title | @my:text)
select [jcr:path], [jcr:score], [my:title], [my:text] from [my:type] as a /* xpath ... */
/jcr:root/testdata/node[@jcr:primaryType]
select [jcr:path], [jcr:score], * from [nt:base] as a where [jcr:primaryType] is not null and issamenode(a, '/testdata/node') /* xpath ... */
/jcr:root/test//jcr:xmltext
select [jcr:path], [jcr:score], * from [nt:base] as a where name(a) = 'jcr:xmltext' and isdescendantnode(a, '/test') /* xpath ... */
/jcr:root/test//text()
select [jcr:path], [jcr:score], * from [nt:base] as a where name(a) = 'jcr:xmltext' and isdescendantnode(a, '/test') /* xpath ... */
/jcr:root/test/jcr:xmltext
select [jcr:path], [jcr:score], * from [nt:base] as a where issamenode(a, '/test/jcr:xmltext') /* xpath ... */
/jcr:root/test/text()
select [jcr:path], [jcr:score], * from [nt:base] as a where issamenode(a, '/test/jcr:xmltext') /* xpath ... */
//*[@name='Hello']
select [jcr:path], [jcr:score], * from [nt:base] as a where [name] = 'Hello' /* xpath ... */
/jcr:root//*[@name='Hello']
select [jcr:path], [jcr:score], * from [nt:base] as a where [name] = 'Hello' and isdescendantnode(a, '/') /* xpath ... */
content/*
select [jcr:path], [jcr:score], * from [nt:base] as a where ischildnode(a, '/content') /* xpath ... */
content//*
select [jcr:path], [jcr:score], * from [nt:base] as a where isdescendantnode(a, '/content') /* xpath ... */
content//*[@name='Hello']
select [jcr:path], [jcr:score], * from [nt:base] as a where [name] = 'Hello' and isdescendantnode(a, '/content') /* xpath ... */
/jcr:root/content//*[@name='Hello']
select [jcr:path], [jcr:score], * from [nt:base] as a where [name] = 'Hello' and isdescendantnode(a, '/content') /* xpath ... */
//*[jcr:contains(., 'test')] order by @jcr:score
select [jcr:path], [jcr:score], * from [nt:base] as a where contains(*, 'test') order by [jcr:score] /* xpath ... */
/jcr:root//*[jcr:contains(., 'test')] order by @jcr:score
select [jcr:path], [jcr:score], * from [nt:base] as a where contains(*, 'test') and isdescendantnode(a, '/') order by [jcr:score] /* xpath ... */
/jcr:root//element(*, test)
select [jcr:path], [jcr:score], * from [test] as a where isdescendantnode(a, '/') /* xpath ... */
/jcr:root//element(*, user)[test/@jcr:primaryType]
select [jcr:path], [jcr:score], * from [user] as a where [test/jcr:primaryType] is not null and isdescendantnode(a, '/') /* xpath ... */
/jcr:root/content//*[(@sling:resourceType = 'start')]
select [jcr:path], [jcr:score], * from [nt:base] as a where [sling:resourceType] = 'start' and isdescendantnode(a, '/content') /* xpath ... */
/jcr:root/content//*[(@sling:resourceType = 'page')]
select [jcr:path], [jcr:score], * from [nt:base] as a where [sling:resourceType] = 'page' and isdescendantnode(a, '/content') /* xpath ... */
/jcr:root/content/dam//element(*, asset)
select [jcr:path], [jcr:score], * from [asset] as a where isdescendantnode(a, '/content/dam') /* xpath ... */
/jcr:root/content/dam//element(*, asset)[jcr:content/metadata/@dam:scene]
select [jcr:path], [jcr:score], * from [asset] as a where [jcr:content/metadata/dam:scene] is not null and isdescendantnode(a, '/content/dam') /* xpath ... */
/jcr:root/etc/cloud//*[(@sling:resourceType = 'framework')]
select [jcr:path], [jcr:score], * from [nt:base] as a where [sling:resourceType] = 'framework' and isdescendantnode(a, '/etc/cloud') /* xpath ... */
/jcr:root/etc/cloud//*[(@sling:resourceType = 'analytics')]
select [jcr:path], [jcr:score], * from [nt:base] as a where [sling:resourceType] = 'analytics' and isdescendantnode(a, '/etc/cloud') /* xpath ... */
/jcr:root/etc/workflow//element(*,Item)[not(meta/@archived) and not(meta/@archived = true())]
select [jcr:path], [jcr:score], * from [Item] as a where [meta/archived] is null and not([meta/archived] = true) and isdescendantnode(a, '/etc/workflow') /* xpath ... */
/jcr:root/etc/workflow//element(*,Item)[not(meta/@archived) and not(meta/@archived = false())]
select [jcr:path], [jcr:score], * from [Item] as a where [meta/archived] is null and not([meta/archived] = false) and isdescendantnode(a, '/etc/workflow') /* xpath ... */
/jcr:root/etc/workflow//element(*,Item)[not(meta/@archived) and not(meta/@archived = true)]
select [jcr:path], [jcr:score], * from [Item] as a where [meta/archived] is null and not([meta/archived] = true) and isdescendantnode(a, '/etc/workflow') /* xpath ... */
/jcr:root/home//element()
select [jcr:path], [jcr:score], * from [nt:base] as a where isdescendantnode(a, '/home') /* xpath ... */
/jcr:root/home//element(*)
select [jcr:path], [jcr:score], * from [nt:base] as a where isdescendantnode(a, '/home') /* xpath ... */
//element(*, my:type)
select [jcr:path], [jcr:score], * from [my:type] as a /* xpath ... */
//element(*, my:type)/@my:title
select [jcr:path], [jcr:score], [my:title] from [my:type] as a /* xpath ... */
//element(*, my:type)/(@my:title | @my:text)
select [jcr:path], [jcr:score], [my:title], [my:text] from [my:type] as a /* xpath ... */
/jcr:root/nodes//element(*, my:type)
select [jcr:path], [jcr:score], * from [my:type] as a where isdescendantnode(a, '/nodes') /* xpath ... */
/jcr:root/some/element(nodes, my:type)
select [jcr:path], [jcr:score], * from [my:type] as a where issamenode(a, '/some/nodes') /* xpath ... */
/jcr:root/some/nodes/element(*, my:type)
select [jcr:path], [jcr:score], * from [my:type] as a where ischildnode(a, '/some/nodes') /* xpath ... */
/jcr:root/some/nodes//element(*, my:type)
select [jcr:path], [jcr:score], * from [my:type] as a where isdescendantnode(a, '/some/nodes') /* xpath ... */
//element(*, my:type)[@my:title = 'JSR 170']
select [jcr:path], [jcr:score], * from [my:type] as a where [my:title] = 'JSR 170' /* xpath ... */
//element(*, my:type)[jcr:like(@title,'%Java%')]
select [jcr:path], [jcr:score], * from [my:type] as a where [title] like '%Java%' /* xpath ... */
//element(*, my:type)[jcr:contains(., 'JSR 170')]
select [jcr:path], [jcr:score], * from [my:type] as a where contains(*, 'JSR 170') /* xpath ... */
//element(*, my:type)[@my:title]
select [jcr:path], [jcr:score], * from [my:type] as a where [my:title] is not null /* xpath ... */
//element(*, my:type)[not(@my:title)]
select [jcr:path], [jcr:score], * from [my:type] as a where [my:title] is null /* xpath ... */
//element(*, my:type)[@my:value < -1.0]
select [jcr:path], [jcr:score], * from [my:type] as a where [my:value] < -1.0 /* xpath ... */
//element(*, my:type)[@my:value > +10123123123]
select [jcr:path], [jcr:score], * from [my:type] as a where [my:value] > 10123123123 /* xpath ... */
//element(*, my:type)[@my:value <= 10.3e-3]
select [jcr:path], [jcr:score], * from [my:type] as a where [my:value] <= 10.3e-3 /* xpath ... */
//element(*, my:type)[@my:value >= 0e3]
select [jcr:path], [jcr:score], * from [my:type] as a where [my:value] >= 0e3 /* xpath ... */
//element(*, my:type)[@my:value <> 'Joe''s Caffee']
select [jcr:path], [jcr:score], * from [my:type] as a where [my:value] <> 'Joe''s Caffee' /* xpath ... */
//element(*, my:type)[(not(@my:title) and @my:subject)]
select [jcr:path], [jcr:score], * from [my:type] as a where [my:title] is null and [my:subject] is not null /* xpath ... */
//element(*, my:type)[not(@my:value > 0 and @my:value < 100)]
select [jcr:path], [jcr:score], * from [my:type] as a where not([my:value] > 0 and [my:value] < 100) /* xpath ... */
//element(*, my:type) order by @jcr:lastModified
select [jcr:path], [jcr:score], * from [my:type] as a order by [jcr:lastModified] /* xpath ... */
//element(*, my:type)order by @my:date descending, @my:title ascending
select [jcr:path], [jcr:score], * from [my:type] as a order by [my:date] desc, [my:title] /* xpath ... */
//element(*, my:type)[jcr:contains(., 'jcr')]order by jcr:score() descending
select [jcr:path], [jcr:score], * from [my:type] as a where contains(*, 'jcr') order by score(a) desc /* xpath ... */
//element(*, my:type)[jcr:contains(@my:title, 'jcr')]order by jcr:score() descending
select [jcr:path], [jcr:score], * from [my:type] as a where contains([my:title], 'jcr') order by score(a) desc /* xpath ... */
"#;
    const INVALID: &str = r"
/
Query: (*)/; expected: jcr:root, /, *, @, (, .
/[@name='data']
Query: /[(*)@name='data']; expected: jcr:root, /, *, @, (, .
//[@name='data']
Query: //[(*)@name='data']; expected: *, @, (, .
//child/[@id='2.1']
Query: //child/[(*)@id='2.1']; expected: jcr:root, /, *, @, (, .
//
Query: /(*)/; expected: *, @, (, .
[@name='data']
Query: [(*)@name='data']; expected: /, *, @, (, .
//testRoot/*[@jcr:primaryType='nt:unstructured' and @text eq 'foo']
Query: //testRoot/*[@jcr:primaryType='nt:unstructured' and @text eq(*)'foo']; expected: ]
/jcr:root/testroot/people/jcr:deref(@worksfor, '*')
Query: /jcr:root/testroot/people/jcr:deref(@(*)worksfor, '*')
[invalid/query
Query: [(*)invalid/query; expected: /, *, @, (, .
//element(*, my:type)[@my:value = -'x']
Query: //element(*, my:type)[@my:value = -'x'(*)]
//element(-1, my:type)
Query: //element(-(*)1, my:type); expected: identifier
//element(*, my:type)[not @my:title]
Query: //element(*, my:type)[not @(*)my:title]; expected: (
//element(*, my:type)[@my:value = +'x']
Query: //element(*, my:type)[@my:value = +'x'(*)]
//element(*, my:type)[@my:value = ['x']
Query: //element(*, my:type)[@my:value = [(*)'x']; expected: @, true, false, $, -, +, *, ., @, (
//element(*, my:type)[jcr:strike(@title,'%Java%')]
Query: //element(*, my:type)[jcr:strike(@(*)title,'%Java%')]; expected: jcr:like | jcr:contains | jcr:score | xs:dateTime | fn:lower-case | fn:upper-case | jcr:first | fn:name | fn:local-name | fn:path | rep:similar | rep:spellcheck | rep:suggest
//element(*, my:type)[
Query: //element(*, my:type)(*)[; expected: fn:not, not, (, @, true, false, $, -, +, *, ., @, (
//element(*, my:type)[@my:value >= %]
Query: //element(*, my:type)[@my:value >= %(*)]; expected: @, true, false, $, -, +, *, ., @, (
";

    // QL §7.2: prefixes.
    #[test]
    fn explain_measure_and_the_empty_query() {
        assert_eq!(
            sql("  explain //*[@a]"),
            "explain select [jcr:path], [jcr:score], * from [nt:base] as a where [a] is not null /* xpath: //*[@a] */"
        );
        assert_eq!(
            sql("measure//*"),
            "measure select [jcr:path], [jcr:score], * from [nt:base] as a /* xpath: //* */"
        );
        assert_eq!(
            sql("explain measure /jcr:root"),
            "explain measure select [jcr:path], [jcr:score], * from [nt:base] as a where issamenode(a, '/') /* xpath: /jcr:root */"
        );
        // "explain" needs its space; the empty query is //jcr:root.
        assert_eq!(
            sql(""),
            "select [jcr:path], [jcr:score], * from [nt:base] as a where name(a) = 'jcr:root' /* xpath: //jcr:root */"
        );
        assert_eq!(
            sql("explain"),
            "select [jcr:path], [jcr:score], * from [nt:base] as a where issamenode(a, '/explain') /* xpath: explain */"
        );
    }

    // QL §7.3: the location path.
    #[test]
    fn location_paths() {
        let s = "select [jcr:path], [jcr:score], * from [nt:base] as a";
        assert_eq!(
            sql("foo"),
            format!("{s} where ischildnode(a, '/foo') /* xpath: foo */")
                .replace("ischildnode(a, '/foo')", "issamenode(a, '/foo')")
        );
        assert_eq!(
            sql("/jcr:root/*"),
            format!("{s} where ischildnode(a, '/') /* xpath: /jcr:root/* */")
        );
        assert_eq!(
            sql("/jcr:root//*"),
            format!("{s} where isdescendantnode(a, '/') /* xpath: /jcr:root//* */")
        );
        assert_eq!(
            sql("/jcr:root/a/b/*"),
            format!("{s} where ischildnode(a, '/a/b') /* xpath: /jcr:root/a/b/* */")
        );
        assert_eq!(
            sql("/jcr:root/a/b"),
            format!("{s} where issamenode(a, '/a/b') /* xpath: /jcr:root/a/b */")
        );
        assert_eq!(
            sql("/*"),
            format!("{s} where issamenode(a, '/') /* xpath: /* */")
        );
        assert_eq!(
            sql("//x_x0020_y"),
            format!("{s} where name(a) = 'x y' /* xpath: //x_x0020_y */")
        );
        assert_eq!(
            sql("//element(my_x0020_name, my:type)"),
            "select [jcr:path], [jcr:score], * from [my:type] as a where name(a) = 'my name' /* xpath: //element(my_x0020_name, my:type) */"
        );
        assert_eq!(
            sql("//text()"),
            format!("{s} where name(a) = 'jcr:xmltext' /* xpath: //text() */")
        );
        assert_eq!(
            sql("/jcr:root/a/text()"),
            format!("{s} where issamenode(a, '/a/jcr:xmltext') /* xpath: /jcr:root/a/text() */")
        );
        assert!(sql("//a/./b").contains("name(b) = 'b'"));
        assert_eq!(
            sql("//a/.."),
            "select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.* from [nt:base] as a inner join [nt:base] as b on ischildnode(a, b) where name(a) = 'a' /* xpath: //a/.. */"
        );
        assert_eq!(
            sql("//.."),
            format!("{s} where name(a) = '..' /* xpath: //.. */")
        );
        assert_eq!(
            sql("//a//b"),
            "select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.* from [nt:base] as a inner join [nt:base] as b on isdescendantnode(b, a) where name(a) = 'a' and name(b) = 'b' /* xpath: //a//b */"
        );
    }

    // QL §7.3: properties, excerpts and column lists.
    #[test]
    fn column_lists() {
        assert_eq!(
            sql("//*/(@a | rep:spellcheck() | rep:suggest(.) | rep:facet(b/@c) | rep:excerpt(@d))"),
            "select [jcr:path], [jcr:score], [a], [rep:spellcheck()], [rep:suggest()], [rep:facet(b/c)], [rep:excerpt(d)] from [nt:base] as a /* xpath: //*/(@a | rep:spellcheck() | rep:suggest(.) | rep:facet(b/@c) | rep:excerpt(@d)) */"
                .replace("//*/(@a", "//* /(@a")
        );
        // The re-opened child step has no condition left, so it is merged
        // away, and the column keeps naming its selector `b` (Oak's text).
        assert_eq!(
            sql("//a/*/@b"),
            "select [jcr:path], [jcr:score], b.[b] from [nt:base] as a where name(a) = 'a' /* xpath: //a/* /@b */"
        );
        assert_eq!(
            sql("/jcr:root/@x"),
            "select [jcr:path], [jcr:score], [x] from [nt:base] as a where ischildnode(a, '/') /* xpath: /jcr:root/@x */"
        );
    }

    // QL §7.4: joins and their limit.
    #[test]
    fn too_many_joins() {
        let deep = "/*".repeat(23);
        assert!(sql(&format!("/jcr:root{deep}")).contains(" as w on ischildnode(w, v)"));
        assert_eq!(
            parse_error(&format!("/jcr:root{deep}/*")),
            format!("Query:\n/jcr:root{deep}/(*)*; expected: too many joins")
        );
        assert_eq!(
            parse_error("/jcr:root/a/jcr:root"),
            "Query:\n/jcr:root/a/jcr:roo(*)t; expected: jcr:root needs to be at the beginning"
        );
        assert_eq!(
            parse_error("/jcr:root/.."),
            "Query:\n/jcr:root/.(*).; expected: ["
        );
    }

    // QL §7.5: predicates.
    #[test]
    fn predicates() {
        let w = |xpath: &str| {
            let text = sql(xpath);
            let start = text.find(" where ").map_or(text.len(), |at| at + 7);
            let end = text.find(" /* xpath").unwrap();
            text[start..end].to_owned()
        };
        assert_eq!(
            w("//*[@a = 1 and @b <> 2 and @c != 3]"),
            "[a] = 1 and [b] <> 2 and [c] <> 3"
        );
        assert_eq!(
            w("//*[@a < 1 and @b > 2 and @c <= 3 and @d >= 4]"),
            "[a] < 1 and [b] > 2 and [c] <= 3 and [d] >= 4"
        );
        assert_eq!(w("//*[not(@a)]"), "[a] is null");
        assert_eq!(w("//*[fn:not(@a = 'x')]"), "not([a] = 'x')");
        // QL §7.8: the `or` is split into a union.
        assert_eq!(
            w("//*[(@a or @b) and @c]"),
            "[c] is not null and [a] is not null union select [jcr:path], [jcr:score], * \
             from [nt:base] as a where [c] is not null and [b] is not null"
        );
        assert_eq!(
            w("//*[not((@a or @b) and @c)]"),
            "not(([a] is not null or [b] is not null) and [c] is not null)"
        );
        assert_eq!(w("//*[@a = 1 or @a = 2 or @a = 3]"), "[a] in(1, 2, 3)");
        assert_eq!(w("//*[jcr:like(@a, 'x%')]"), "[a] like 'x%'");
        assert_eq!(
            w("//*[jcr:contains(jcr:content, 'x')]"),
            "contains([jcr:content/*], 'x')"
        );
        assert_eq!(w("//*[rep:similar(., '/a')]"), "similar(*, '/a')");
        assert_eq!(
            w("//*[rep:native('lucene', 'x:y')]"),
            "native(a, 'lucene', 'x:y')"
        );
        assert_eq!(w("//*[rep:spellcheck('x')]"), "spellcheck('x')");
        assert_eq!(w("//*[rep:suggest('x')]"), "suggest('x')");
        assert_eq!(w("//*[@a][@b]"), "[a] is not null and [b] is not null");
    }

    // QL §7.6: operands and functions.
    #[test]
    fn operands_and_functions() {
        let w = |xpath: &str| {
            let text = sql(xpath);
            let start = text.find(" where ").unwrap() + 7;
            let end = text.find(" /* xpath").unwrap();
            text[start..end].to_owned()
        };
        assert_eq!(
            w("//*[@a = -1.5e3 and @b = +2 and @c = true() and @d = false]"),
            "[a] = -1.5e3 and [b] = 2 and [c] = true and [d] = false"
        );
        assert_eq!(w("//*[@a = \"it's\"]"), "[a] = 'it''s'");
        assert_eq!(w("//*[@a = $x]"), "[a] = @x");
        assert_eq!(
            w("//*[x/y/@z = 1 and */@w = 2 and @* = 3]"),
            "[x/y/z] = 1 and [*/w] = 2 and * = 3"
        );
        assert_eq!(w("//*[jcr:score() > 1]"), "score(a) > 1");
        assert_eq!(
            w("//*[xs:dateTime(@d) > xs:dateTime('2020-01-01T00:00:00.000Z')]"),
            "cast([d] as date) > cast('2020-01-01T00:00:00.000Z' as date)"
        );
        assert_eq!(w("//*[fn:coalesce(@a, @b) = 1]"), "coalesce([a], [b]) = 1");
        assert_eq!(w("//*[jcr:first(@a) = 1]"), "first([a]) = 1");
        assert_eq!(
            w("//*[fn:lower-case(@a) = 'x' and fn:upper-case(@b) = 'Y']"),
            "lower([a]) = 'x' and upper([b]) = 'Y'"
        );
        assert_eq!(w("//*[fn:string-length(@a) = 1]"), "length([a]) = 1");
        assert_eq!(
            w("//*[fn:path() = '/a' and fn:local-name(.) = 'b']"),
            "path(a) = '/a' and localname(a) = 'b'"
        );
        assert_eq!(w("//*[@a_x0020_b = 1]"), "[a b] = 1");
    }

    // QL §7.6: name comparisons.
    #[test]
    fn name_comparisons() {
        let w = |xpath: &str| {
            let text = sql(xpath);
            let start = text.find(" where ").unwrap() + 7;
            let end = text.find(" /* xpath").unwrap();
            text[start..end].to_owned()
        };
        assert_eq!(w("//*[fn:name() = 'a_x0020_b']"), "name(a) = 'a b'");
        assert_eq!(
            w("//*[fn:name() = 'a b']"),
            "upper(name(a)) = 'never matches'"
        );
        assert_eq!(
            w("//*[fn:lower-case(fn:name()) = 'x_X0020_y']"),
            "lower(name(a)) = 'x_X0020_y'"
        );
        assert_eq!(w("//*[fn:name() = 'a_x002F_b']"), "name(a) = 'a/b'");
        assert_eq!(w("//*[fn:name() = $n]"), "name(a) = 'n'");
        assert_eq!(w("//*[jcr:like(fn:name(), 'a b%')]"), "name(a) like 'a b%'");
        assert_eq!(
            illegal_argument("//*[fn:name() = @x]"),
            "Can only compare a name against a string literal, not [x]"
        );
        // `contains(name, …)` is a name, so an `or` beside it must be a
        // literal; under `not(…)` the `or` is not split into a union.
        assert_eq!(
            illegal_argument("//*[not(jcr:contains(fn:name(), 'x') or @a)]"),
            "Can only compare a name against a string literal, not [a] is not null"
        );
    }

    // QL §7.7: path unions.
    #[test]
    fn path_unions() {
        assert_eq!(
            sql("/jcr:root/(a | b)/*"),
            "select [jcr:path], [jcr:score], * from [nt:base] as a where ischildnode(a, '/a') /* xpath: /jcr:root/a /* */ union select [jcr:path], [jcr:score], * from [nt:base] as a where ischildnode(a, '/b') /* xpath: /jcr:root/ b/* */"
        );
        assert_eq!(
            sql("explain /jcr:root/(a|b) order by @x option(traversal fail)"),
            "explain select [jcr:path], [jcr:score], * from [nt:base] as a where issamenode(a, '/a') /* xpath: /jcr:root/a order by @x option(traversal fail) */ union select [jcr:path], [jcr:score], * from [nt:base] as a where issamenode(a, '/b') /* xpath: /jcr:root/b order by @x option(traversal fail) */ order by [x] option(traversal FAIL)"
        );
        assert_eq!(
            parse_error("/jcr:root/(a | b"),
            "Query:\n/jcr:root/(a(*)| b; expected: empty query or missing ')'"
        );
    }

    // QL §7.9: options and the comment.
    #[test]
    fn options_and_comment() {
        assert_eq!(
            sql(
                "//* option(index tag x, index name y, offset 2 limit 3, prefetches 4, prefetch ('a', 'b''c'), traversal ok)"
            ),
            "select [jcr:path], [jcr:score], * from [nt:base] as a option(traversal OK, index name [y], index tag [x], offset 2, limit 3, prefetches 4, prefetch ('a', 'b''c')) /* xpath: //* option(index tag x, index name y, offset 2 limit 3, prefetches 4, prefetch ('a', 'b''c'), traversal ok) */"
        );
        assert_eq!(
            sql("//* option()"),
            "select [jcr:path], [jcr:score], * from [nt:base] as a option() /* xpath: //* option() */"
        );
        assert_eq!(
            sql("//*[@a='*/']"),
            "select [jcr:path], [jcr:score], * from [nt:base] as a where [a] = '*/' /* xpath: //*[@a='* /'] */"
        );
        assert_eq!(
            illegal_argument("//* option(traversal stra\u{df}e)"),
            "No enum constant org.apache.jackrabbit.oak.query.QueryOptions.Traversal.STRASSE"
        );
        assert_eq!(
            sql("//* option(traversal fa\u{131}l)"),
            "select [jcr:path], [jcr:score], * from [nt:base] as a option(traversal FAIL) /* xpath: //* option(traversal fa\u{131}l) */"
        );
    }

    #[test]
    fn an_absolute_name_cannot_be_appended() {
        assert_eq!(
            illegal_argument("/jcr:root/_x002f_a"),
            "Cannot append absolute path /a"
        );
    }

    #[test]
    fn deep_nesting_is_refused_by_name() {
        // Parser recursion: parentheses and nested path unions.
        let limit = Settings::IMAGE.nesting_depth_limit;
        let nested = format!("//*[{}@a{}]", "(".repeat(limit), ")".repeat(limit));
        let refused = error(&nested);
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
        let shallow = format!("//*[{}@a{}]", "(".repeat(limit - 2), ")".repeat(limit - 2));
        assert!(sql(&shallow).contains("where [a] is not null"));
        let unions = "/(a|b)".repeat(limit + 1);
        assert_eq!(
            error(&format!("/jcr:root{unions}")).refusal,
            Some("R-query-stack-depth")
        );
        // Tree depth: flat chains and `|` lists, past their own bound.
        let tight = Limits {
            tree_depth: 50,
            ..Limits::image(&Settings::IMAGE)
        };
        let chain = |n: usize, op: &str| {
            let terms: Vec<String> = (0..n).map(|i| format!("@p{i}")).collect();
            format!("//*[{}]", terms.join(op))
        };
        let refused = convert_with(&chain(50, " and "), &Settings::IMAGE, tight).unwrap_err();
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
        assert!(convert_with(&chain(48, " or "), &Settings::IMAGE, tight).is_ok());
        let parts: Vec<String> = (0..60).map(|i| format!("a{i}")).collect();
        let list = format!("/jcr:root/({})", parts.join("|"));
        let refused = convert_with(&list, &Settings::IMAGE, tight).unwrap_err();
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
    }

    #[test]
    fn long_chains_and_lists_convert_up_to_the_measured_bound() {
        // Oak recurses once per term over these and overflows the image's
        // stack past a few hundred (1318); froe converts up to the bound.
        let limit = TREE_DEPTH_LIMIT;
        let terms: Vec<String> = (0..limit - 2).map(|i| format!("@p{i}")).collect();
        let text = sql(&format!("//*[{}]", terms.join(" and ")));
        assert!(text.contains("[p0] is not null and [p1] is not null"));
        assert!(text.contains(&format!("and [p{}] is not null /* xpath", limit - 3)));
        let text = sql(&format!("//*[{}]", terms.join(" or ")));
        assert!(text.contains(&format!(" or [p{}] is not null", limit - 3)));
        let parts: Vec<String> = (0..limit).map(|i| format!("a{i}")).collect();
        let text = sql(&format!("/jcr:root/({})", parts.join("|")));
        assert_eq!(text.matches(" union ").count(), limit - 1);
        let parts: Vec<String> = (0..1000).map(|i| format!("a{i}")).collect();
        let refused = error(&format!("/jcr:root/({})", parts.join("|")));
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
        let terms: Vec<String> = (0..1000).map(|i| format!("@p{i}")).collect();
        let refused = error(&format!("//*[{}]", terms.join(" or ")));
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
    }

    #[test]
    fn path_unions_are_capped_by_count() {
        // Seven unions in a row convert 128 statements, within the bound.
        let text = sql(&format!("/jcr:root{}", "/(a|b)".repeat(7)));
        assert_eq!(text.matches(" union ").count(), 127);
        assert!(text.starts_with(
            "select [jcr:path], [jcr:score], * from [nt:base] as a where issamenode(a, '/a/a/a/a/a/a/a')"
        ));
        // Ten overflow the image (1024 statements); froe refuses them.
        let refused = error(&format!("/jcr:root{}", "/(a|b)".repeat(10)));
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
    }

    #[test]
    fn the_converted_text_is_bounded_by_size() {
        let statement = format!("/jcr:root{}", "/(a|b)".repeat(6));
        let full = sql(&statement).encode_utf16().count();
        let at = |units: usize| Limits {
            converted_units: units,
            ..Limits::image(&Settings::IMAGE)
        };
        let converted = convert_with(&statement, &Settings::IMAGE, at(full)).unwrap();
        assert_eq!(converted.len(), full);
        let refused = convert_with(&statement, &Settings::IMAGE, at(full - 1)).unwrap_err();
        assert_eq!(refused.refusal, Some("R-query-heap"));
        assert_eq!(
            refused.message,
            format!(
                "the XPath statement converts to more than {} units of SQL-2",
                full - 1
            )
        );
        // A plain statement is bounded too.
        let refused = convert_with("//*[@a]", &Settings::IMAGE, at(10)).unwrap_err();
        assert_eq!(refused.refusal, Some("R-query-heap"));
    }

    #[test]
    fn sql2_errors_are_wrapped_with_the_statement() {
        let inner = QueryError::new(tokenizer::PARSE_EXCEPTION, "Query: select (*)x");
        let wrapped = converted_to_sql2("//x", inner.clone());
        assert_eq!(wrapped.message, "//x converted to SQL-2 Query: select (*)x");
        assert_eq!(wrapped.cause.as_deref(), Some(&inner));
        let other = QueryError::new(render::ILLEGAL_ARGUMENT_EXCEPTION, "x");
        assert_eq!(converted_to_sql2("//x", other.clone()), other);
    }
}
