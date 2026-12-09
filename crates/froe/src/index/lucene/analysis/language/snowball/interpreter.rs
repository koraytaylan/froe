//! Runs a parsed [`Program`] on a [`Machine`], with Java's semantics for
//! the statements the generator emits: labelled `do … while (false)` and
//! `while (true)` blocks left by `break label` and re-entered by
//! `continue label`, `switch` with fall-through, `int` arithmetic that
//! wraps, and `||` / `&&` that short-circuit.

use super::ast::{Expression, Operator, Place, Primitive, Program, Register, Statement, Text};
use super::machine::{Fault, Machine};

/// How a statement finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    /// It ran to its end.
    Normal,
    /// `break`, with its label if it has one.
    Break(Option<usize>),
    /// `continue label`.
    Continue(usize),
    /// `return value`.
    Return(i32),
}

/// One program running on one machine.
pub(super) struct Run<'a> {
    program: &'a Program,
    machine: &'a mut Machine,
}

impl<'a> Run<'a> {
    /// Binds a program to the machine it runs on.
    pub(super) fn new(program: &'a Program, machine: &'a mut Machine) -> Self {
        Self { program, machine }
    }

    /// `stem()`.
    pub(super) fn stem(&mut self) -> Result<bool, Fault> {
        Ok(self.call(self.program.stem)? != 0)
    }

    fn call(&mut self, routine: usize) -> Result<i32, Fault> {
        let routine = &self.program.routines[routine];
        let mut locals = vec![0; routine.locals];
        for statement in &routine.body {
            if let Flow::Return(value) = self.execute(statement, &mut locals)? {
                return Ok(value);
            }
        }
        // `javac` proves a boolean method returns; reaching here would
        // mean the parse lost a statement.
        Err(Fault::Bounds)
    }

    fn execute(&mut self, statement: &Statement, locals: &mut [i32]) -> Result<Flow, Fault> {
        match statement {
            Statement::Block(body) => self.sequence(body, locals),
            Statement::Once { label, body } => Ok(match self.execute(body, locals)? {
                Flow::Break(None) => Flow::Normal,
                Flow::Break(Some(found)) | Flow::Continue(found) if found == *label => Flow::Normal,
                other => other,
            }),
            Statement::Forever { label, body } => self.forever(*label, body, locals),
            Statement::If {
                condition,
                then,
                otherwise,
            } => {
                if self.evaluate(condition, locals)? != 0 {
                    self.execute(then, locals)
                } else if let Some(otherwise) = otherwise {
                    self.execute(otherwise, locals)
                } else {
                    Ok(Flow::Normal)
                }
            }
            Statement::Switch {
                selector,
                cases,
                body,
            } => self.switch(selector, cases, body, locals),
            Statement::Break(label) => Ok(Flow::Break(*label)),
            Statement::Continue(label) => Ok(Flow::Continue(*label)),
            Statement::Return(value) => Ok(Flow::Return(self.evaluate(value, locals)?)),
            Statement::Assign(place, value) => {
                let value = self.evaluate(value, locals)?;
                self.store(*place, value, locals);
                Ok(Flow::Normal)
            }
            Statement::CopyOut { field, whole } => {
                self.machine.texts[*field] = self.machine.copy_out(*whole)?;
                Ok(Flow::Normal)
            }
            Statement::Evaluate(call) => self.evaluate(call, locals).map(|_| Flow::Normal),
        }
    }

    fn sequence(&mut self, body: &[Statement], locals: &mut [i32]) -> Result<Flow, Fault> {
        for statement in body {
            let flow = self.execute(statement, locals)?;
            if flow != Flow::Normal {
                return Ok(flow);
            }
        }
        Ok(Flow::Normal)
    }

    fn forever(
        &mut self,
        label: usize,
        body: &Statement,
        locals: &mut [i32],
    ) -> Result<Flow, Fault> {
        loop {
            match self.execute(body, locals)? {
                Flow::Normal => {}
                Flow::Continue(found) if found == label => {}
                Flow::Break(None) => return Ok(Flow::Normal),
                Flow::Break(Some(found)) if found == label => return Ok(Flow::Normal),
                other => return Ok(other),
            }
        }
    }

