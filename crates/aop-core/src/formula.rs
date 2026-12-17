//! Custom field formulas, in the language Microsoft Project uses.
//!
//! Project's formula language is a slice of Visual Basic for Applications:
//! VBA's operators and precedence, VBA's functions with VBA's quirks (banker's
//! rounding in `Round`, both halves of `IIf` always evaluated, `Trim` touching
//! only spaces), plus a handful of Project functions that do date arithmetic
//! in working time. Fields are read with `[Field Name]`, by their own name or
//! by the name a custom field was given.
//!
//! The types follow Project's rules for what a field reads as inside a
//! formula:
//!
//! * durations, work and slack are numbers of minutes, so `[Duration] / 480`
//!   is days on the standard calendar
//! * costs and percentages are plain numbers
//! * dates are dates, and a date that is not set reads as `NA`, which compares
//!   greater than any real date, the way Project's own 4294967295 does
//! * flags are true or false
//!
//! Anything that goes wrong while working a value out, a division by zero, a
//! square root of a negative, text where a number is needed, shows as
//! `#ERROR` in the cell, as it does in Project. A formula that does not parse
//! is refused when it is defined, which is also what Project does.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::fmt;

use chrono::{Datelike, Duration, Months, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

use crate::calendar::WorkCalendar;
use crate::custom::{CustomKind, Indicator, IndicatorRow, Rollup, Slot};
use crate::duration::{format_duration, parse_duration, DurationUnit};
use crate::fields::Field;
use crate::model::Project;

/// What a cell shows when its formula fails, Project's own wording.
pub const ERROR_TEXT: &str = "#ERROR";

/// How deep one formula field may read another before it is taken to be
/// reading itself. Project refuses circular references when they are typed;
/// this catches the ones that only appear once two fields refer to each other.
const MAX_DEPTH: u8 = 16;

/// The date format used when a value is compared rather than shown, chosen so
/// that it sorts and reads back without ambiguity.
const CANONICAL_DATE: &str = "%Y-%m-%d %H:%M";

// ---- values ----------------------------------------------------------------

/// A value inside a formula.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Number(f64),
    Text(String),
    Date(NaiveDateTime),
    /// A date field with nothing in it: Project's `NA`.
    NotAvailable,
    Bool(bool),
    /// VBA's Null: what `Switch` gives when no case matches.
    Null,
}

/// Why a formula was refused or could not be worked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormulaError {
    pub message: String,
}

impl FormulaError {
    fn new(message: impl Into<String>) -> Self {
        FormulaError { message: message.into() }
    }
}

impl fmt::Display for FormulaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FormulaError {}

type Outcome = Result<Value, FormulaError>;

/// The day VBA counts dates from: serial 0 is 30 December 1899.
fn epoch() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(1899, 12, 30).expect("valid date").and_time(NaiveTime::MIN)
}

fn to_serial(at: NaiveDateTime) -> f64 {
    (at - epoch()).num_seconds() as f64 / 86_400.0
}

fn from_serial(serial: f64) -> Result<NaiveDateTime, FormulaError> {
    // VBA's dates run from year 100 to 9999; anything outside is an overflow.
    if !serial.is_finite() || !(-657_434.0..=2_958_466.0).contains(&serial) {
        return Err(FormulaError::new("date out of range"));
    }
    Ok(epoch() + Duration::milliseconds((serial * 86_400_000.0).round() as i64))
}

/// Project's numeric value for `NA`, the largest unsigned 32 bit number. It is
/// why `[Deadline] > [Finish]` is true for a task with no deadline.
const NA_SERIAL: f64 = 4_294_967_295.0;

/// Read a date out of text in the forms people and this application write.
pub(crate) fn parse_date_text(text: &str) -> Option<NaiveDateTime> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    const WITH_TIME: [&str; 7] = [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M:%S",
        "%m/%d/%Y %I:%M:%S %p",
        "%m/%d/%Y %I:%M %p",
        "%m/%d/%Y %H:%M:%S",
        "%m/%d/%Y %H:%M",
    ];
    const DATE_ONLY: [&str; 5] = ["%Y-%m-%d", "%m/%d/%Y", "%d %B %Y", "%B %d, %Y", "%d-%b-%Y"];
    WITH_TIME
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(text, format).ok())
        .or_else(|| {
            DATE_ONLY
                .iter()
                .find_map(|format| NaiveDate::parse_from_str(text, format).ok())
                .map(|date| date.and_time(NaiveTime::MIN))
        })
}

/// A number written the way VBA's `CStr` writes it: no trailing zeros, and
/// rounded to the fifteen significant digits a double can promise, so
/// 0.1 + 0.2 reads as 0.3.
fn number_text(n: f64) -> String {
    if n == 0.0 {
        return "0".into();
    }
    if n.fract() == 0.0 && n.abs() < 1e15 {
        return format!("{n:.0}");
    }
    let magnitude = n.abs().log10().floor() as i32 + 1;
    let decimals = (15 - magnitude).clamp(0, 15) as usize;
    let text = format!("{n:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

/// A date written the way VBA writes one with US settings: the time only
/// when there is one.
fn date_text(at: NaiveDateTime) -> String {
    let date = format!("{}/{}/{}", at.month(), at.day(), at.year());
    if at.time() == NaiveTime::MIN {
        date
    } else {
        format!("{date} {}", at.format("%-I:%M:%S %p"))
    }
}

impl Value {
    /// The value as text. Flags read as Yes and No, the words Project shows
    /// for them everywhere else.
    pub fn to_text(&self) -> Result<String, FormulaError> {
        Ok(match self {
            Value::Number(n) => number_text(*n),
            Value::Text(text) => text.clone(),
            Value::Date(at) => date_text(*at),
            Value::NotAvailable => "NA".into(),
            Value::Bool(flag) => if *flag { "Yes" } else { "No" }.into(),
            Value::Null => return Err(FormulaError::new("invalid use of Null")),
        })
    }

    /// The value as a number, following VBA's coercions: true is -1, a date
    /// is its serial, text must read as a number.
    pub fn to_number(&self) -> Result<f64, FormulaError> {
        match self {
            Value::Number(n) => Ok(*n),
            Value::Bool(flag) => Ok(if *flag { -1.0 } else { 0.0 }),
            Value::Date(at) => Ok(to_serial(*at)),
            Value::NotAvailable => Ok(NA_SERIAL),
            Value::Text(text) => text
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| FormulaError::new(format!("type mismatch: \"{text}\" is not a number"))),
            Value::Null => Err(FormulaError::new("invalid use of Null")),
        }
    }

    fn to_date(&self) -> Result<NaiveDateTime, FormulaError> {
        match self {
            Value::Date(at) => Ok(*at),
            Value::Number(n) => from_serial(*n),
            Value::Text(text) => {
                parse_date_text(text).ok_or_else(|| FormulaError::new(format!("\"{text}\" is not a date")))
            }
            _ => Err(FormulaError::new("type mismatch: not a date")),
        }
    }

    fn to_bool(&self) -> Result<bool, FormulaError> {
        match self {
            Value::Bool(flag) => Ok(*flag),
            Value::Text(text) if text.trim().eq_ignore_ascii_case("true") => Ok(true),
            Value::Text(text) if text.trim().eq_ignore_ascii_case("false") => Ok(false),
            other => Ok(other.to_number()? != 0.0),
        }
    }
}

fn number(n: f64) -> Outcome {
    if n.is_finite() {
        Ok(Value::Number(n))
    } else {
        Err(FormulaError::new("overflow"))
    }
}

/// VBA's integer conversion for operators like `Mod` and `\`: banker's
/// rounding to a whole number.
fn whole(value: &Value) -> Result<i64, FormulaError> {
    let n = value.to_number()?.round_ties_even();
    if n.abs() > 9.0e18 {
        return Err(FormulaError::new("overflow"));
    }
    Ok(n as i64)
}

// ---- lexing ----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Text(String),
    Date(NaiveDateTime),
    Word(String),
    Field(String),
    Open,
    Close,
    Comma,
    Op(&'static str),
}

fn lex(source: &str) -> Result<Vec<Token>, FormulaError> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    let take_until = |from: usize, end: char, what: &str| -> Result<(String, usize), FormulaError> {
        let close = chars[from..]
            .iter()
            .position(|&c| c == end)
            .ok_or_else(|| FormulaError::new(format!("{what} is not closed")))?;
        Ok((chars[from..from + close].iter().collect(), from + close + 1))
    };
    while i < chars.len() {
        let c = chars[i];
        match c {
            c if c.is_whitespace() => i += 1,
            '(' => {
                tokens.push(Token::Open);
                i += 1;
            }
            ')' => {
                tokens.push(Token::Close);
                i += 1;
            }
            ',' => {
                tokens.push(Token::Comma);
                i += 1;
            }
            '[' => {
                let (name, next) = take_until(i + 1, ']', "a field name")?;
                tokens.push(Token::Field(name.trim().to_string()));
                i = next;
            }
            '#' => {
                let (text, next) = take_until(i + 1, '#', "a date")?;
                let at = parse_date_text(&text)
                    .ok_or_else(|| FormulaError::new(format!("#{text}# is not a date")))?;
                tokens.push(Token::Date(at));
                i = next;
            }
            '"' => {
                // A doubled quote inside a string is one quote, as in VBA.
                let mut text = String::new();
                i += 1;
                loop {
                    match chars.get(i) {
                        None => return Err(FormulaError::new("a string is not closed")),
                        Some('"') if chars.get(i + 1) == Some(&'"') => {
                            text.push('"');
                            i += 2;
                        }
                        Some('"') => {
                            i += 1;
                            break;
                        }
                        Some(&other) => {
                            text.push(other);
                            i += 1;
                        }
                    }
                }
                tokens.push(Token::Text(text));
            }
            c if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit)) => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                    i += 1;
                }
                if i < chars.len() && matches!(chars[i], 'e' | 'E') {
                    let mut j = i + 1;
                    if j < chars.len() && matches!(chars[j], '+' | '-') {
                        j += 1;
                    }
                    if j < chars.len() && chars[j].is_ascii_digit() {
                        i = j;
                        while i < chars.len() && chars[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                }
                let text: String = chars[start..i].iter().collect();
                let n = text
                    .parse::<f64>()
                    .map_err(|_| FormulaError::new(format!("{text} is not a number")))?;
                tokens.push(Token::Number(n));
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                tokens.push(Token::Word(chars[start..i].iter().collect()));
            }
            _ => {
                let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
                let op = match two.as_str() {
                    "<>" => Some("<>"),
                    "<=" => Some("<="),
                    ">=" => Some(">="),
                    _ => None,
                };
                if let Some(op) = op {
                    tokens.push(Token::Op(op));
                    i += 2;
                    continue;
                }
                let op = match c {
                    '+' => "+",
                    '-' => "-",
                    '*' => "*",
                    '/' => "/",
                    '\\' => "\\",
                    '^' => "^",
                    '&' => "&",
                    '=' => "=",
                    '<' => "<",
                    '>' => ">",
                    other => return Err(FormulaError::new(format!("'{other}' is not allowed here"))),
                };
                tokens.push(Token::Op(op));
                i += 1;
            }
        }
    }
    Ok(tokens)
}

// ---- parsing ---------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Pow,
    Mul,
    Div,
    IntDiv,
    Mod,
    Add,
    Sub,
    Concat,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    And,
    Or,
    Xor,
}

/// Every function the language has. The names are matched without regard to
/// case, as VBA does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Func {
    IIf,
    Switch,
    Choose,
    IsNull,
    Abs,
    Int,
    Fix,
    Round,
    Sqr,
    Sgn,
    Exp,
    Log,
    Min,
    Max,
    Len,
    Left,
    Right,
    Mid,
    InStr,
    LCase,
    UCase,
    Trim,
    LTrim,
    RTrim,
    Replace,
    StrConv,
    Format,
    CStr,
    CDbl,
    CInt,
    CDate,
    CBool,
    Val,
    Date,
    Now,
    Year,
    Month,
    Day,
    Weekday,
    Hour,
    Minute,
    DateAdd,
    DateDiff,
    DatePart,
    DateValue,
    ProjDateAdd,
    ProjDateSub,
    ProjDateDiff,
    ProjDurConv,
    ProjDurValue,
    ProjDateValue,
}

