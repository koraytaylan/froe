//! Parses a generated stemmer class into a [`Program`].
//!
//! The class level: the `a_N` tables, the `g_N` groupings, the fields and
//! the methods. `copy_from`, `equals` and `hashCode` are skipped — the
//! filter never calls them — and the `serialVersionUID` and
//! `methodObject` fields carry nothing a stem depends on. Statements and
//! expressions are in [`super::statements`] and [`super::expressions`].
//!
//! The parser is strict: a construct outside what the Snowball compiler
//! emits is an error, never a guess.

use std::collections::HashMap;

use super::ast::{Among, Program, Routine};
use super::lexer::{Token, tokenize};

/// The parser's state: the tokens, and every name resolved so far.
pub(super) struct Parser {
    tokens: Vec<Token>,
    at: usize,
    pub(super) program: Program,
    pub(super) class_name: String,
    pub(super) amongs: HashMap<String, usize>,
    pub(super) groupings: HashMap<String, usize>,
    pub(super) scalars: HashMap<String, usize>,
    pub(super) texts: HashMap<String, usize>,
    /// Routine slots, allocated on first mention, with whether a body has
    /// been parsed for each.
    routines: HashMap<String, (usize, bool)>,
    /// The routine names `Among` entries mention.
    conditions: Vec<String>,
    /// The current routine's locals and labels.
    pub(super) locals: HashMap<String, usize>,
    pub(super) labels: HashMap<String, usize>,
}

/// Parses one class.
pub(super) fn parse(source: &str) -> Result<Program, String> {
    let mut parser = Parser {
        tokens: tokenize(source)?,
        at: 0,
        program: Program::default(),
        class_name: String::new(),
        amongs: HashMap::new(),
        groupings: HashMap::new(),
        scalars: HashMap::new(),
        texts: HashMap::new(),
        routines: HashMap::new(),
        conditions: Vec::new(),
        locals: HashMap::new(),
        labels: HashMap::new(),
    };
    parser.class()?;
    parser.link()?;
    Ok(parser.program)
}

impl Parser {
    /// The token under the cursor.
    pub(super) fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    /// The token after it.
    pub(super) fn peek_second(&self) -> Option<&Token> {
        self.tokens.get(self.at + 1)
    }

    /// Takes the next token.
    pub(super) fn next(&mut self) -> Result<Token, String> {
        let token = self
            .tokens
            .get(self.at)
            .cloned()
            .ok_or("unexpected end of source")?;
        self.at += 1;
        Ok(token)
    }