    /// Jumps to the matching case and runs from there to the end or to an
    /// unlabelled `break`; no matching case runs nothing.
    fn switch(
        &mut self,
        selector: &Expression,
        cases: &[(i32, usize)],
        body: &[Statement],
        locals: &mut [i32],
    ) -> Result<Flow, Fault> {
        let value = self.evaluate(selector, locals)?;
        let Some(&(_, start)) = cases.iter().find(|(case, _)| *case == value) else {
            return Ok(Flow::Normal);
        };
        Ok(match self.sequence(&body[start..], locals)? {
            Flow::Break(None) => Flow::Normal,
            other => other,
        })
    }

    fn evaluate(&mut self, expression: &Expression, locals: &mut [i32]) -> Result<i32, Fault> {
        Ok(match expression {
            Expression::Constant(value) => *value,
            Expression::Read(place) => self.load(*place, locals),
            Expression::Not(inner) => i32::from(self.evaluate(inner, locals)? == 0),
            Expression::Negate(inner) => self.evaluate(inner, locals)?.wrapping_neg(),
            Expression::Binary(operator, left, right) => {
                self.binary(*operator, left, right, locals)?
            }
            Expression::Call(routine) => self.call(*routine)?,
            Expression::Primitive(primitive) => self.primitive(primitive, locals)?,
        })
    }

    fn binary(
        &mut self,
        operator: Operator,
        left: &Expression,
        right: &Expression,
        locals: &mut [i32],
    ) -> Result<i32, Fault> {
        let left = self.evaluate(left, locals)?;
        match operator {
            Operator::Or if left != 0 => return Ok(1),
            Operator::And if left == 0 => return Ok(0),
            _ => {}
        }
        let right = self.evaluate(right, locals)?;
        Ok(match operator {
            Operator::Add => left.wrapping_add(right),
            Operator::Subtract => left.wrapping_sub(right),
            Operator::Equal => i32::from(left == right),
            Operator::NotEqual => i32::from(left != right),
            Operator::Less => i32::from(left < right),
            Operator::LessOrEqual => i32::from(left <= right),
            Operator::Greater => i32::from(left > right),
            Operator::GreaterOrEqual => i32::from(left >= right),
            Operator::Or | Operator::And => i32::from(right != 0),
        })
    }

    fn primitive(&mut self, primitive: &Primitive, locals: &mut [i32]) -> Result<i32, Fault> {
        let program = self.program;
        Ok(match primitive {
            Primitive::Equals(direction, text) => {
                let text = self.text(text);
                i32::from(self.machine.equals(*direction, &text)?)
            }
            Primitive::Grouping {
                direction,
                inside,
                grouping,
                min,
                max,
            } => i32::from(self.machine.grouping(
                *direction,
                *inside,
                &program.groupings[*grouping],
                *min,
                *max,
            )?),
            Primitive::FindAmong(direction, table) => self
                .machine
                .find_among(*direction, &program.amongs[*table])?,
            Primitive::SliceFrom(text) => {
                let text = self.text(text);
                self.machine.slice_from(&text)?;
                0
            }
            Primitive::SliceDelete => {
                self.machine.slice_from(&[])?;
                0
            }
            Primitive::Insert(from, to, text) => {
                let from = self.evaluate(from, locals)?;
                let to = self.evaluate(to, locals)?;
                let text = self.text(text);
                self.machine.insert(from, to, &text)?;
                0
            }
        })
    }

    /// The units of a text argument, copied: an `S_` field may be the
    /// very buffer a primitive is about to change in Java only by
    /// reference, never in content.
    fn text(&self, text: &Text) -> Vec<u16> {
        match text {
            Text::Literal(units) => units.clone(),
            Text::Field(field) => self.machine.texts[*field].clone(),
        }
    }

    fn load(&self, place: Place, locals: &[i32]) -> i32 {
        match place {
            Place::Local(slot) => locals[slot],
            Place::Field(slot) => self.machine.scalars[slot],
            Place::Register(register) => match register {
                Register::Cursor => self.machine.cursor,
                Register::Limit => self.machine.limit,
                Register::LimitBackward => self.machine.limit_backward,
                Register::Bra => self.machine.bra,
                Register::Ket => self.machine.ket,
            },
        }
    }

    fn store(&mut self, place: Place, value: i32, locals: &mut [i32]) {
        match place {
            Place::Local(slot) => locals[slot] = value,
            Place::Field(slot) => self.machine.scalars[slot] = value,
            Place::Register(register) => match register {
                Register::Cursor => self.machine.cursor = value,
                Register::Limit => self.machine.limit = value,
                Register::LimitBackward => self.machine.limit_backward = value,
                Register::Bra => self.machine.bra = value,
                Register::Ket => self.machine.ket = value,
            },
        }
    }
}
