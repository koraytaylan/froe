//! `XPath` path-union splitting (`convertToUnion`).

use super::limits::FUNCTION;
use super::parser::Converter;
use super::render::Statement;
use super::tokenizer::{TokenType, Tokenizer};
use crate::query::QueryError;

impl Converter<'_> {
    /// `convertToUnion(query, statement, startParseIndex)`: splits the
    /// parenthesised step at its top-level `|` and converts
    /// `begin + part + end` for each part with a fresh converter.
    pub(super) fn convert_to_union(
        &mut self,
        query: &[u16],
        statement: &Statement,
        start_parse_index: usize,
    ) -> Result<Statement, QueryError> {
        let open = u16::from(b'(');
        let start = query[start_parse_index..]
            .iter()
            .position(|&unit| unit == open)
            .map_or(start_parse_index, |offset| start_parse_index + offset);
        let begin = &query[..start];
        let part_list = &query[start..];
        let mut scanner = Tokenizer::new(part_list)?;
        scanner.read()?;
        let mut last_or_index = scanner.parse_index;
        scanner.read_expected("(")?;
        let mut level = 0_i64;
        let mut parts: Vec<Vec<u16>> = Vec::new();
        let mut parse_index;
        loop {
            parse_index = scanner.parse_index;
            if scanner.read_if("(")? {
                level += 1;
            } else if scanner.read_if(")")? {
                let was = level;
                level -= 1;
                if was <= 0 {
                    break;
                }
            } else if scanner.read_if("|")? && level == 0 {
                parts.push(part_list[last_or_index..parse_index - 1].to_vec());
                last_or_index = parse_index;
            } else if scanner.token_type == TokenType::End {
                return Err(self.missing_paren_error());
            } else {
                scanner.read()?;
            }
        }
        parts.push(part_list[last_or_index..parse_index - 1].to_vec());
        let end = &part_list[parse_index..];
        let mut result: Option<Statement> = None;
        let mut order_list = Vec::new();
        let mut query_options = None;
        self.enter(FUNCTION)?;
        for part in parts {
            let mut q = begin.to_vec();
            q.extend(part);
            q.extend_from_slice(end);
            let mut converter =
                Converter::new(self.settings, self.limits, &mut *self.arena, self.depth);
            let mut part_statement = converter.convert_to_statement(&q)?;
            order_list = std::mem::take(&mut part_statement.order_list);
            query_options = part_statement.query_options.take();
            part_statement.recount(self.arena);
            result = Some(match result {
                None => part_statement,
                Some(previous) => {
                    self.checked_statement(Statement::union(previous, part_statement))?
                }
            });
        }
        self.leave(FUNCTION);
        let mut result = result.unwrap_or_default();
        result.order_list = order_list;
        result.query_options = query_options;
        result.explain = statement.explain;
        result.measure = statement.measure;
        result.recount(self.arena);
        self.checked_statement(result)
    }
}
