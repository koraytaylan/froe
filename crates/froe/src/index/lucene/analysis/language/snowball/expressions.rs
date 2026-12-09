//! Expressions, by Java's precedence: `||`, `&&`, equality, relational,
//! additive, unary, primary.

use super::ast::{Direction, Expression, Operator, Primitive, Text};
use super::lexer::Token;
use super::parser::Parser;

/// The binary levels, loosest first, each with its operators.
const LEVELS: [&[(&str, Operator)]; 5] = [
    &[("||", Operator::Or)],
    &[("&&", Operator::And)],
    &[("==", Operator::Equal), ("!=", Operator::NotEqual)],
    &[
        ("<=", Operator::LessOrEqual),
        (">=", Operator::GreaterOrEqual),
        ("<", Operator::Less),
        (">", Operator::Greater),
    ],
    &[("+", Operator::Add), ("-", Operator::Subtract)],
];

impl Parser {
    /// One expression.
    pub(super) fn expression(&mut self) -> Result<Expression, String> {
        self.level(0)
    }

    fn level(&mut self, depth: usize) -> Result<Expression, String> {
        let Some(operators) = LEVELS.get(depth) else {
            return self.unary();
        };
        let mut left = self.level(depth + 1)?;
        'operators: loop {
            for (symbol, operator) in *operators {
                if self.eat(symbol) {
                    let right = self.level(depth + 1)?;
                    left = Expression::Binary(*operator, Box::new(left), Box::new(right));
                    continue 'operators;
                }
            }
            return Ok(left);
        }
    }

    fn unary(&mut self) -> Result<Expression, String> {
        if self.eat("!") {
            return Ok(Expression::Not(Box::new(self.unary()?)));
        }
        if self.eat("-") {
            return Ok(Expression::Negate(Box::new(self.unary()?)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Expression, String> {
        match self.next()? {
            Token::Number(number) => i32::try_from(number)
                .map(Expression::Constant)
                .map_err(|_| format!("{number} overflows")),
            Token::Punct("(") => {
                let inner = self.expression()?;
                self.expect(")")?;
                Ok(inner)
            }
            Token::Word(word) if word == "true" => Ok(Expression::Constant(1)),
            Token::Word(word) if word == "false" => Ok(Expression::Constant(0)),
            Token::Word(word) if self.eat("(") => self.call(&word),
            Token::Word(word) => Ok(Expression::Read(self.place(&word)?)),
            other => Err(format!("{}: unexpected {other:?}", self.class_name)),
        }
    }

    /// A call, its `(` consumed.
    fn call(&mut self, name: &str) -> Result<Expression, String> {
        if name.starts_with("r_") {
            self.expect(")")?;
            return Ok(Expression::Call(self.routine_slot(name)));
        }
        let (stem, direction) = name
            .strip_suffix("_b")
            .map_or((name, Direction::Forward), |stem| {
                (stem, Direction::Backward)
            });
        let primitive = match stem {
            "eq_s" => self.equals_literal(direction)?,
            "eq_v" => Primitive::Equals(direction, Text::Field(self.text_field()?)),
            "in_grouping" | "out_grouping" => {
                self.grouping_call(direction, stem == "in_grouping")?
            }
            "find_among" => self.find_among(direction)?,
            "slice_from" if direction == Direction::Forward => {
                Primitive::SliceFrom(self.text_argument()?)
            }
            "slice_del" if direction == Direction::Forward => Primitive::SliceDelete,
            "insert" if direction == Direction::Forward => self.insert()?,
            _ => return Err(format!("{}: an unknown call {name}", self.class_name)),
        };
        self.expect(")")?;
        Ok(Expression::Primitive(primitive))
    }

    /// `eq_s(n, "…")`, whose `n` must be the literal's length.
    fn equals_literal(&mut self, direction: Direction) -> Result<Primitive, String> {
        let size = self.integer()?;
        self.expect(",")?;
        let text = self.text()?;
        if usize::try_from(size).ok() != Some(text.len()) {
            return Err(format!("{}: eq_s of the wrong size", self.class_name));
        }
        Ok(Primitive::Equals(direction, Text::Literal(text)))
    }

    fn grouping_call(&mut self, direction: Direction, inside: bool) -> Result<Primitive, String> {
        let name = self.word()?;
        let grouping = *self
            .groupings
            .get(&name)
            .ok_or_else(|| format!("{}: unknown grouping {name}", self.class_name))?;
        self.expect(",")?;
        let min = self.integer()?;
        self.expect(",")?;
        let max = self.integer()?;
        let needed = usize::try_from((max - min) >> 3).map_err(|_| "a reversed grouping")? + 1;
        if self.program.groupings[grouping].len() < needed {
            return Err(format!("{}: grouping {name} too short", self.class_name));
        }
        Ok(Primitive::Grouping {
            direction,
            inside,
            grouping,
            min,
            max,
        })
    }

    /// `find_among(a_N, size)`, whose size must be the table's.
    fn find_among(&mut self, direction: Direction) -> Result<Primitive, String> {
        let name = self.word()?;
        let table = *self
            .amongs
            .get(&name)
            .ok_or_else(|| format!("{}: unknown table {name}", self.class_name))?;
        self.expect(",")?;
        let size = self.integer()?;
        if usize::try_from(size).ok() != Some(self.program.amongs[table].len()) {
            return Err(format!("{}: find_among of the wrong size", self.class_name));
        }
        Ok(Primitive::FindAmong(direction, table))
    }

    fn insert(&mut self) -> Result<Primitive, String> {
        let from = self.expression()?;
        self.expect(",")?;
        let to = self.expression()?;
        self.expect(",")?;
        let text = self.text_argument()?;
        Ok(Primitive::Insert(Box::new(from), Box::new(to), text))
    }

    /// A string literal or an `S_` field.
    fn text_argument(&mut self) -> Result<Text, String> {
        if matches!(self.peek(), Some(Token::Text(_))) {
            return Ok(Text::Literal(self.text()?));
        }
        Ok(Text::Field(self.text_field()?))
    }

    fn text_field(&mut self) -> Result<usize, String> {
        let name = self.word()?;
        self.texts
            .get(&name)
            .copied()
            .ok_or_else(|| format!("{}: unknown string field {name}", self.class_name))
    }
}