    /// Whether the next token is this punctuation; consumes it if so.
    pub(super) fn eat(&mut self, punct: &str) -> bool {
        if matches!(self.peek(), Some(Token::Punct(found)) if *found == punct) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    /// Whether the next token is this word; consumes it if so.
    pub(super) fn eat_word(&mut self, word: &str) -> bool {
        if matches!(self.peek(), Some(Token::Word(found)) if found == word) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    /// Requires this punctuation.
    pub(super) fn expect(&mut self, punct: &str) -> Result<(), String> {
        if self.eat(punct) {
            Ok(())
        } else {
            Err(self.unexpected(&format!("`{punct}`")))
        }
    }

    /// Requires this word.
    pub(super) fn expect_word(&mut self, word: &str) -> Result<(), String> {
        if self.eat_word(word) {
            Ok(())
        } else {
            Err(self.unexpected(&format!("`{word}`")))
        }
    }

    /// Requires an identifier.
    pub(super) fn word(&mut self) -> Result<String, String> {
        match self.next()? {
            Token::Word(word) => Ok(word),
            other => Err(format!("expected an identifier, found {other:?}")),
        }
    }

    /// Requires an integer literal, optionally negated.
    pub(super) fn integer(&mut self) -> Result<i32, String> {
        let negative = self.eat("-");
        match self.next()? {
            Token::Number(number) => {
                let value = i32::try_from(number).map_err(|_| format!("{number} overflows"))?;
                Ok(if negative { -value } else { value })
            }
            other => Err(format!("expected a number, found {other:?}")),
        }
    }

    /// Requires a string literal.
    pub(super) fn text(&mut self) -> Result<Vec<u16>, String> {
        match self.next()? {
            Token::Text(text) => Ok(text),
            other => Err(format!("expected a string, found {other:?}")),
        }
    }

    /// A diagnostic for the token under the cursor.
    pub(super) fn unexpected(&self, wanted: &str) -> String {
        format!(
            "{}: expected {wanted} at token {}, found {:?}",
            self.class_name,
            self.at,
            self.peek()
        )
    }

    /// The slot of a routine, allocated on first mention.
    pub(super) fn routine_slot(&mut self, name: &str) -> usize {
        if let Some((slot, _)) = self.routines.get(name) {
            return *slot;
        }
        let slot = self.program.routines.len();
        self.program.routines.push(Routine::default());
        self.routines.insert(name.to_owned(), (slot, false));
        slot
    }

    /// `package …; import …; public class X extends SnowballProgram { … }`.
    fn class(&mut self) -> Result<(), String> {
        while self.eat_word("package") || self.eat_word("import") {
            while !self.eat(";") {
                self.next()?;
            }
        }
        self.expect_word("public")?;
        self.expect_word("class")?;
        self.class_name = self.word()?;
        self.expect_word("extends")?;
        self.expect_word("SnowballProgram")?;
        self.expect("{")?;
        while !self.eat("}") {
            self.member()?;
        }
        if self.at == self.tokens.len() {
            Ok(())
        } else {
            Err(self.unexpected("the end of the source"))
        }
    }

    /// One field or method declaration.
    fn member(&mut self) -> Result<(), String> {
        while self.eat("@") {
            self.word()?;
        }
        while ["public", "private", "protected", "static", "final"]
            .iter()
            .any(|modifier| self.eat_word(modifier))
        {}
        let kind = self.qualified_name()?;
        let name = self.word()?;
        if self.eat("(") {
            return self.method(&kind, &name);
        }
        if self.eat("[") {
            self.expect("]")?;
            self.expect("=")?;
            return match kind.as_str() {
                "Among" => self.among_table(&name),
                "char" => self.grouping(&name),
                _ => Err(format!("{}: an array of {kind}", self.class_name)),
            };
        }
        self.field(&kind, &name)
    }

    /// `a.b.C`.
    fn qualified_name(&mut self) -> Result<String, String> {
        let mut name = self.word()?;
        while self.eat(".") {
            name.push('.');
            name.push_str(&self.word()?);
        }
        Ok(name)
    }

    fn field(&mut self, kind: &str, name: &str) -> Result<(), String> {
        match kind {
            "long" => self.skip_to(";"),
            _ if kind == self.class_name && name == "methodObject" => self.skip_to(";"),
            "int" | "boolean" => {
                self.expect(";")?;
                let slot = self.program.scalar_fields;
                self.program.scalar_fields += 1;
                self.scalars.insert(name.to_owned(), slot);
                Ok(())
            }
            "java.lang.StringBuilder" => {
                self.expect("=")?;
                self.expect_word("new")?;
                if self.qualified_name()? != "java.lang.StringBuilder" {
                    return Err(format!("{}: {name} initialised oddly", self.class_name));
                }
                self.expect("(")?;
                self.expect(")")?;
                self.expect(";")?;
                let slot = self.program.text_fields;
                self.program.text_fields += 1;
                self.texts.insert(name.to_owned(), slot);
                Ok(())
            }
            _ => Err(format!("{}: a field of type {kind}", self.class_name)),
        }
    }

    fn skip_to(&mut self, punct: &str) -> Result<(), String> {
        while !self.eat(punct) {
            self.next()?;
        }
        Ok(())
    }

    /// `{ new Among ( "s", i, r, "m", methodObject ), … };`.
    fn among_table(&mut self, name: &str) -> Result<(), String> {
        self.expect("{")?;
        let mut table = Vec::new();
        loop {
            self.expect_word("new")?;
            self.expect_word("Among")?;
            self.expect("(")?;
            let text = self.text()?;
            self.expect(",")?;
            let substring = self.integer()?;
            self.expect(",")?;
            let result = self.integer()?;
            self.expect(",")?;
            let condition = String::from_utf16(&self.text()?).map_err(|error| error.to_string())?;
            self.expect(",")?;
            self.expect_word("methodObject")?;
            self.expect(")")?;
            table.push(Among {
                text,
                substring,
                result,
                has_condition: !condition.is_empty(),
            });
            if !condition.is_empty() {
                self.conditions.push(condition);
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect("}")?;
        self.expect(";")?;
        self.amongs
            .insert(name.to_owned(), self.program.amongs.len());
        self.program.amongs.push(table);
        Ok(())
    }

    /// `{ 17, 65, … };`.
    fn grouping(&mut self, name: &str) -> Result<(), String> {
        self.expect("{")?;
        let mut bits = Vec::new();
        loop {
            let value = self.integer()?;
            bits.push(u16::try_from(value).map_err(|_| format!("grouping value {value}"))?);
            if !self.eat(",") {
                break;
            }
        }
        self.expect("}")?;
        self.expect(";")?;
        self.groupings
            .insert(name.to_owned(), self.program.groupings.len());
        self.program.groupings.push(bits);
        Ok(())
    }

    /// A method: a routine whose body is parsed, or one of the three the
    /// filter never calls, whose body is skipped.
    fn method(&mut self, kind: &str, name: &str) -> Result<(), String> {
        while !self.eat(")") {
            self.next()?;
        }
        if matches!(name, "copy_from" | "equals" | "hashCode") {
            return self.skip_block();
        }
        if kind != "boolean" || !(name == "stem" || name.starts_with("r_")) {
            return Err(format!("{}: an unexpected method {name}", self.class_name));
        }
        let slot = self.routine_slot(name);
        if self.routines.get(name).is_some_and(|(_, defined)| *defined) {
            return Err(format!("{}: {name} defined twice", self.class_name));
        }
        self.routines.insert(name.to_owned(), (slot, true));
        self.locals.clear();
        self.labels.clear();
        let body = self.block_body()?;
        let routine = &mut self.program.routines[slot];
        routine.body = body;
        routine.locals = self.locals.len();
        if name == "stem" {
            self.program.stem = slot;
        }
        Ok(())
    }

    fn skip_block(&mut self) -> Result<(), String> {
        self.expect("{")?;
        let mut depth = 1;
        while depth > 0 {
            match self.next()? {
                Token::Punct("{") => depth += 1,
                Token::Punct("}") => depth -= 1,
                _ => {}
            }
        }
        Ok(())
    }

    /// Every routine mentioned has a body, `stem` among them, and every
    /// `Among` condition names a routine.
    fn link(&self) -> Result<(), String> {
        if let Some((name, _)) = self.routines.iter().find(|(_, (_, defined))| !defined) {
            return Err(format!(
                "{}: {name} is called but not defined",
                self.class_name
            ));
        }
        if !self.routines.contains_key("stem") {
            return Err(format!("{}: no stem()", self.class_name));
        }
        if let Some(name) = self
            .conditions
            .iter()
            .find(|name| !self.routines.contains_key(name.as_str()))
        {
            return Err(format!("{}: Among names a missing {name}", self.class_name));
        }
        Ok(())
    }
}