const MANY: usize = usize::MAX;

/// Name, function, fewest and most arguments.
const FUNCTIONS: &[(&str, Func, usize, usize)] = &[
    ("IIf", Func::IIf, 3, 3),
    ("Switch", Func::Switch, 2, MANY),
    ("Choose", Func::Choose, 2, MANY),
    ("IsNull", Func::IsNull, 1, 1),
    ("Abs", Func::Abs, 1, 1),
    ("Int", Func::Int, 1, 1),
    ("Fix", Func::Fix, 1, 1),
    ("Round", Func::Round, 1, 2),
    ("Sqr", Func::Sqr, 1, 1),
    ("Sgn", Func::Sgn, 1, 1),
    ("Exp", Func::Exp, 1, 1),
    ("Log", Func::Log, 1, 1),
    ("Min", Func::Min, 1, MANY),
    ("Max", Func::Max, 1, MANY),
    ("Len", Func::Len, 1, 1),
    ("Left", Func::Left, 2, 2),
    ("Right", Func::Right, 2, 2),
    ("Mid", Func::Mid, 2, 3),
    ("InStr", Func::InStr, 2, 4),
    ("LCase", Func::LCase, 1, 1),
    ("UCase", Func::UCase, 1, 1),
    ("Trim", Func::Trim, 1, 1),
    ("LTrim", Func::LTrim, 1, 1),
    ("RTrim", Func::RTrim, 1, 1),
    ("Replace", Func::Replace, 3, 6),
    ("StrConv", Func::StrConv, 2, 2),
    ("Format", Func::Format, 1, 2),
    ("CStr", Func::CStr, 1, 1),
    ("CDbl", Func::CDbl, 1, 1),
    ("CInt", Func::CInt, 1, 1),
    ("CDate", Func::CDate, 1, 1),
    ("CBool", Func::CBool, 1, 1),
    ("Val", Func::Val, 1, 1),
    ("Date", Func::Date, 0, 0),
    ("Now", Func::Now, 0, 0),
    ("Year", Func::Year, 1, 1),
    ("Month", Func::Month, 1, 1),
    ("Day", Func::Day, 1, 1),
    ("Weekday", Func::Weekday, 1, 2),
    ("Hour", Func::Hour, 1, 1),
    ("Minute", Func::Minute, 1, 1),
    ("DateAdd", Func::DateAdd, 3, 3),
    ("DateDiff", Func::DateDiff, 3, 4),
    ("DatePart", Func::DatePart, 2, 3),
    ("DateValue", Func::DateValue, 1, 1),
    ("ProjDateAdd", Func::ProjDateAdd, 2, 3),
    ("ProjDateSub", Func::ProjDateSub, 2, 3),
    ("ProjDateDiff", Func::ProjDateDiff, 2, 3),
    ("ProjDurConv", Func::ProjDurConv, 2, 2),
    ("ProjDurValue", Func::ProjDurValue, 1, 1),
    ("ProjDateValue", Func::ProjDateValue, 1, 1),
];

/// Named constants: VBA's and the duration units Project's functions take.
/// The unit numbers are Project's own `PjFormatUnit` values.
const CONSTANTS: &[(&str, f64)] = &[
    ("pjMinutes", 3.0),
    ("pjHours", 5.0),
    ("pjDays", 7.0),
    ("pjWeeks", 9.0),
    ("pjMonths", 11.0),
    ("vbUpperCase", 1.0),
    ("vbLowerCase", 2.0),
    ("vbProperCase", 3.0),
    ("vbBinaryCompare", 0.0),
    ("vbTextCompare", 1.0),
    ("vbSunday", 1.0),
    ("vbMonday", 2.0),
];

