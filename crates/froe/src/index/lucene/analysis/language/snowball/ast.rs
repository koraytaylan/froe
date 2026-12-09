//! A parsed stemmer: its tables, its fields and its routines.
//!
//! Exactly the constructs the Snowball-to-Java compiler of Lucene 4.7.2
//! emits, with every name resolved to a slot. Integers and booleans are
//! both `i32` here — Java keeps them apart, but a program the compiler
//! accepted never mixes them.

/// A whole stemmer class.
#[derive(Debug, Default)]
pub(super) struct Program {
    /// The `a_N` tables, in slot order.
    pub(super) amongs: Vec<Vec<Among>>,
    /// The `g_N` groupings: bit sets over `min..=max`.
    pub(super) groupings: Vec<Vec<u16>>,
    /// How many `I_` and `B_` fields the class declares.
    pub(super) scalar_fields: usize,
    /// How many `S_` (`StringBuilder`) fields it declares.
    pub(super) text_fields: usize,
    /// The routines, `stem` among them.
    pub(super) routines: Vec<Routine>,
    /// The slot of `stem()`.
    pub(super) stem: usize,
}

/// One entry of an `a_N` table: `new Among(s, substring_i, result,
/// methodname, methodObject)`.
#[derive(Debug)]
pub(super) struct Among {
    /// The string to match.
    pub(super) text: Vec<u16>,
    /// The entry to fall back to, or `-1`.
    pub(super) substring: i32,
    /// What `find_among` returns on a match.
    pub(super) result: i32,
    /// Whether the entry names a condition routine. Lucene's `Among`
    /// invokes it reflectively, and the private routine refuses that
    /// call — so a named condition always fails.
    pub(super) has_condition: bool,
}

/// One method of the class.
#[derive(Debug, Default)]
pub(super) struct Routine {
    /// How many local variable slots its body uses.
    pub(super) locals: usize,
    /// Its body.
    pub(super) body: Vec<Statement>,
}

/// A statement.
#[derive(Debug)]
pub(super) enum Statement {
    /// `{ … }`.
    Block(Vec<Statement>),
    /// `label: do { … } while (false);`.
    Once { label: usize, body: Box<Statement> },
    /// `label: while (true) …`.
    Forever { label: usize, body: Box<Statement> },
    /// `if (…) … else …`.
    If {
        condition: Expression,
        then: Box<Statement>,
        otherwise: Option<Box<Statement>>,
    },
    /// `switch (…) { case N: … }`, with Java's fall-through: the
    /// statements are flat and each case names where it starts.
    Switch {
        selector: Expression,
        cases: Vec<(i32, usize)>,
        body: Vec<Statement>,
    },
    /// `break;` or `break label;`.
    Break(Option<usize>),
    /// `continue label;`.
    Continue(usize),
    /// `return …;`.
    Return(Expression),
    /// `target = …;`, `target++;`, `target--;` — the last two as an
    /// assignment of `target ± 1`.
    Assign(Place, Expression),
    /// `S_x = slice_to(S_x);` — or with `assign_to`, the whole buffer.
    CopyOut { field: usize, whole: bool },
    /// A call evaluated for its effect.
    Evaluate(Expression),
}

/// Something a statement may assign.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// A local variable slot.
    Local(usize),
    /// An `I_` or `B_` field slot.
    Field(usize),
    /// One of `SnowballProgram`'s own registers.
    Register(Register),
}

/// `SnowballProgram`'s protected state that generated code touches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Register {
    /// `cursor`.
    Cursor,
    /// `limit` — read only: the generator never assigns it.
    Limit,
    /// `limit_backward`.
    LimitBackward,
    /// `bra`.
    Bra,
    /// `ket`.
    Ket,
}

/// An expression.
#[derive(Debug)]
pub(super) enum Expression {
    /// An integer or boolean literal.
    Constant(i32),
    /// A variable.
    Read(Place),
    /// `!e`.
    Not(Box<Expression>),
    /// `-e`.
    Negate(Box<Expression>),
    /// A binary operation.
    Binary(Operator, Box<Expression>, Box<Expression>),
    /// A call of another routine of the class.
    Call(usize),
    /// A call of a `SnowballProgram` primitive.
    Primitive(Primitive),
}

/// The binary operators the generator uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Operator {
    /// `+`.
    Add,
    /// `-`.
    Subtract,
    /// `==`.
    Equal,
    /// `!=`.
    NotEqual,
    /// `<`.
    Less,
    /// `<=`.
    LessOrEqual,
    /// `>`.
    Greater,
    /// `>=`.
    GreaterOrEqual,
    /// `||`, short-circuiting.
    Or,
    /// `&&`, short-circuiting.
    And,
}

/// Direction of a primitive: forwards from `cursor` to `limit`, or
/// backwards from `cursor` to `limit_backward`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Direction {
    /// The plain form.
    Forward,
    /// The `_b` form.
    Backward,
}

/// Text a primitive inserts or compares.
#[derive(Debug)]
pub(super) enum Text {
    /// A string literal.
    Literal(Vec<u16>),
    /// An `S_` field.
    Field(usize),
}

/// A `SnowballProgram` primitive with its resolved arguments.
#[derive(Debug)]
pub(super) enum Primitive {
    /// `eq_s`, `eq_s_b`, `eq_v`, `eq_v_b`.
    Equals(Direction, Text),
    /// `in_grouping`, `out_grouping` and their `_b` forms.
    Grouping {
        direction: Direction,
        inside: bool,
        grouping: usize,
        min: i32,
        max: i32,
    },
    /// `find_among`, `find_among_b`.
    FindAmong(Direction, usize),
    /// `slice_from`.
    SliceFrom(Text),
    /// `slice_del`.
    SliceDelete,
    /// `insert(c_bra, c_ket, s)`.
    Insert(Box<Expression>, Box<Expression>, Text),
}
