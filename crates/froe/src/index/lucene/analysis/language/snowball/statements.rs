//! The statements of a routine body.

use super::ast::{Expression, Operator, Place, Register, Statement};
use super::lexer::Token;
use super::parser::Parser;

impl Parser {
    /// `{ statement* }`.
    pub(super) fn block_body(&mut self) -> Result<Vec<Statement>, String> {
        self.expect("{")?;
        let mut body = Vec::new();
        while !self.eat("}") {
            body.push(self.statement()?);
        }
        Ok(body)
    }

    fn statement(&mut self) -> Result<Statement, String> {
        if matches!(self.peek(), Some(Token::Punct("{"))) {
            return Ok(Statement::Block(self.block_body()?));
        }
        let keyword = match self.peek() {
            Some(Token::Word(word)) => word.clone(),
            _ => return Err(self.unexpected("a statement")),
        };
        if matches!(self.peek_second(), Some(Token::Punct(":"))) {
            return self.labelled();
        }
        match keyword.as_str() {
            "int" => self.declaration(),
            "if" => self.conditional(),
            "switch" => self.switch(),
            "break" => self.jump(true),
            "continue" => self.jump(false),
            "return" => {
                self.next()?;
                let value = self.expression()?;
                self.expect(";")?;
                Ok(Statement::Return(value))
            }
            _ => self.simple(),
        }
    }

    /// `label: do { … } while (false);` or `label: while (true) …`.
    fn labelled(&mut self) -> Result<Statement, String> {
        let name = self.word()?;
        self.expect(":")?;
        let label = self.label_slot(&name);
        if self.eat_word("do") {
            let body = Box::new(self.statement()?);
            self.expect_word("while")?;
            self.expect("(")?;
            self.expect_word("false")?;
            self.expect(")")?;
            self.expect(";")?;
            return Ok(Statement::Once { label, body });
        }
        self.expect_word("while")?;
        self.expect("(")?;
        self.expect_word("true")?;
        self.expect(")")?;
        let body = Box::new(self.statement()?);
        Ok(Statement::Forever { label, body })
    }

    fn label_slot(&mut self, name: &str) -> usize {
        let next = self.labels.len();
        *self.labels.entry(name.to_owned()).or_insert(next)
    }

    /// `int name;` or `int name = expression;`.
    fn declaration(&mut self) -> Result<Statement, String> {
        self.expect_word("int")?;
        let name = self.word()?;
        let next = self.locals.len();
        let slot = *self.locals.entry(name).or_insert(next);
        if self.eat(";") {
            return Ok(Statement::Block(Vec::new()));
        }
        self.expect("=")?;
        let value = self.expression()?;
        self.expect(";")?;
        Ok(Statement::Assign(Place::Local(slot), value))
    }

    fn conditional(&mut self) -> Result<Statement, String> {
        self.expect_word("if")?;
        self.expect("(")?;
        let condition = self.expression()?;
        self.expect(")")?;
        let then = Box::new(self.statement()?);
        let otherwise = if self.eat_word("else") {
            Some(Box::new(self.statement()?))
        } else {
            None
        };
        Ok(Statement::If {
            condition,
            then,
            otherwise,
        })
    }

    /// `switch (e) { case N: statement* … }`, kept flat for fall-through.
    fn switch(&mut self) -> Result<Statement, String> {
        self.expect_word("switch")?;
        self.expect("(")?;
        let selector = self.expression()?;
        self.expect(")")?;
        self.expect("{")?;
        let mut cases = Vec::new();
        let mut body = Vec::new();
        while !self.eat("}") {
            if self.eat_word("case") {
                let value = self.integer()?;
                self.expect(":")?;
                cases.push((value, body.len()));
            } else if cases.is_empty() {
                return Err(self.unexpected("`case`"));
            } else {
                body.push(self.statement()?);
            }
        }
        Ok(Statement::Switch {
            selector,
            cases,
            body,
        })
    }

    /// `break [label];` or `continue label;`.
    fn jump(&mut self, is_break: bool) -> Result<Statement, String> {
        self.next()?;
        let label = if self.eat(";") {
            None
        } else {
            let name = self.word()?;
            self.expect(";")?;
            Some(
                *self
                    .labels
                    .get(&name)
                    .ok_or_else(|| format!("{}: unknown label {name}", self.class_name))?,
            )
        };
        match (is_break, label) {
            (true, label) => Ok(Statement::Break(label)),
            (false, Some(label)) => Ok(Statement::Continue(label)),
            (false, None) => Err(format!("{}: an unlabelled continue", self.class_name)),
        }
    }

    /// An assignment, an increment, a `StringBuilder` copy, or a call.
    fn simple(&mut self) -> Result<Statement, String> {
        if let (Some(Token::Word(name)), Some(Token::Punct(after))) =
            (self.peek(), self.peek_second())
        {
            let (name, after) = (name.clone(), *after);
            if let Some(&field) = self.texts.get(&name) {
                return self.copy_out(field, &name);
            }
            if matches!(after, "=" | "++" | "--") {
                self.next()?;
                self.next()?;
                let place = self.place(&name)?;
                if place == Place::Register(Register::Limit) {
                    return Err(format!("{}: an assignment to limit", self.class_name));
                }
                let value = match after {
                    "=" => self.expression()?,
                    step => Expression::Binary(
                        if step == "++" {
                            Operator::Add
                        } else {
                            Operator::Subtract
                        },
                        Box::new(Expression::Read(place)),
                        Box::new(Expression::Constant(1)),
                    ),
                };
                self.expect(";")?;
                return Ok(Statement::Assign(place, value));
            }
        }
        let call = self.expression()?;
        if !matches!(call, Expression::Call(_) | Expression::Primitive(_)) {
            return Err(format!("{}: a statement that is no call", self.class_name));
        }
        self.expect(";")?;
        Ok(Statement::Evaluate(call))
    }

    /// `S_x = slice_to(S_x);` or `S_x = assign_to(S_x);`.
    fn copy_out(&mut self, field: usize, name: &str) -> Result<Statement, String> {
        self.next()?;
        self.expect("=")?;
        let primitive = self.word()?;
        self.expect("(")?;
        let argument = self.word()?;
        self.expect(")")?;
        self.expect(";")?;
        if argument != name {
            return Err(format!("{}: {name} copied into another", self.class_name));
        }
        match primitive.as_str() {
            "slice_to" => Ok(Statement::CopyOut {
                field,
                whole: false,
            }),
            "assign_to" => Ok(Statement::CopyOut { field, whole: true }),
            other => Err(format!("{}: {name} = {other}(…)", self.class_name)),
        }
    }

    /// Resolves a variable name.
    pub(super) fn place(&self, name: &str) -> Result<Place, String> {
        let register = match name {
            "cursor" => Some(Register::Cursor),
            "limit" => Some(Register::Limit),
            "limit_backward" => Some(Register::LimitBackward),
            "bra" => Some(Register::Bra),
            "ket" => Some(Register::Ket),
            _ => None,
        };
        if let Some(register) = register {
            return Ok(Place::Register(register));
        }
        if let Some(&slot) = self.locals.get(name) {
            return Ok(Place::Local(slot));
        }
        if let Some(&slot) = self.scalars.get(name) {
            return Ok(Place::Field(slot));
        }
        Err(format!("{}: unknown variable {name}", self.class_name))
    }
}