#[derive(Debug, Clone, PartialEq)]
enum Expr {
    Value(Value),
    Field(String),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Binary(Op, Box<Expr>, Box<Expr>),
    Call(Func, Vec<Expr>),
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.at).cloned();
        self.at += 1;
        token
    }

    fn word_is(&self, keyword: &str) -> bool {
        matches!(self.peek(), Some(Token::Word(word)) if word.eq_ignore_ascii_case(keyword))
    }

    fn op_is(&self, op: &str) -> bool {
        matches!(self.peek(), Some(Token::Op(found)) if *found == op)
    }

    /// One level of left-associative binary operators. `ops` pairs the token
    /// that introduces each with the operator it means.
    fn binary(
        &mut self,
        ops: &[(&str, Op)],
        operand: fn(&mut Parser) -> Result<Expr, FormulaError>,
    ) -> Result<Expr, FormulaError> {
        let mut left = operand(self)?;
        'more: loop {
            for (token, op) in ops {
                let found = if token.chars().all(char::is_alphabetic) {
                    self.word_is(token)
                } else {
                    self.op_is(token)
                };
                if found {
                    self.at += 1;
                    let right = operand(self)?;
                    left = Expr::Binary(*op, Box::new(left), Box::new(right));
                    continue 'more;
                }
            }
            return Ok(left);
        }
    }

    // VBA's precedence, loosest first: Xor, Or, And, Not, comparison, &,
    // + and -, Mod, \, * and /, unary minus, ^. Unary minus binding looser
    // than ^ is why -2^2 is -4.
    fn xor(&mut self) -> Result<Expr, FormulaError> {
        self.binary(&[("Xor", Op::Xor)], Parser::or)
    }

    fn or(&mut self) -> Result<Expr, FormulaError> {
        self.binary(&[("Or", Op::Or)], Parser::and)
    }

    fn and(&mut self) -> Result<Expr, FormulaError> {
        self.binary(&[("And", Op::And)], Parser::not)
    }

    fn not(&mut self) -> Result<Expr, FormulaError> {
        if self.word_is("Not") {
            self.at += 1;
            return Ok(Expr::Not(Box::new(self.not()?)));
        }
        self.comparison()
    }

    fn comparison(&mut self) -> Result<Expr, FormulaError> {
        self.binary(
            &[
                ("=", Op::Eq),
                ("<>", Op::Ne),
                ("<=", Op::Le),
                (">=", Op::Ge),
                ("<", Op::Lt),
                (">", Op::Gt),
            ],
            Parser::concat,
        )
    }

    fn concat(&mut self) -> Result<Expr, FormulaError> {
        self.binary(&[("&", Op::Concat)], Parser::additive)
    }

    fn additive(&mut self) -> Result<Expr, FormulaError> {
        self.binary(&[("+", Op::Add), ("-", Op::Sub)], Parser::modulo)
    }

    fn modulo(&mut self) -> Result<Expr, FormulaError> {
        self.binary(&[("Mod", Op::Mod)], Parser::integer_division)
    }

    fn integer_division(&mut self) -> Result<Expr, FormulaError> {
        self.binary(&[("\\", Op::IntDiv)], Parser::multiplicative)
    }

    fn multiplicative(&mut self) -> Result<Expr, FormulaError> {
        self.binary(&[("*", Op::Mul), ("/", Op::Div)], Parser::unary)
    }

    fn unary(&mut self) -> Result<Expr, FormulaError> {
        if self.op_is("-") {
            self.at += 1;
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        if self.op_is("+") {
            self.at += 1;
            return self.unary();
        }
        self.power()
    }

    fn power(&mut self) -> Result<Expr, FormulaError> {
        let mut left = self.primary()?;
        while self.op_is("^") {
            self.at += 1;
            // An exponent may carry its own sign: 2^-1 is a half.
            let right = self.exponent()?;
            left = Expr::Binary(Op::Pow, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn exponent(&mut self) -> Result<Expr, FormulaError> {
        if self.op_is("-") {
            self.at += 1;
            return Ok(Expr::Neg(Box::new(self.exponent()?)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Expr, FormulaError> {
        match self.next() {
            Some(Token::Number(n)) => Ok(Expr::Value(Value::Number(n))),
            Some(Token::Text(text)) => Ok(Expr::Value(Value::Text(text))),
            Some(Token::Date(at)) => Ok(Expr::Value(Value::Date(at))),
            Some(Token::Field(name)) => Ok(Expr::Field(name)),
            Some(Token::Open) => {
                let inner = self.xor()?;
                match self.next() {
                    Some(Token::Close) => Ok(inner),
                    _ => Err(FormulaError::new("a bracket is not closed")),
                }
            }
            Some(Token::Word(word)) => self.word(&word),
            Some(other) => Err(FormulaError::new(format!("unexpected {other:?}"))),
            None => Err(FormulaError::new("the formula ends too soon")),
        }
    }

    fn word(&mut self, word: &str) -> Result<Expr, FormulaError> {
        if word.eq_ignore_ascii_case("True") {
            return Ok(Expr::Value(Value::Bool(true)));
        }
        if word.eq_ignore_ascii_case("False") {
            return Ok(Expr::Value(Value::Bool(false)));
        }
        if word.eq_ignore_ascii_case("Null") {
            return Ok(Expr::Value(Value::Null));
        }
        if let Some((_, value)) = CONSTANTS.iter().find(|(name, _)| name.eq_ignore_ascii_case(word)) {
            return Ok(Expr::Value(Value::Number(*value)));
        }
        let Some(&(name, func, fewest, most)) =
            FUNCTIONS.iter().find(|(name, ..)| name.eq_ignore_ascii_case(word))
        else {
            return Err(FormulaError::new(format!("{word} is not a function Project knows")));
        };
        let mut args = Vec::new();
        if matches!(self.peek(), Some(Token::Open)) {
            self.at += 1;
            if matches!(self.peek(), Some(Token::Close)) {
                self.at += 1;
            } else {
                loop {
                    args.push(self.xor()?);
                    match self.next() {
                        Some(Token::Comma) => continue,
                        Some(Token::Close) => break,
                        _ => return Err(FormulaError::new(format!("{name} is missing a closing bracket"))),
                    }
                }
            }
        }
        if args.len() < fewest || args.len() > most {
            return Err(FormulaError::new(format!("{name} does not take {} arguments", args.len())));
        }
        if func == Func::Switch && args.len() % 2 != 0 {
            return Err(FormulaError::new("Switch takes pairs of a test and a value"));
        }
        Ok(Expr::Call(func, args))
    }
}

/// A formula that has been read and checked, ready to be worked out for any
/// row.
#[derive(Debug, Clone, PartialEq)]
pub struct Formula {
    root: Expr,
}

impl Formula {
    /// Read a formula. Anything that is not a well formed formula is refused
    /// here, as Project refuses it in the Formula dialog.
    pub fn parse(text: &str) -> Result<Formula, FormulaError> {
        let tokens = lex(text)?;
        if tokens.is_empty() {
            return Err(FormulaError::new("the formula is empty"));
        }
        let mut parser = Parser { tokens, at: 0 };
        let root = parser.xor()?;
        if parser.at < parser.tokens.len() {
            return Err(FormulaError::new("there is more after the end of the formula"));
        }
        Ok(Formula { root })
    }

    /// Every field the formula reads, in the order it reads them.
    pub fn fields(&self) -> Vec<&str> {
        fn walk<'a>(expr: &'a Expr, out: &mut Vec<&'a str>) {
            match expr {
                Expr::Value(_) => {}
                Expr::Field(name) => out.push(name),
                Expr::Neg(inner) | Expr::Not(inner) => walk(inner, out),
                Expr::Binary(_, left, right) => {
                    walk(left, out);
                    walk(right, out);
                }
                Expr::Call(_, args) => args.iter().for_each(|arg| walk(arg, out)),
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }

    /// Work the formula out for one row.
    pub fn evaluate(&self, context: &Context) -> Outcome {
        context.eval(&self.root)
    }
}

/// Check a formula the way Project's Formula dialog does before accepting it:
/// it must parse, and every field it names must be one a task has.
pub fn validate(project: &Project, text: &str) -> Result<Formula, FormulaError> {
    let formula = Formula::parse(text)?;
    if let Some(unknown) = formula.fields().into_iter().find(|name| !task_field_exists(project, name)) {
        return Err(FormulaError::new(format!("[{unknown}] is not a field")));
    }
    Ok(formula)
}

// ---- evaluation ------------------------------------------------------------

/// Which row a formula is being worked out for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Task(usize),
    Resource(usize),
}

/// Everything a formula can see: the plan and the row it is on.
pub struct Context<'a> {
    project: &'a Project,
    row: Row,
    depth: u8,
}

impl<'a> Context<'a> {
    pub fn task(project: &'a Project, index: usize) -> Self {
        Context { project, row: Row::Task(index), depth: 0 }
    }

    pub fn resource(project: &'a Project, index: usize) -> Self {
        Context { project, row: Row::Resource(index), depth: 0 }
    }

    fn eval(&self, expr: &Expr) -> Outcome {
        match expr {
            Expr::Value(value) => Ok(value.clone()),
            Expr::Field(name) => self.field(name),
            Expr::Neg(inner) => match self.eval(inner)? {
                Value::Null => Ok(Value::Null),
                value => number(-value.to_number()?),
            },
            Expr::Not(inner) => match self.eval(inner)? {
                Value::Null => Ok(Value::Null),
                Value::Bool(flag) => Ok(Value::Bool(!flag)),
                value => Ok(Value::Number(!whole(&value)? as f64)),
            },
            Expr::Binary(op, left, right) => binary(*op, self.eval(left)?, self.eval(right)?),
            Expr::Call(func, args) => {
                // VBA works out every argument before calling, IIf included:
                // IIf([x] = 0, 0, 1 / [x]) is #ERROR when [x] is 0, in Project
                // just as in Excel's VBA.
                let values = args.iter().map(|arg| self.eval(arg)).collect::<Result<Vec<_>, _>>()?;
                self.call(*func, values)
            }
        }
    }

    /// The calendar Project's date functions work in when none is named: the
    /// task's own, as the scheduler sees it, or the resource's.
    fn calendar(&self, named: Option<&Value>) -> Result<Cow<'a, WorkCalendar>, FormulaError> {
        if let Some(name) = named {
            let name = name.to_text()?;
            return self
                .project
                .calendar_named(&name)
                .map(Cow::Borrowed)
                .ok_or_else(|| FormulaError::new(format!("there is no calendar called {name}")));
        }
        Ok(match self.row {
            Row::Task(index) => crate::effective::effective_calendar(self.project, index),
            Row::Resource(index) => match self.project.resources.get(index) {
                Some(resource) => crate::effective::resource_calendar(self.project, resource.id),
                None => Cow::Borrowed(&self.project.calendar),
            },
        })
    }

    fn call(&self, func: Func, args: Vec<Value>) -> Outcome {
        let text = |i: usize| args[i].to_text();
        let num = |i: usize| args[i].to_number();
        let date = |i: usize| args[i].to_date();
        let chars = |i: usize| -> Result<Vec<char>, FormulaError> { Ok(text(i)?.chars().collect()) };
        let count = |i: usize| -> Result<usize, FormulaError> {
            let n = num(i)?;
            if n < 0.0 {
                return Err(FormulaError::new("a length cannot be negative"));
            }
            Ok(n.round_ties_even() as usize)
        };
        match func {
            Func::IIf => {
                let truthy = !matches!(args[0], Value::Null) && args[0].to_bool()?;
                Ok(args[if truthy { 1 } else { 2 }].clone())
            }
            Func::Switch => {
                for pair in args.chunks(2) {
                    if !matches!(pair[0], Value::Null) && pair[0].to_bool()? {
                        return Ok(pair[1].clone());
                    }
                }
                Ok(Value::Null)
            }
            Func::Choose => {
                let index = num(0)?.trunc();
                if index < 1.0 || index as usize >= args.len() {
                    return Ok(Value::Null);
                }
                Ok(args[index as usize].clone())
            }
            Func::IsNull => Ok(Value::Bool(matches!(args[0], Value::Null))),
            Func::Abs => number(num(0)?.abs()),
            Func::Int => number(num(0)?.floor()),
            Func::Fix => number(num(0)?.trunc()),
            Func::Round => {
                let places = if args.len() > 1 { whole(&args[1])? } else { 0 };
                if !(0..=15).contains(&places) {
                    return Err(FormulaError::new("Round takes 0 to 15 decimal places"));
                }
                let scale = 10f64.powi(places as i32);
                // Banker's rounding, as VBA's Round does: 2.5 rounds to 2.
                number((num(0)? * scale).round_ties_even() / scale)
            }
            Func::Sqr => {
                let n = num(0)?;
                if n < 0.0 {
                    return Err(FormulaError::new("Sqr of a negative number"));
                }
                number(n.sqrt())
            }
            Func::Sgn => number(match num(0)? {
                n if n > 0.0 => 1.0,
                n if n < 0.0 => -1.0,
                _ => 0.0,
            }),
            Func::Exp => number(num(0)?.exp()),
            Func::Log => {
                let n = num(0)?;
                if n <= 0.0 {
                    return Err(FormulaError::new("Log of a number that is not positive"));
                }
                number(n.ln())
            }
            Func::Min | Func::Max => {
                // Dates stay dates, so Max([Start], [Baseline Start]) can go
                // straight into a date field.
                let all_dates = args.iter().all(|arg| matches!(arg, Value::Date(_) | Value::NotAvailable));
                let mut best: Option<(f64, &Value)> = None;
                for arg in &args {
                    let n = arg.to_number()?;
                    let better = match best {
                        None => true,
                        Some((current, _)) => {
                            if func == Func::Min { n < current } else { n > current }
                        }
                    };
                    if better {
                        best = Some((n, arg));
                    }
                }
                let (n, chosen) = best.expect("at least one argument");
                if all_dates { Ok(chosen.clone()) } else { number(n) }
            }
            Func::Len => Ok(Value::Number(chars(0)?.len() as f64)),
            Func::Left => {
                let (s, n) = (chars(0)?, count(1)?);
                Ok(Value::Text(s.iter().take(n).collect()))
            }
            Func::Right => {
                let (s, n) = (chars(0)?, count(1)?);
                Ok(Value::Text(s[s.len().saturating_sub(n)..].iter().collect()))
            }
            Func::Mid => {
                let s = chars(0)?;
                let start = whole(&args[1])?;
                if start < 1 {
                    return Err(FormulaError::new("Mid starts at 1"));
                }
                let length = if args.len() > 2 { count(2)? } else { usize::MAX };
                Ok(Value::Text(s.iter().skip(start as usize - 1).take(length).collect()))
            }
            Func::InStr => {
                let (start, haystack, needle, compare) = if args.len() == 2 {
                    (1, chars(0)?, chars(1)?, 0)
                } else {
                    let compare = if args.len() > 3 { whole(&args[3])? } else { 0 };
                    (whole(&args[0])?, chars(1)?, chars(2)?, compare)
                };
                if start < 1 {
                    return Err(FormulaError::new("InStr starts at 1"));
                }
                Ok(Value::Number(
                    find_chars(&haystack, &needle, start as usize - 1, compare == 1).map_or(0, |at| at + 1) as f64,
                ))
            }
            Func::LCase => Ok(Value::Text(text(0)?.to_lowercase())),
            Func::UCase => Ok(Value::Text(text(0)?.to_uppercase())),
            // VBA's trims take off spaces and nothing else.
            Func::Trim => Ok(Value::Text(text(0)?.trim_matches(' ').to_string())),
            Func::LTrim => Ok(Value::Text(text(0)?.trim_start_matches(' ').to_string())),
            Func::RTrim => Ok(Value::Text(text(0)?.trim_end_matches(' ').to_string())),
            Func::Replace => {
                let start = if args.len() > 3 { whole(&args[3])? } else { 1 };
                let limit = if args.len() > 4 { whole(&args[4])? } else { -1 };
                let ignore_case = args.len() > 5 && whole(&args[5])? == 1;
                if start < 1 {
                    return Err(FormulaError::new("Replace starts at 1"));
                }
                let source: Vec<char> = chars(0)?.into_iter().skip(start as usize - 1).collect();
                Ok(Value::Text(replace_chars(&source, &chars(1)?, &text(2)?, limit, ignore_case)))
            }
            Func::StrConv => {
                let s = text(0)?;
                Ok(Value::Text(match whole(&args[1])? {
                    1 => s.to_uppercase(),
                    2 => s.to_lowercase(),
                    3 => proper_case(&s),
                    other => return Err(FormulaError::new(format!("StrConv does not know conversion {other}"))),
                }))
            }
            Func::Format => {
                let pattern = if args.len() > 1 { text(1)? } else { String::new() };
                Ok(Value::Text(format_value(&args[0], &pattern, &self.project.currency_symbol)?))
            }
            Func::CStr => Ok(Value::Text(text(0)?)),
            Func::CDbl => number(num(0)?),
            Func::CInt => {
                // Banker's rounding, and VBA's Integer range.
                let n = num(0)?.round_ties_even();
                if !(-32_768.0..=32_767.0).contains(&n) {
                    return Err(FormulaError::new("overflow"));
                }
                Ok(Value::Number(n))
            }
            Func::CDate => Ok(Value::Date(date(0)?)),
            Func::CBool => Ok(Value::Bool(args[0].to_bool()?)),
            Func::Val => Ok(Value::Number(val(&text(0)?))),
            Func::Date => Ok(Value::Date(self.project.current_date.date().and_time(NaiveTime::MIN))),
            Func::Now => Ok(Value::Date(self.project.current_date)),
            Func::Year => Ok(Value::Number(date(0)?.year() as f64)),
            Func::Month => Ok(Value::Number(date(0)?.month() as f64)),
            Func::Day => Ok(Value::Number(date(0)?.day() as f64)),
            Func::Weekday => {
                let first = if args.len() > 1 { whole(&args[1])? } else { 1 };
                Ok(Value::Number(weekday(date(0)?.date(), first)? as f64))
            }
            Func::Hour => Ok(Value::Number(date(0)?.hour() as f64)),
            Func::Minute => Ok(Value::Number(date(0)?.minute() as f64)),
            Func::DateAdd => Ok(Value::Date(date_add(&text(0)?, num(1)?.trunc() as i64, date(2)?)?)),
            Func::DateDiff => {
                let first = if args.len() > 3 { whole(&args[3])? } else { 1 };
                Ok(Value::Number(date_diff(&text(0)?, date(1)?, date(2)?, first)? as f64))
            }
            Func::DatePart => {
                let first = if args.len() > 2 { whole(&args[2])? } else { 1 };
                Ok(Value::Number(date_part(&text(0)?, date(1)?, first)? as f64))
            }
            Func::DateValue => Ok(Value::Date(date(0)?.date().and_time(NaiveTime::MIN))),
            Func::ProjDateAdd | Func::ProjDateSub => {
                let calendar = self.calendar(args.get(2))?;
                let mut minutes = duration_minutes(&args[1])?;
                if func == Func::ProjDateSub {
                    minutes = -minutes;
                }
                let from = date(0)?;
                Ok(Value::Date(if minutes >= 0 {
                    calendar.add_minutes(from, minutes)
                } else {
                    calendar.sub_minutes(from, -minutes)
                }))
            }
            Func::ProjDateDiff => {
                let calendar = self.calendar(args.get(2))?;
                Ok(Value::Number(calendar.work_minutes_between(date(0)?, date(1)?) as f64))
            }
            Func::ProjDurConv => {
                let minutes = duration_minutes(&args[0])?;
                let unit = match whole(&args[1])? {
                    3 => DurationUnit::Minutes,
                    5 => DurationUnit::Hours,
                    7 => DurationUnit::Days,
                    9 => DurationUnit::Weeks,
                    11 => DurationUnit::Months,
                    other => return Err(FormulaError::new(format!("{other} is not a duration unit"))),
                };
                let amount = minutes as f64 / unit.minutes() as f64;
                let label = if amount == 1.0 { unit.singular() } else { unit.plural() };
                Ok(Value::Text(format!("{} {label}", number_text((amount * 100.0).round() / 100.0))))
            }
            Func::ProjDurValue => Ok(Value::Number(duration_minutes(&args[0])? as f64)),
            Func::ProjDateValue => match &args[0] {
                Value::Text(text) if text.trim().eq_ignore_ascii_case("NA") => Ok(Value::NotAvailable),
                other => Ok(Value::Date(other.to_date()?)),
            },
        }
    }

    /// Read a field by name.
    fn field(&self, name: &str) -> Outcome {
        if self.depth > MAX_DEPTH {
            return Err(FormulaError::new("a formula refers to itself"));
        }
        let project = self.project;
        match self.row {
            Row::Task(index) => {
                let task = project.tasks.get(index).ok_or_else(|| FormulaError::new("no such task"))?;
                if let Some(value) = task_field(project, index, name) {
                    return Ok(value);
                }
                if let Some(slot) = custom_slot(project, name) {
                    let nested = Context { project, row: self.row, depth: self.depth + 1 };
                    return slot_value(&nested, index, slot);
                }
                if let Some(number) = outline_code_number(project, name) {
                    return Ok(Value::Text(task.outline_codes.get(&number).cloned().unwrap_or_default()));
                }
                Field::ALL
                    .into_iter()
                    .find(|field| field.label().eq_ignore_ascii_case(name))
                    .map(|field| Value::Text(field.value(project, index, CANONICAL_DATE)))
                    .ok_or_else(|| FormulaError::new(format!("[{name}] is not a field")))
            }
            Row::Resource(index) => {
                let resource =
                    project.resources.get(index).ok_or_else(|| FormulaError::new("no such resource"))?;
                let found = match name.to_lowercase().as_str() {
                    "name" | "resource name" => Value::Text(resource.name.clone()),
                    "initials" => Value::Text(resource.initials.clone()),
                    "group" => Value::Text(resource.group.clone()),
                    "email address" => Value::Text(resource.email.clone()),
                    "code" => Value::Text(resource.code.clone()),
                    "notes" => Value::Text(resource.notes.clone()),
                    "standard rate" => Value::Number(resource.standard_rate),
                    "overtime rate" => Value::Number(resource.overtime_rate),
                    "cost per use" => Value::Number(resource.cost_per_use),
                    "id" => Value::Number(index as f64 + 1.0),
                    "unique id" => Value::Number(resource.id as f64),
                    _ => match outline_code_number(project, name) {
                        Some(number) => {
                            Value::Text(resource.outline_codes.get(&number).cloned().unwrap_or_default())
                        }
                        None => return Err(FormulaError::new(format!("[{name}] is not a resource field"))),
                    },
                };
                Ok(found)
            }
        }
    }
}

/// The task fields a formula reads in their own type rather than as the text
/// a column shows. Each name is handled in `task_field`.
const TASK_FIELDS: &[&str] = &[
    "Name",
    "Task Name",
    "ID",
    "Unique ID",
    "Duration",
    "Work",
    "Actual Work",
    "Remaining Work",
    "Baseline Duration",
    "Baseline Work",
    "Total Slack",
    "Free Slack",
    "Start",
    "Finish",
    "Late Start",
    "Late Finish",
    "Actual Start",
    "Actual Finish",
    "Baseline Start",
    "Baseline Finish",
    "Deadline",
    "Constraint Date",
    "Cost",
    "Fixed Cost",
    "Actual Cost",
    "Baseline Cost",
    "% Complete",
    "Physical % Complete",
    "Priority",
    "Outline Level",
    "Outline Number",
    "WBS",
    "Critical",
    "Milestone",
    "Summary",
    "Active",
    "Estimated",
    "Notes",
    "Resource Names",
    "Project Start",
    "Project Finish",
    "Status Date",
    "Current Date",
];

fn task_field(project: &Project, index: usize, name: &str) -> Option<Value> {
    let task = &project.tasks[index];
    let scheduled = &task.scheduled;
    let baseline = task.baselines[0].as_ref();
    let minutes = |m: i64| Value::Number(m as f64);
    let maybe = |at: Option<NaiveDateTime>| at.map_or(Value::NotAvailable, Value::Date);
    Some(match name.to_lowercase().as_str() {
        "name" | "task name" => Value::Text(task.name.clone()),
        "id" => Value::Number(index as f64 + 1.0),
        "unique id" => Value::Number(task.id as f64),
        "duration" => minutes(scheduled.duration_minutes),
        "work" => minutes(scheduled.work_minutes),
        "actual work" => minutes(task.reported_actual_work_minutes()),
        "remaining work" => minutes(task.remaining_work()),
        "baseline duration" => minutes(baseline.map_or(0, |b| b.duration_minutes)),
        "baseline work" => minutes(baseline.map_or(0, |b| b.work_minutes)),
        "total slack" => minutes(scheduled.total_slack_minutes),
        "free slack" => minutes(scheduled.free_slack_minutes),
        "start" => Value::Date(scheduled.start),
        "finish" => Value::Date(scheduled.finish),
        "late start" => Value::Date(scheduled.late_start),
        "late finish" => Value::Date(scheduled.late_finish),
        "actual start" => maybe(task.actual_start),
        "actual finish" => maybe(task.actual_finish),
        "baseline start" => maybe(baseline.map(|b| b.start)),
        "baseline finish" => maybe(baseline.map(|b| b.finish)),
        "deadline" => maybe(task.deadline),
        "constraint date" => maybe(task.constraint_date),
        "cost" => Value::Number(scheduled.cost),
        "fixed cost" => Value::Number(task.fixed_cost),
        "actual cost" => Value::Number(task.reported_actual_cost()),
        "baseline cost" => Value::Number(baseline.map_or(0.0, |b| b.cost)),
        "% complete" => Value::Number(task.percent_complete as f64),
        "physical % complete" => Value::Number(task.physical_percent_complete.unwrap_or(0) as f64),
        "priority" => Value::Number(task.priority as f64),
        "outline level" => Value::Number(task.outline_level as f64 + 1.0),
        "outline number" => Value::Text(project.wbs(index).trim_end_matches('.').to_string()),
        "wbs" => Value::Text(crate::outline_code::wbs_code(project, index)),
        "critical" => Value::Bool(scheduled.critical),
        "milestone" => Value::Bool(task.is_milestone()),
        "summary" => Value::Bool(project.is_summary(index)),
        "active" => Value::Bool(task.active),
        "estimated" => Value::Bool(task.estimated),
        "notes" => Value::Text(task.notes.clone()),
        "resource names" => Value::Text(project.resource_text(task)),
        "project start" => Value::Date(project.start_date),
        "project finish" => Value::Date(project.finish_date),
        "status date" => maybe(project.status_date),
        "current date" => Value::Date(project.current_date),
        _ => return None,
    })
}

fn task_field_exists(project: &Project, name: &str) -> bool {
    TASK_FIELDS.iter().any(|known| known.eq_ignore_ascii_case(name))
        || custom_slot(project, name).is_some()
        || outline_code_number(project, name).is_some()
        || Field::ALL.iter().any(|field| field.label().eq_ignore_ascii_case(name))
}

/// The custom field a name means: its slot name, such as `Number3`, or the
/// name it was given.
fn custom_slot(project: &Project, name: &str) -> Option<Slot> {
    if let Some((_, field)) = project
        .custom_fields
        .iter()
        .find(|(_, field)| !field.title.trim().is_empty() && field.title.trim().eq_ignore_ascii_case(name))
    {
        return Some(field.slot);
    }
    let digits_at = name.find(|c: char| c.is_ascii_digit())?;
    let (kind, number) = name.split_at(digits_at);
    let kind = CustomKind::ALL.into_iter().find(|k| k.label().eq_ignore_ascii_case(kind.trim()))?;
    let number: u8 = number.parse().ok()?;
    (1..=kind.count()).contains(&number).then_some(Slot::new(kind, number))
}

/// The outline code a name means: `Outline Code3`, or the alias it was given.
fn outline_code_number(project: &Project, name: &str) -> Option<u8> {
    if let Some(code) = project
        .outline_codes
        .iter()
        .find(|code| !code.alias.trim().is_empty() && code.alias.trim().eq_ignore_ascii_case(name))
    {
        return Some(code.number);
    }
    let lower = name.to_lowercase();
    let number: u8 = lower.strip_prefix("outline code")?.trim().parse().ok()?;
    (1..=10).contains(&number).then_some(number)
}

// ---- custom field cells ----------------------------------------------------

/// Read text typed into a custom field as the type the field holds.
fn typed(kind: CustomKind, text: &str) -> Outcome {
    let text = text.trim();
    match kind {
        CustomKind::Text => Ok(Value::Text(text.to_string())),
        CustomKind::Number | CustomKind::Cost => {
            if text.is_empty() {
                return Ok(Value::Number(0.0));
            }
            let digits = text.trim_start_matches(|c: char| !(c.is_ascii_digit() || c == '-' || c == '.'));
            number(
                digits
                    .replace(',', "")
                    .parse::<f64>()
                    .map_err(|_| FormulaError::new(format!("\"{text}\" is not a number")))?,
            )
        }
        CustomKind::Duration => {
            if text.is_empty() {
                return Ok(Value::Number(0.0));
            }
            parse_duration(text)
                .map(|(minutes, _)| Value::Number(minutes as f64))
                .ok_or_else(|| FormulaError::new(format!("\"{text}\" is not a duration")))
        }
        CustomKind::Flag => Ok(Value::Bool(matches!(
            text.to_lowercase().as_str(),
            "yes" | "true" | "1" | "-1" | "on"
        ))),
        CustomKind::Date | CustomKind::Start | CustomKind::Finish => {
            if text.is_empty() || text.eq_ignore_ascii_case("NA") {
                return Ok(Value::NotAvailable);
            }
            parse_date_text(text)
                .map(Value::Date)
                .ok_or_else(|| FormulaError::new(format!("\"{text}\" is not a date")))
        }
    }
}

/// Turn a formula's result into the type of the field it lands in, as Project
/// does when a Number field's formula produces text that reads as a number.
fn coerce(kind: CustomKind, value: Value) -> Outcome {
    if value == Value::Null {
        return Ok(Value::Null);
    }
    match kind {
        CustomKind::Text => Ok(Value::Text(value.to_text()?)),
        CustomKind::Number | CustomKind::Cost | CustomKind::Duration => number(value.to_number()?),
        CustomKind::Flag => Ok(Value::Bool(value.to_bool()?)),
        CustomKind::Date | CustomKind::Start | CustomKind::Finish => match value {
            Value::NotAvailable => Ok(Value::NotAvailable),
            other => Ok(Value::Date(other.to_date()?)),
        },
    }
}

/// What a value looks like in a cell of the given type.
fn display(kind: CustomKind, value: &Value, currency: &str, date_format: &str) -> String {
    match value {
        Value::Null => String::new(),
        Value::NotAvailable => "NA".into(),
        Value::Date(at) => at.format(date_format).to_string(),
        Value::Bool(flag) => if *flag { "Yes" } else { "No" }.into(),
        Value::Text(text) => text.clone(),
        Value::Number(n) => match kind {
            CustomKind::Cost => format!("{currency}{n:.2}"),
            CustomKind::Duration => format_duration(n.round() as i64),
            // Project shows a number field to two places, without padding a
            // whole number out with zeros.
            _ => number_text((n * 100.0).round() / 100.0),
        },
    }
}

/// A value written for a rollup to gather: numbers bare, durations as
/// minutes, dates sortable.
fn rollup_text(value: &Value) -> String {
    match value {
        Value::Number(n) => number_text(*n),
        Value::Date(at) => at.format(CANONICAL_DATE).to_string(),
        Value::NotAvailable | Value::Null => String::new(),
        Value::Bool(flag) => if *flag { "Yes" } else { "No" }.into(),
        Value::Text(text) => text.clone(),
    }
}

/// The value of a custom field on a task, typed, after formula and rollup.
fn slot_value(context: &Context, index: usize, slot: Slot) -> Outcome {
    let project = context.project;
    let kind = slot.kind;
    let field = project.custom_fields.get(&slot);
    let formula = field.map(|field| field.formula.trim()).unwrap_or_default();
    if formula.is_empty() {
        return typed(kind, &project.custom_value(index, slot));
    }
    let field = field.expect("a formula belongs to a field");
    if project.is_summary(index) {
        match field.rollup {
            Rollup::None => {
                let own = project.tasks[index].custom.get(&slot).cloned().unwrap_or_default();
                return typed(kind, &own);
            }
            Rollup::Formula => {}
            rollup => {
                // Gather the children's worked out values, then roll them up
                // the way a typed field's would be.
                let children: Vec<String> = project
                    .descendants(index)
                    .filter(|&child| !project.is_summary(child))
                    .map(|child| {
                        let nested = Context { project, row: Row::Task(child), depth: context.depth + 1 };
                        slot_value(&nested, child, slot).map(|value| rollup_text(&value))
                    })
                    .collect::<Result<_, _>>()?;
                let Some(rolled) = field.roll_up(&children) else {
                    return Ok(Value::Null);
                };
                return match (rollup, kind) {
                    (Rollup::Count, _) => Ok(Value::Number(rolled.parse().unwrap_or(0.0))),
                    (_, CustomKind::Number | CustomKind::Cost | CustomKind::Duration) => {
                        number(rolled.parse().unwrap_or(0.0))
                    }
                    _ => typed(kind, &rolled),
                };
            }
        }
    }
    let parsed = Formula::parse(formula)?;
    coerce(kind, parsed.evaluate(context)?)
}

/// What a task's cell shows for a custom field: the typed value, the
/// formula's result, or `#ERROR` when the formula fails.
///
/// A field without a formula shows exactly what it always has.
pub fn custom_cell(project: &Project, index: usize, slot: Slot, date_format: &str) -> String {
    let has_formula = project
        .custom_fields
        .get(&slot)
        .is_some_and(|field| !field.formula.trim().is_empty());
    if !has_formula {
        return project.custom_value(index, slot);
    }
    let rollup = project.custom_fields.get(&slot).map(|field| field.rollup);
    if project.is_summary(index) && rollup == Some(Rollup::None) {
        // No calculation for summary rows: the row shows what was typed into
        // it, as a typed field's summary does.
        return project.tasks[index].custom.get(&slot).cloned().unwrap_or_default();
    }
    let counted = project.is_summary(index) && rollup == Some(Rollup::Count);
    let kind = if counted { CustomKind::Number } else { slot.kind };
    match slot_value(&Context::task(project, index), index, slot) {
        Ok(value) => display(kind, &value, &project.currency_symbol, date_format),
        Err(_) => ERROR_TEXT.into(),
    }
}

/// The graphical indicator a task's cell shows for a custom field, if any.
///
/// Project picks the criteria for the kind of row, then takes the first test
/// the value passes. A test's value may itself be a field, written `[Baseline
/// Finish]`, and is then read off the same row. A cell showing `#ERROR` shows
/// no indicator.
pub fn indicator_cell(project: &Project, index: usize, slot: Slot) -> Option<Indicator> {
    let field = project.custom_fields.get(&slot)?;
    let kind = slot.kind;
    let context = Context::task(project, index);
    let shown = |value: Value| -> Option<String> {
        Some(display(kind, &coerce(kind, value).ok()?, &project.currency_symbol, CANONICAL_DATE))
    };
    let value = shown(slot_value(&context, index, slot).ok()?)?;
    let row = if project.is_summary(index) { IndicatorRow::Summary } else { IndicatorRow::Nonsummary };
    field
        .indicators_for(row)
        .iter()
        .find(|indicator| {
            let against = indicator
                .against
                .split(',')
                .map(|part| {
                    let part = part.trim();
                    match part.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
                        Some(name) => context.field(name).ok().and_then(shown).unwrap_or_default(),
                        None => part.to_string(),
                    }
                })
                .collect::<Vec<_>>()
                .join(",");
            indicator.test.matches(&value, &against)
        })
        .cloned()
}

// ---- function helpers ------------------------------------------------------

fn same_char(a: char, b: char, ignore_case: bool) -> bool {
    if ignore_case { a.to_lowercase().eq(b.to_lowercase()) } else { a == b }
}

/// Where `needle` first appears in `haystack` at or after `from`.
fn find_chars(haystack: &[char], needle: &[char], from: usize, ignore_case: bool) -> Option<usize> {
    if from > haystack.len() {
        return None;
    }
    if needle.is_empty() {
        return Some(from);
    }
    (from..=haystack.len().checked_sub(needle.len())?)
        .find(|&at| haystack[at..at + needle.len()].iter().zip(needle).all(|(a, b)| same_char(*a, *b, ignore_case)))
}

fn replace_chars(source: &[char], find: &[char], with: &str, limit: i64, ignore_case: bool) -> String {
    let mut out = String::new();
    let mut at = 0;
    let mut done = 0;
    while at < source.len() {
        let room = limit < 0 || done < limit;
        if room && !find.is_empty() && find_chars(source, find, at, ignore_case) == Some(at) {
            out.push_str(with);
            at += find.len();
            done += 1;
        } else {
            out.push(source[at]);
            at += 1;
        }
    }
    out
}

fn proper_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start_of_word = true;
    for c in text.chars() {
        if start_of_word {
            out.extend(c.to_uppercase());
        } else {
            out.extend(c.to_lowercase());
        }
        start_of_word = c.is_whitespace() || c == '\0';
    }
    out
}

/// VBA's `Val`: the number at the front of the text, spaces ignored, zero if
/// there is none.
fn val(text: &str) -> f64 {
    let squeezed: String = text.chars().filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\r')).collect();
    let chars: Vec<char> = squeezed.chars().collect();
    let mut end = 0;
    if matches!(chars.first(), Some('+' | '-')) {
        end = 1;
    }
    let mut seen_point = false;
    while end < chars.len() && (chars[end].is_ascii_digit() || (chars[end] == '.' && !seen_point)) {
        seen_point |= chars[end] == '.';
        end += 1;
    }
    if end < chars.len() && matches!(chars[end], 'e' | 'E' | 'd' | 'D') {
        let mut j = end + 1;
        if matches!(chars.get(j), Some('+' | '-')) {
            j += 1;
        }
        if chars.get(j).is_some_and(char::is_ascii_digit) {
            while chars.get(j).is_some_and(char::is_ascii_digit) {
                j += 1;
            }
            end = j;
        }
    }
    let number: String = chars[..end].iter().map(|&c| if c == 'd' || c == 'D' { 'e' } else { c }).collect();
    number.parse().unwrap_or(0.0)
}

/// Minutes of duration from a number of minutes or a duration such as "2d".
fn duration_minutes(value: &Value) -> Result<i64, FormulaError> {
    match value {
        Value::Text(text) if text.trim().parse::<f64>().is_err() => parse_duration(text)
            .map(|(minutes, _)| minutes)
            .ok_or_else(|| FormulaError::new(format!("\"{text}\" is not a duration"))),
        other => Ok(other.to_number()?.round() as i64),
    }
}

/// VBA's weekday number: 1 for the chosen first day of the week, Sunday
/// unless another is named.
fn weekday(date: NaiveDate, first: i64) -> Result<i64, FormulaError> {
    let first = if first == 0 { 1 } else { first };
    if !(1..=7).contains(&first) {
        return Err(FormulaError::new("the first day of the week is 1 to 7"));
    }
    let from_sunday = date.weekday().num_days_from_sunday() as i64;
    Ok((from_sunday - (first - 1)).rem_euclid(7) + 1)
}

fn interval(name: &str) -> String {
    name.trim().to_lowercase()
}

fn date_add(name: &str, amount: i64, at: NaiveDateTime) -> Result<NaiveDateTime, FormulaError> {
    let months = |n: i64| {
        let shifted = if n >= 0 {
            at.checked_add_months(Months::new(n as u32))
        } else {
            at.checked_sub_months(Months::new(n.unsigned_abs() as u32))
        };
        shifted.ok_or_else(|| FormulaError::new("date out of range"))
    };
    let span = |d: Duration| at.checked_add_signed(d).ok_or_else(|| FormulaError::new("date out of range"));
    match interval(name).as_str() {
        "yyyy" => months(amount * 12),
        "q" => months(amount * 3),
        "m" => months(amount),
        "y" | "d" | "w" => span(Duration::days(amount)),
        "ww" => span(Duration::weeks(amount)),
        "h" => span(Duration::hours(amount)),
        "n" => span(Duration::minutes(amount)),
        "s" => span(Duration::seconds(amount)),
        other => Err(FormulaError::new(format!("\"{other}\" is not a date interval"))),
    }
}

/// VBA's `DateDiff`: how many interval boundaries lie between the two dates,
/// which is why the difference in years between 31 December and 1 January is
/// one.
fn date_diff(name: &str, from: NaiveDateTime, to: NaiveDateTime, first: i64) -> Result<i64, FormulaError> {
    let quarter = |at: NaiveDateTime| at.year() as i64 * 4 + (at.month0() / 3) as i64;
    let month = |at: NaiveDateTime| at.year() as i64 * 12 + at.month0() as i64;
    let seconds = |at: NaiveDateTime| at.and_utc().timestamp();
    let first = if first == 0 { 1 } else { first };
    // Count weeks from a Sunday so that each boundary falls on `first`.
    let week = |at: NaiveDateTime| (at.date().num_days_from_ce() as i64 - 7 - (first - 1)).div_euclid(7);
    let days = (to.date() - from.date()).num_days();
    Ok(match interval(name).as_str() {
        "yyyy" => (to.year() - from.year()) as i64,
        "q" => quarter(to) - quarter(from),
        "m" => month(to) - month(from),
        "y" | "d" => days,
        "w" => days / 7,
        "ww" => week(to) - week(from),
        "h" => seconds(to).div_euclid(3600) - seconds(from).div_euclid(3600),
        "n" => seconds(to).div_euclid(60) - seconds(from).div_euclid(60),
        "s" => seconds(to) - seconds(from),
        other => return Err(FormulaError::new(format!("\"{other}\" is not a date interval"))),
    })
}

fn date_part(name: &str, at: NaiveDateTime, first: i64) -> Result<i64, FormulaError> {
    Ok(match interval(name).as_str() {
        "yyyy" => at.year() as i64,
        "q" => (at.month0() / 3) as i64 + 1,
        "m" => at.month() as i64,
        "y" => at.ordinal() as i64,
        "d" => at.day() as i64,
        "w" => weekday(at.date(), first)?,
        "ww" => {
            // Week 1 is the week holding 1 January, VBA's default.
            let january = NaiveDate::from_ymd_opt(at.year(), 1, 1).expect("valid date");
            let offset = weekday(january, first)? - 1;
            (at.ordinal0() as i64 + offset) / 7 + 1
        }
        "h" => at.hour() as i64,
        "n" => at.minute() as i64,
        "s" => at.second() as i64,
        other => return Err(FormulaError::new(format!("\"{other}\" is not a date interval"))),
    })
}

// ---- Format ----------------------------------------------------------------

const DAY_NAMES: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTH_NAMES: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
    "November", "December",
];

/// VBA's `Format`, with its named formats and the common custom ones for
/// numbers (`0`, `#`, `,`, `.`, `%`) and dates (`yyyy`, `mmm`, `dd`, `hh`,
/// `nn`, `AM/PM` and the rest).
fn format_value(value: &Value, pattern: &str, currency: &str) -> Result<String, FormulaError> {
    if pattern.is_empty() {
        return value.to_text();
    }
    let date_pattern = match pattern.to_lowercase().as_str() {
        "general number" => return Ok(number_text(value.to_number()?)),
        "currency" => {
            let n = value.to_number()?;
            let body = format_number(n.abs(), "#,##0.00");
            return Ok(if n < 0.0 { format!("({currency}{body})") } else { format!("{currency}{body}") });
        }
        "fixed" => return Ok(format_number(value.to_number()?, "0.00")),
        "standard" => return Ok(format_number(value.to_number()?, "#,##0.00")),
        "percent" => return Ok(format_number(value.to_number()?, "0.00%")),
        "yes/no" => return Ok(if value.to_bool()? { "Yes" } else { "No" }.into()),
        "true/false" => return Ok(if value.to_bool()? { "True" } else { "False" }.into()),
        "on/off" => return Ok(if value.to_bool()? { "On" } else { "Off" }.into()),
        "general date" => return Ok(date_text(value.to_date()?)),
        "long date" => "dddd, mmmm d, yyyy",
        "medium date" => "dd-mmm-yy",
        "short date" => "m/d/yyyy",
        "long time" => "h:nn:ss AM/PM",
        "medium time" => "hh:nn AM/PM",
        "short time" => "hh:nn",
        _ => pattern,
    };
    let numeric = date_pattern.contains(['0', '#']);
    if numeric && !matches!(value, Value::Date(_)) {
        Ok(format_number(value.to_number()?, date_pattern))
    } else {
        Ok(format_date(value.to_date()?, date_pattern))
    }
}

/// A number laid out by a custom pattern such as `#,##0.00` or `0.0%`.
fn format_number(n: f64, pattern: &str) -> String {
    let is_digit = |c: char| matches!(c, '0' | '#');
    let start = pattern.find(|c: char| is_digit(c) || c == '.' || c == ',').unwrap_or(0);
    let end = pattern.rfind(|c: char| is_digit(c) || c == '.').map_or(pattern.len(), |at| at + 1);
    let (prefix, body, suffix) = (&pattern[..start], &pattern[start..end], &pattern[end..]);
    let n = if pattern.contains('%') { n * 100.0 } else { n };
    let (whole_pattern, fraction_pattern) = body.split_once('.').unwrap_or((body, ""));
    let fewest_decimals = fraction_pattern.chars().filter(|&c| c == '0').count();
    let most_decimals = fraction_pattern.chars().filter(|&c| is_digit(c)).count();
    let fewest_digits = whole_pattern.chars().filter(|&c| c == '0').count();
    let grouped = whole_pattern.contains(',');

    // Format rounds half away from zero, unlike Round.
    let scale = 10f64.powi(most_decimals as i32);
    let rounded = (n.abs() * scale).round() / scale;
    let text = format!("{rounded:.most_decimals$}");
    let (mut digits, mut fraction) = match text.split_once('.') {
        Some((d, f)) => (d.to_string(), f.to_string()),
        None => (text.clone(), String::new()),
    };
    while fraction.len() > fewest_decimals && fraction.ends_with('0') {
        fraction.pop();
    }
    if digits == "0" && fewest_digits == 0 {
        digits.clear();
    }
    while digits.len() < fewest_digits {
        digits.insert(0, '0');
    }
    if grouped {
        let mut out = String::new();
        for (i, c) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        digits = out;
    }
    let sign = if n < 0.0 && rounded != 0.0 { "-" } else { "" };
    let point = if fraction.is_empty() { String::new() } else { format!(".{fraction}") };
    let literal = |text: &str| text.replace(['"', '\\'], "");
    format!("{sign}{}{digits}{point}{}", literal(prefix), literal(suffix))
}

fn format_date(at: NaiveDateTime, pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    // "mm" straight after an hour means minutes, as in "hh:mm".
    let mut after_hour = false;
    let twelve_hour = pattern.to_lowercase().contains("am/pm");
    let run = |at: usize, c: char| chars[at..].iter().take_while(|&&x| x.eq_ignore_ascii_case(&c)).count();
    while i < chars.len() {
        let c = chars[i];
        let lower = c.to_ascii_lowercase();
        if pattern[pattern.char_indices().nth(i).map_or(0, |(at, _)| at)..].to_lowercase().starts_with("am/pm") {
            out.push_str(if at.hour() < 12 { "AM" } else { "PM" });
            i += 5;
            continue;
        }
        match lower {
            'y' => {
                let n = run(i, 'y');
                if n >= 3 {
                    out.push_str(&format!("{:04}", at.year()));
                } else {
                    out.push_str(&format!("{:02}", at.year().rem_euclid(100)));
                }
                i += n;
            }
            'm' => {
                let n = run(i, 'm');
                if after_hour && n <= 2 {
                    out.push_str(&if n == 2 { format!("{:02}", at.minute()) } else { at.minute().to_string() });
                } else {
                    let name = MONTH_NAMES[at.month0() as usize];
                    out.push_str(&match n {
                        1 => at.month().to_string(),
                        2 => format!("{:02}", at.month()),
                        3 => name[..3].to_string(),
                        _ => name.to_string(),
                    });
                }
                i += n;
            }
            'd' => {
                let n = run(i, 'd');
                let name = DAY_NAMES[at.weekday().num_days_from_sunday() as usize];
                out.push_str(&match n {
                    1 => at.day().to_string(),
                    2 => format!("{:02}", at.day()),
                    3 => name[..3].to_string(),
                    _ => name.to_string(),
                });
                i += n;
            }
            'h' => {
                let n = run(i, 'h');
                let hour = if twelve_hour { (at.hour() + 11) % 12 + 1 } else { at.hour() };
                out.push_str(&if n >= 2 { format!("{hour:02}") } else { hour.to_string() });
                i += n;
                after_hour = true;
                continue;
            }
            'n' => {
                let n = run(i, 'n');
                out.push_str(&if n >= 2 { format!("{:02}", at.minute()) } else { at.minute().to_string() });
                i += n;
            }
            's' => {
                let n = run(i, 's');
                out.push_str(&if n >= 2 { format!("{:02}", at.second()) } else { at.second().to_string() });
                i += n;
            }
            '"' => {
                let close = chars[i + 1..].iter().position(|&x| x == '"').map_or(chars.len(), |at| i + 1 + at);
                out.extend(&chars[i + 1..close]);
                i = close + 1;
            }
            '\\' => {
                if let Some(&next) = chars.get(i + 1) {
                    out.push(next);
                }
                i += 2;
            }
            _ => {
                out.push(c);
                i += 1;
                // Separators keep the hour context alive for "h:mm".
                continue;
            }
        }
        after_hour = false;
    }
    out
}

fn binary(op: Op, left: Value, right: Value) -> Outcome {
    if op == Op::Concat {
        // & treats Null as empty text, the one place VBA forgives it.
        let side = |value: &Value| if *value == Value::Null { Ok(String::new()) } else { value.to_text() };
        return Ok(Value::Text(side(&left)? + &side(&right)?));
    }
    if left == Value::Null || right == Value::Null {
        return Ok(Value::Null);
    }
    match op {
        Op::Add => match (&left, &right) {
            // + joins two pieces of text, as VBA's does.
            (Value::Text(a), Value::Text(b)) => Ok(Value::Text(format!("{a}{b}"))),
            (Value::Date(at), other) | (other, Value::Date(at)) => {
                Ok(Value::Date(from_serial(to_serial(*at) + other.to_number()?)?))
            }
            _ => number(left.to_number()? + right.to_number()?),
        },
        Op::Sub => match (&left, &right) {
            (Value::Date(a), Value::Date(b)) => number(to_serial(*a) - to_serial(*b)),
            (Value::Date(at), other) => Ok(Value::Date(from_serial(to_serial(*at) - other.to_number()?)?)),
            _ => number(left.to_number()? - right.to_number()?),
        },
        Op::Mul => number(left.to_number()? * right.to_number()?),
        Op::Div => {
            let divisor = right.to_number()?;
            if divisor == 0.0 {
                return Err(FormulaError::new("division by zero"));
            }
            number(left.to_number()? / divisor)
        }
        Op::IntDiv | Op::Mod => {
            let (a, b) = (whole(&left)?, whole(&right)?);
            if b == 0 {
                return Err(FormulaError::new("division by zero"));
            }
            // Both truncate towards zero, so -7 Mod 2 is -1, as in VBA.
            Ok(Value::Number(if op == Op::IntDiv { a / b } else { a % b } as f64))
        }
        Op::Pow => number(left.to_number()?.powf(right.to_number()?)),
        Op::Eq | Op::Ne | Op::Lt | Op::Gt | Op::Le | Op::Ge => {
            let order = compare(&left, &right)?;
            Ok(Value::Bool(match op {
                Op::Eq => order.is_eq(),
                Op::Ne => order.is_ne(),
                Op::Lt => order.is_lt(),
                Op::Gt => order.is_gt(),
                Op::Le => order.is_le(),
                _ => order.is_ge(),
            }))
        }
        Op::And | Op::Or | Op::Xor => {
            if let (Value::Bool(a), Value::Bool(b)) = (&left, &right) {
                return Ok(Value::Bool(match op {
                    Op::And => *a && *b,
                    Op::Or => *a || *b,
                    _ => a != b,
                }));
            }
            // On numbers they are bitwise, as in VBA, so True And 5 is 5.
            let (a, b) = (whole(&left)?, whole(&right)?);
            Ok(Value::Number(match op {
                Op::And => a & b,
                Op::Or => a | b,
                _ => a ^ b,
            } as f64))
        }
        Op::Concat => unreachable!("handled above"),
    }
}

/// VBA's comparison: text against text by character code, so "a" > "B";
/// anything else as numbers, with text that does not read as a number sorting
/// after every number.
fn compare(left: &Value, right: &Value) -> Result<Ordering, FormulaError> {
    match (left, right) {
        (Value::Text(a), Value::Text(b)) => Ok(a.cmp(b)),
        (Value::Text(text), other) => Ok(match Value::Text(text.clone()).to_number() {
            Ok(n) => n.total_cmp(&other.to_number()?),
            Err(_) => match (other, parse_date_text(text)) {
                (Value::Date(at), Some(parsed)) => parsed.cmp(at),
                _ => Ordering::Greater,
            },
        }),
        (_, Value::Text(_)) => compare(right, left).map(Ordering::reverse),
        _ => Ok(left.to_number()?.total_cmp(&right.to_number()?)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custom::{CustomField, Test};
    use crate::model::Baseline;

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, min, 0).unwrap()
    }

    /// A plan with one summary over two tasks, scheduled by hand so the
    /// expected values can be worked out on paper.
    fn plan() -> Project {
        let mut project = Project::default();
        project.push_task("Phase", 0);
        project.push_task("Dig", 2 * 480);
        project.push_task("Pour", 3 * 480);
        project.tasks[1].outline_level = 1;
        project.tasks[2].outline_level = 1;
        let starts = [at(2026, 1, 5, 8, 0), at(2026, 1, 5, 8, 0), at(2026, 1, 7, 8, 0)];
        let finishes = [at(2026, 1, 9, 17, 0), at(2026, 1, 6, 17, 0), at(2026, 1, 9, 17, 0)];
        for (i, task) in project.tasks.iter_mut().enumerate() {
            task.scheduled.start = starts[i];
            task.scheduled.finish = finishes[i];
            task.scheduled.duration_minutes = task.duration_minutes;
        }
        project.tasks[0].scheduled.duration_minutes = 5 * 480;
        project.tasks[1].scheduled.cost = 1200.0;
        project.tasks[2].scheduled.cost = 800.0;
        project.tasks[1].baselines[0] = Some(Baseline {
            start: at(2026, 1, 5, 8, 0),
            finish: at(2026, 1, 6, 17, 0),
            duration_minutes: 960,
            work_minutes: 960,
            cost: 1000.0,
        });
        project.current_date = at(2026, 1, 14, 9, 30);
        project
    }

    fn eval_on(project: &Project, index: usize, text: &str) -> Outcome {
        Formula::parse(text)?.evaluate(&Context::task(project, index))
    }

    fn eval(text: &str) -> Outcome {
        eval_on(&plan(), 1, text)
    }

    fn num(text: &str) -> f64 {
        match eval(text) {
            Ok(Value::Number(n)) => n,
            other => panic!("{text} gave {other:?}"),
        }
    }

    fn txt(text: &str) -> String {
        eval(text).and_then(|value| value.to_text()).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    #[test]
    fn precedence_follows_vba() {
        // ^ binds tighter than unary minus, so -2^2 is -4 in Project and VBA.
        assert_eq!(num("-2^2"), -4.0);
        assert_eq!(num("2^3^2"), 64.0, "^ is left associative in VBA");
        assert_eq!(num("2+3*4"), 14.0);
        assert_eq!(num("7\\2*3"), 1.0, "* is done before \\");
        assert_eq!(num("10 Mod 4 + 1"), 3.0);
        assert_eq!(num("2^-1"), 0.5);
        assert_eq!(txt("1+2 & 3"), "33", "& is looser than +");
        assert_eq!(eval("1 < 2 And 3 > 4 Or True").unwrap(), Value::Bool(true));
        assert_eq!(eval("Not 1 = 2").unwrap(), Value::Bool(true), "Not is looser than =");
    }

    #[test]
    fn integer_division_and_mod_round_their_operands_first() {
        // VBA rounds 7.5 to 8 (banker's) before dividing.
        assert_eq!(num("7.5 \\ 2"), 4.0);
        assert_eq!(num("-7 Mod 2"), -1.0);
        assert_eq!(num("True And 5"), 5.0, "logic on numbers is bitwise");
    }

    #[test]
    fn text_joins_and_compares_by_character_code() {
        assert_eq!(txt("\"a\" + \"b\""), "ab");
        assert_eq!(txt("\"He said \"\"hi\"\"\""), "He said \"hi\"");
        assert_eq!(eval("\"a\" > \"B\"").unwrap(), Value::Bool(true));
        assert_eq!(eval("\"10\" = 10").unwrap(), Value::Bool(true));
    }

    #[test]
    fn iif_works_out_both_branches_as_project_does() {
        assert_eq!(num("IIf(1 > 0, 1, 2)"), 1.0);
        // The famous one: the false half still divides by zero.
        assert!(eval("IIf(True, 1, 1/0)").is_err());
    }

    #[test]
    fn switch_and_choose_pick_by_position() {
        assert_eq!(txt("Switch(1 > 2, \"a\", 2 > 1, \"b\")"), "b");
        assert_eq!(eval("Switch(False, 1)").unwrap(), Value::Null);
        assert_eq!(eval("IsNull(Switch(False, 1))").unwrap(), Value::Bool(true));
        assert_eq!(txt("Choose(2, \"x\", \"y\", \"z\")"), "y");
        assert_eq!(eval("Choose(4, \"x\", \"y\", \"z\")").unwrap(), Value::Null);
    }

    #[test]
    fn rounding_follows_vba_not_school() {
        assert_eq!(num("Round(2.5)"), 2.0, "banker's rounding");
        assert_eq!(num("Round(3.5)"), 4.0);
        assert_eq!(num("Round(1.2345, 2)"), 1.23);
        assert_eq!(num("CInt(2.5)"), 2.0);
        assert_eq!(num("Int(-2.5)"), -3.0);
        assert_eq!(num("Fix(-2.5)"), -2.0);
        assert!(eval("CInt(40000)").is_err(), "outside VBA's Integer range");
    }

    #[test]
    fn maths_functions_match_their_reference_values() {
        assert_eq!(num("Abs(-3)"), 3.0);
        assert_eq!(num("Sqr(16)"), 4.0);
        assert_eq!(num("Sgn(-0.1)"), -1.0);
        assert_eq!(num("Sgn(0)"), 0.0);
        assert!((num("Exp(1)") - std::f64::consts::E).abs() < 1e-12);
        assert!((num("Log(Exp(2))") - 2.0).abs() < 1e-12);
        assert_eq!(num("Min(3, 1, 2)"), 1.0);
        assert_eq!(num("Max(3, 1, 2)"), 3.0);
    }

    #[test]
    fn bad_input_gives_an_error_rather_than_a_number() {
        for text in ["1/0", "Sqr(-1)", "Log(0)", "\"abc\" * 2", "Mid(\"abc\", 0, 1)", "CDate(\"soon\")", "5 \\ 0"] {
            assert!(eval(text).is_err(), "{text} should be #ERROR");
        }
    }

    #[test]
    fn malformed_formulas_are_refused_when_written() {
        for text in ["", "1 +", "(1", "Frob(1)", "Left(\"a\")", "\"open", "[Duration", "Switch(True)", "1 2", "$"] {
            assert!(Formula::parse(text).is_err(), "{text} should not parse");
        }
    }

    #[test]
    fn string_functions_match_their_reference_values() {
        assert_eq!(num("Len(\"Project\")"), 7.0);
        assert_eq!(txt("Left(\"Project\", 3)"), "Pro");
        assert_eq!(txt("Right(\"Project\", 3)"), "ect");
        assert_eq!(txt("Mid(\"Project\", 2, 3)"), "roj");
        assert_eq!(txt("Mid(\"Project\", 4)"), "ject");
        assert_eq!(num("InStr(\"Project\", \"j\")"), 4.0);
        assert_eq!(num("InStr(5, \"abcabc\", \"b\")"), 5.0);
        assert_eq!(num("InStr(1, \"ABC\", \"b\", vbTextCompare)"), 2.0);
        assert_eq!(num("InStr(\"ABC\", \"z\")"), 0.0);
        assert_eq!(txt("LCase(\"AbC\") & UCase(\"d\")"), "abcD");
        assert_eq!(txt("\"[\" & Trim(\"  a  \") & \"]\""), "[a]");
        assert_eq!(txt("LTrim(\"  a \") & \"|\""), "a |");
        assert_eq!(txt("RTrim(\" a  \") & \"|\""), " a|");
        assert_eq!(txt("Replace(\"a-b-c\", \"-\", \"+\")"), "a+b+c");
        assert_eq!(txt("Replace(\"a-b-c\", \"-\", \"+\", 1, 1)"), "a+b-c");
        assert_eq!(txt("Replace(\"a-b-c\", \"-\", \"\", 3)"), "bc", "VBA's Replace drops what is before start");
        assert_eq!(txt("StrConv(\"hello wORLD\", vbProperCase)"), "Hello World");
        assert_eq!(txt("StrConv(\"abc\", 1)"), "ABC");
    }

    #[test]
    fn conversions_match_their_reference_values() {
        assert_eq!(txt("CStr(1.5)"), "1.5");
        assert_eq!(txt("CStr(0.1 + 0.2)"), "0.3");
        assert_eq!(num("CDbl(\"2.25\")"), 2.25);
        assert_eq!(eval("CBool(0)").unwrap(), Value::Bool(false));
        assert_eq!(eval("CBool(\"true\")").unwrap(), Value::Bool(true));
        assert_eq!(num("Val(\" 1 2 3abc\")"), 123.0);
        assert_eq!(num("Val(\"abc\")"), 0.0);
        assert_eq!(num("Val(\"2.5e2x\")"), 250.0);
        assert_eq!(eval("CDate(\"2026-03-01\")").unwrap(), Value::Date(at(2026, 3, 1, 0, 0)));
        assert_eq!(txt("CDate(46027.5)"), "1/5/2026 12:00:00 PM", "serial 46027 is 5 January 2026");
    }

    #[test]
    fn date_functions_match_their_reference_values() {
        assert_eq!(txt("Date()"), "1/14/2026");
        assert_eq!(txt("Now"), "1/14/2026 9:30:00 AM");
        assert_eq!(num("Year(#3/15/2026#) + Month(#3/15/2026#) + Day(#3/15/2026#)"), 2026.0 + 3.0 + 15.0);
        // 5 January 2026 is a Monday: 2 counting from Sunday, 1 from Monday.
        assert_eq!(num("Weekday(#1/5/2026#)"), 2.0);
        assert_eq!(num("Weekday(#1/5/2026#, vbMonday)"), 1.0);
        assert_eq!(num("Hour(#1/5/2026 2:15 PM#)"), 14.0);
        assert_eq!(num("Minute(#1/5/2026 2:15 PM#)"), 15.0);
        assert_eq!(txt("DateAdd(\"m\", 1, #1/31/2026#)"), "2/28/2026", "the day is clamped to the month");
        assert_eq!(txt("DateAdd(\"ww\", 2, #1/5/2026#)"), "1/19/2026");
        assert_eq!(txt("DateAdd(\"h\", -1, #1/5/2026#)"), "1/4/2026 11:00:00 PM");
        assert_eq!(num("DateDiff(\"yyyy\", #12/31/2025#, #1/1/2026#)"), 1.0, "boundaries, not years");
        assert_eq!(num("DateDiff(\"d\", #1/5/2026#, #1/19/2026#)"), 14.0);
        assert_eq!(num("DateDiff(\"m\", #1/31/2026#, #2/1/2026#)"), 1.0);
        // From Saturday 3rd to Sunday 4th crosses one Sunday.
        assert_eq!(num("DateDiff(\"ww\", #1/3/2026#, #1/4/2026#)"), 1.0);
        assert_eq!(num("DateDiff(\"w\", #1/3/2026#, #1/4/2026#)"), 0.0);
        assert_eq!(num("DatePart(\"q\", #8/1/2026#)"), 3.0);
        assert_eq!(num("DatePart(\"y\", #2/1/2026#)"), 32.0);
        // 1 January 2026 is a Thursday, so Sunday the 4th starts week 2.
        assert_eq!(num("DatePart(\"ww\", #1/4/2026#)"), 2.0);
        assert_eq!(txt("DateValue(\"2026-01-05 13:00\")"), "1/5/2026");
        assert_eq!(num("#1/9/2026# - #1/5/2026#"), 4.0);
        assert_eq!(txt("#1/5/2026# + 1.5"), "1/6/2026 12:00:00 PM");
    }

    #[test]
    fn project_date_functions_count_working_time() {
        // Friday 9 January 17:00 plus one working day is Monday 12 January 17:00.
        assert_eq!(txt("ProjDateAdd(#1/9/2026 5:00 PM#, \"1d\")"), "1/12/2026 5:00:00 PM");
        assert_eq!(txt("ProjDateAdd(#1/9/2026 8:00 AM#, 960)"), "1/12/2026 5:00:00 PM");
        // Back a day from Monday's close is Monday's start, not Friday's close.
        assert_eq!(txt("ProjDateSub(#1/12/2026 5:00 PM#, \"1d\")"), "1/12/2026 8:00:00 AM");
        assert_eq!(num("ProjDateDiff(#1/9/2026 8:00 AM#, #1/12/2026 5:00 PM#)"), 960.0);
        assert_eq!(num("ProjDateDiff([Start], [Finish])"), 960.0);
        assert_eq!(txt("ProjDateAdd([Start], 480, \"Standard\")"), "1/5/2026 5:00:00 PM");
        assert!(eval("ProjDateAdd([Start], 480, \"Lunar\")").is_err());
        assert_eq!(txt("ProjDurConv(2400, pjWeeks)"), "1 wk");
        assert_eq!(txt("ProjDurConv([Duration], pjDays)"), "2 days");
        assert_eq!(txt("ProjDurConv(720, pjDays)"), "1.5 days");
        assert_eq!(num("ProjDurValue(\"2d\")"), 960.0);
        assert_eq!(eval("ProjDateValue(\"NA\")").unwrap(), Value::NotAvailable);
    }

    #[test]
    fn format_follows_vba_named_and_custom_formats() {
        assert_eq!(txt("Format(1234.5, \"#,##0.00\")"), "1,234.50");
        assert_eq!(txt("Format(0.256, \"0.0%\")"), "25.6%");
        assert_eq!(txt("Format(2.5, \"0\")"), "3", "Format rounds half away from zero");
        assert_eq!(txt("Format(0.5, \"#.##\")"), ".5");
        assert_eq!(txt("Format(-1234.5, \"Currency\")"), "($1,234.50)");
        assert_eq!(txt("Format(3, \"Fixed\")"), "3.00");
        assert_eq!(txt("Format(0, \"Yes/No\")"), "No");
        assert_eq!(txt("Format(#1/5/2026 2:05 PM#, \"yyyy-mm-dd hh:mm\")"), "2026-01-05 14:05");
        assert_eq!(txt("Format(#1/5/2026#, \"Long Date\")"), "Monday, January 5, 2026");
        assert_eq!(txt("Format(#1/5/2026#, \"dd-mmm-yy\")"), "05-Jan-26");
        assert_eq!(txt("Format(#1/5/2026 2:05 PM#, \"h:nn AM/PM\")"), "2:05 PM");
        assert_eq!(txt("Format(\"x\")"), "x");
    }

    #[test]
    fn fields_read_in_projects_own_types() {
        // Durations are minutes, so a two day task reads as 960.
        assert_eq!(num("[Duration]"), 960.0);
        assert_eq!(num("[Duration] / 480"), 2.0);
        assert_eq!(num("[Cost] - [Baseline Cost]"), 200.0);
        assert_eq!(txt("[Name] & \" (\" & [Outline Number] & \")\""), "Dig (1.1)");
        assert_eq!(eval("[Summary]").unwrap(), Value::Bool(false));
        assert_eq!(eval_on(&plan(), 0, "[Summary]").unwrap(), Value::Bool(true));
        assert_eq!(num("[ID]"), 2.0);
        assert_eq!(num("[% Complete]"), 0.0);
        assert_eq!(eval("[start]").unwrap(), Value::Date(at(2026, 1, 5, 8, 0)), "names ignore case");
        // A date that is not set is NA, which sorts after every real one.
        assert_eq!(eval("[Deadline]").unwrap(), Value::NotAvailable);
        assert_eq!(eval("[Deadline] > [Finish]").unwrap(), Value::Bool(true));
        assert_eq!(eval("[Deadline] = ProjDateValue(\"NA\")").unwrap(), Value::Bool(true));
        assert!(eval("[No Such Field]").is_err());
    }

    #[test]
    fn every_listed_task_field_can_be_read() {
        let project = plan();
        for name in TASK_FIELDS {
            assert!(task_field(&project, 1, name).is_some(), "[{name}] is listed but not read");
        }
    }

    #[test]
    fn fields_without_a_typed_reading_come_from_the_column_catalogue() {
        assert_eq!(txt("[Task Mode]"), "Auto Scheduled");
    }

    #[test]
    fn custom_fields_are_read_by_slot_or_by_the_name_they_were_given() {
        let mut project = plan();
        let slot = Slot::new(CustomKind::Number, 1);
        let mut field = CustomField::new(slot);
        field.title = "Risk".into();
        project.custom_fields.insert(slot, field);
        project.tasks[1].custom.insert(slot, "4".into());
        project.tasks[1].custom.insert(Slot::new(CustomKind::Duration, 2), "3d".into());
        project.tasks[1].custom.insert(Slot::new(CustomKind::Flag, 1), "Yes".into());
        assert_eq!(eval_on(&project, 1, "[Risk] * 2").unwrap(), Value::Number(8.0));
        assert_eq!(eval_on(&project, 1, "[Number1]").unwrap(), Value::Number(4.0));
        assert_eq!(eval_on(&project, 1, "[Duration2]").unwrap(), Value::Number(1440.0));
        assert_eq!(eval_on(&project, 1, "[Flag1]").unwrap(), Value::Bool(true));
        assert_eq!(eval_on(&project, 1, "[Date3]").unwrap(), Value::NotAvailable);
        assert!(eval_on(&project, 1, "[Number21]").is_err(), "there are only twenty");
    }

    #[test]
    fn validation_refuses_fields_a_task_does_not_have() {
        let project = plan();
        assert!(validate(&project, "[Cost] - [Baseline Cost]").is_ok());
        assert!(validate(&project, "[Text30] & [Outline Code10] & [Task Mode]").is_ok());
        let refused = validate(&project, "[Cost] - [Budget]").unwrap_err();
        assert!(refused.message.contains("Budget"));
        assert_eq!(
            Formula::parse("[A] + Len([B])").unwrap().fields(),
            vec!["A", "B"],
        );
    }

    fn formula_field(project: &mut Project, slot: Slot, formula: &str, rollup: Rollup) {
        let mut field = CustomField::new(slot);
        field.formula = formula.into();
        field.rollup = rollup;
        project.custom_fields.insert(slot, field);
    }

    #[test]
    fn a_formula_field_shows_its_result_in_the_fields_own_type() {
        let mut project = plan();
        let cost = Slot::new(CustomKind::Cost, 1);
        let days = Slot::new(CustomKind::Number, 1);
        let late = Slot::new(CustomKind::Flag, 1);
        let due = Slot::new(CustomKind::Date, 1);
        let span = Slot::new(CustomKind::Duration, 1);
        formula_field(&mut project, cost, "[Cost] - [Baseline Cost]", Rollup::None);
        formula_field(&mut project, days, "[Duration] / 480 / 3", Rollup::None);
        formula_field(&mut project, late, "[Finish] > #1/6/2026#", Rollup::None);
        formula_field(&mut project, due, "ProjDateAdd([Finish], \"1d\")", Rollup::None);
        formula_field(&mut project, span, "[Duration] * 2", Rollup::None);
        assert_eq!(custom_cell(&project, 1, cost, "%d/%m/%Y"), "$200.00");
        assert_eq!(custom_cell(&project, 1, days, "%d/%m/%Y"), "0.67");
        assert_eq!(custom_cell(&project, 1, late, "%d/%m/%Y"), "Yes");
        assert_eq!(custom_cell(&project, 1, due, "%d/%m/%Y"), "07/01/2026");
        assert_eq!(custom_cell(&project, 1, span, "%d/%m/%Y"), "4 days");
    }

    #[test]
    fn a_failing_formula_shows_error_in_its_cell() {
        let mut project = plan();
        let slot = Slot::new(CustomKind::Number, 2);
        formula_field(&mut project, slot, "[Cost] / [Fixed Cost]", Rollup::None);
        assert_eq!(custom_cell(&project, 1, slot, "%F"), ERROR_TEXT);
    }

    #[test]
    fn a_field_that_reads_itself_is_an_error_not_a_hang() {
        let mut project = plan();
        let slot = Slot::new(CustomKind::Number, 3);
        formula_field(&mut project, slot, "[Number3] + 1", Rollup::None);
        assert_eq!(custom_cell(&project, 1, slot, "%F"), ERROR_TEXT);
    }

    #[test]
    fn a_field_without_a_formula_shows_what_it_always_has() {
        let mut project = plan();
        let slot = Slot::new(CustomKind::Text, 1);
        project.tasks[1].custom.insert(slot, "typed".into());
        assert_eq!(custom_cell(&project, 1, slot, "%F"), "typed");
    }

    #[test]
    fn summary_rows_roll_up_or_use_the_formula_as_chosen() {
        let mut project = plan();
        let slot = Slot::new(CustomKind::Cost, 2);
        formula_field(&mut project, slot, "[Cost] * 2", Rollup::Sum);
        // The summary's own cost is not set, so only a rollup gives an answer.
        assert_eq!(custom_cell(&project, 0, slot, "%F"), "$4000.00");

        project.tasks[0].scheduled.cost = 2000.0;
        project.custom_fields.get_mut(&slot).unwrap().rollup = Rollup::Formula;
        assert_eq!(custom_cell(&project, 0, slot, "%F"), "$4000.00");

        project.custom_fields.get_mut(&slot).unwrap().rollup = Rollup::Max;
        assert_eq!(custom_cell(&project, 0, slot, "%F"), "$2400.00");

        project.custom_fields.get_mut(&slot).unwrap().rollup = Rollup::Count;
        assert_eq!(custom_cell(&project, 0, slot, "%F"), "2");

        project.custom_fields.get_mut(&slot).unwrap().rollup = Rollup::None;
        assert_eq!(custom_cell(&project, 0, slot, "%F"), "", "nothing typed, nothing shown");

        let average = Slot::new(CustomKind::Number, 4);
        formula_field(&mut project, average, "[Duration] / 480", Rollup::Average);
        assert_eq!(custom_cell(&project, 0, average, "%F"), "2.5");
    }

    fn indicator(test: Test, against: &str, glyph: &str) -> Indicator {
        Indicator { test, against: against.into(), glyph: glyph.into(), meaning: String::new() }
    }

    #[test]
    fn indicators_test_the_worked_out_value_per_kind_of_row() {
        let mut project = plan();
        let slot = Slot::new(CustomKind::Number, 5);
        formula_field(&mut project, slot, "[Cost] / 100", Rollup::Sum);
        let field = project.custom_fields.get_mut(&slot).unwrap();
        field.indicators = vec![indicator(Test::GreaterThan, "10", "red"), indicator(Test::IsAnyValue, "", "green")];
        field.summary_indicators = Some(vec![indicator(Test::Within, "15,25", "amber")]);

        let glyph = |project: &Project, index| indicator_cell(project, index, slot).map(|i| i.glyph);
        assert_eq!(glyph(&project, 1).as_deref(), Some("red"), "12 is over 10");
        assert_eq!(glyph(&project, 2).as_deref(), Some("green"), "8 falls to the catch-all");
        assert_eq!(glyph(&project, 0).as_deref(), Some("amber"), "the summary's 20 is within 15 to 25");

        // Without its own criteria the summary row inherits the task ones.
        project.custom_fields.get_mut(&slot).unwrap().summary_indicators = None;
        assert_eq!(glyph(&project, 0).as_deref(), Some("red"));
    }

    #[test]
    fn an_indicator_can_compare_against_another_field() {
        let mut project = plan();
        let slot = Slot::new(CustomKind::Finish, 1);
        formula_field(&mut project, slot, "[Finish]", Rollup::None);
        project.custom_fields.get_mut(&slot).unwrap().indicators =
            vec![indicator(Test::GreaterThan, "[Baseline Finish]", "late")];
        project.tasks[1].scheduled.finish = at(2026, 1, 8, 17, 0);
        assert_eq!(indicator_cell(&project, 1, slot).map(|i| i.glyph).as_deref(), Some("late"));
        project.tasks[1].scheduled.finish = at(2026, 1, 6, 17, 0);
        assert_eq!(indicator_cell(&project, 1, slot), None);
    }

    #[test]
    fn resource_rows_read_resource_fields() {
        let mut project = plan();
        let id = project.add_resource("Ada Lovelace");
        let index = project.resources.iter().position(|r| r.id == id).unwrap();
        project.resources[index].standard_rate = 50.0;
        let context = Context::resource(&project, index);
        let read = |text: &str| Formula::parse(text).unwrap().evaluate(&context);
        assert_eq!(read("[Initials] & \"-\" & [Standard Rate] * 8").unwrap(), Value::Text("AL-400".into()));
        assert_eq!(read("ProjDateAdd(#1/5/2026 8:00 AM#, 480)").unwrap(), Value::Date(at(2026, 1, 5, 17, 0)));
        assert!(read("[Duration]").is_err(), "a resource has no duration");
    }
}
