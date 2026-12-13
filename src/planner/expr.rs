//! The evaluator behind choice model formulas.
//!
//! Formulas are written in the form described in [`super::formula`]. This
//! module holds what they are read into and worked out by: arithmetic that
//! lines lists and columns up as in a table (zones down, alternatives
//! across), comparisons, logic, and the values a formula can name.
//!
//! It also reads the form the Python package uses, where utilities are
//! Python expressions such as
//!
//! ```text
//! [0, -1] + (np.array([0, 2]) * (person.attributes['subpopulation'] == 'poor'))
//!     + ([-0.05, -0.07] * od['time', person.home.area]) + (0.4 * np.log(zones['jobs']))
//! ```
//!
//! so that existing models can be brought over: [`Expression::from_python`]
//! evaluates one as it stands, and [`super::formula::from_python`] rewrites
//! it as a formula. Both forms become the same tree, so they give the same
//! numbers.
use super::od::OD;
use super::zones::Zones;
use crate::activity::Activity;
use crate::core::{Household, Person};
use crate::error::{PamError, Result};
use crate::location::Location;
use crate::value::{Attributes, Value};

/// A numeric array of one or two dimensions.
#[derive(Debug, Clone, PartialEq)]
pub struct Arr {
    /// The size of each dimension.
    pub shape: Vec<usize>,
    /// The values, row by row.
    pub data: Vec<f64>,
}

impl Arr {
    fn rc(&self) -> (usize, usize) {
        match self.shape.len() {
            1 => (1, self.shape[0]),
            _ => (self.shape[0], self.shape[1]),
        }
    }
}

/// A runtime value.
#[derive(Debug, Clone)]
pub enum Val<'a> {
    /// Python's `None`.
    None,
    /// True or false.
    Bool(bool),
    /// A number.
    Num(f64),
    /// Text.
    Str(String),
    /// A numeric array.
    Arr(Arr),
    /// A list of values.
    List(Vec<Val<'a>>),
    /// A bare `:` in a subscript, meaning everything along that dimension.
    Slice,
    /// The person being planned for.
    Person(&'a Person),
    /// Their household.
    Hh(&'a Household),
    /// The activity being located.
    Act(&'a Activity),
    /// The origin-destination data (travel times, distances and the like).
    Od(&'a OD),
    /// The zones data.
    Zones(&'a Zones),
    /// The attributes of a person or household.
    Attrs(&'a Attributes),
    /// A location.
    Location(Location),
    /// The `np` namespace, for calls such as `np.exp`.
    Np,
    /// A function or method, by name, waiting to be called.
    Func(String),
}

/// Names available to an expression.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    /// The household, if there is one in scope.
    pub hh: Option<&'a Household>,
    /// The person, if there is one in scope.
    pub person: Option<&'a Person>,
    /// The activity, if there is one in scope.
    pub act: Option<&'a Activity>,
    /// Origin-destination data, if supplied.
    pub od: Option<&'a OD>,
    /// Zones data, if supplied.
    pub zones: Option<&'a Zones>,
    /// Current mode (mode specific utility expressions only).
    pub mode: Option<&'a str>,
    /// Zone columns are column vectors `(n, 1)`; false gives flat `(n,)` arrays.
    pub zone_columns: bool,
    /// Index of the activity among the person's activities.
    pub i: Option<usize>,
    /// The activity the chain of stops starts at, where a stop on the way is being located.
    pub start: Option<&'a Activity>,
    /// The activity the person comes from, where a stop on the way is being located.
    pub previous: Option<&'a Activity>,
    /// The activity that ends the chain of stops, where a stop on the way is being located.
    pub anchor: Option<&'a Activity>,
    /// The mode of the last leg of the chain of stops, into the anchor.
    pub last_mode: Option<&'a str>,
    /// Which stop of its chain is being located, from 1.
    pub stop_number: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Tok {
    Num(f64),
    Str(String),
    Name(String),
    Op(&'static str),
}

const OPS: [&str; 25] = [
    "**", "//", "==", "!=", "<=", ">=", "+", "-", "*", "/", "%", "<", ">", "(", ")", "[", "]", ",", ".", ":", "&", "|",
    "~", "{", "^",
];

pub(super) fn tokenise(src: &str) -> Result<Vec<Tok>> {
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() || c == '\\' {
            i += 1;
        } else if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_digit()
                    || chars[i] == '.'
                    || chars[i] == '_'
                    || ((chars[i] == 'e' || chars[i] == 'E')
                        && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit() || *d == '-' || *d == '+'))
                    || ((chars[i] == '-' || chars[i] == '+')
                        && i > start
                        && (chars[i - 1] == 'e' || chars[i - 1] == 'E')))
            {
                i += 1;
            }
            let text: String = chars[start..i].iter().filter(|c| **c != '_').collect();
            out.push(Tok::Num(text.parse().map_err(|_| PamError::InvalidValue(format!("invalid number '{text}'")))?));
        } else if c == '\'' || c == '"' {
            let mut s = String::new();
            i += 1;
            while i < chars.len() && chars[i] != c {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 1;
                }
                s.push(chars[i]);
                i += 1;
            }
            if i >= chars.len() {
                return Err(PamError::InvalidValue("unterminated string in expression".into()));
            }
            i += 1;
            out.push(Tok::Str(s));
        } else if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Tok::Name(chars[start..i].iter().collect()));
        } else {
            let rest: String = chars[i..chars.len().min(i + 2)].iter().collect();
            let op = OPS
                .iter()
                .find(|o| rest.starts_with(**o))
                .ok_or_else(|| PamError::InvalidValue(format!("unexpected character '{c}' in expression")))?;
            out.push(Tok::Op(op));
            i += op.len();
        }
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub(super) enum Expr {
    Num(f64),
    Str(String),
    Name(String),
    List(Vec<Expr>),
    Slice,
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Bin(&'static str, Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Attr(Box<Expr>, String),
    Index(Box<Expr>, Vec<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    IfElse(Box<Expr>, Box<Expr>, Box<Expr>),
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Some(Tok::Op(o)) if *o == op)
    }
    fn is_name(&self, name: &str) -> bool {
        matches!(self.peek(), Some(Tok::Name(n)) if n == name)
    }
    fn eat_op(&mut self, op: &str) -> bool {
        if self.is_op(op) {
            self.pos += 1;
            return true;
        }
        false
    }
    fn eat_name(&mut self, name: &str) -> bool {
        if self.is_name(name) {
            self.pos += 1;
            return true;
        }
        false
    }
    fn expect(&mut self, op: &str) -> Result<()> {
        if self.eat_op(op) { Ok(()) } else { Err(PamError::InvalidValue(format!("expected '{op}' in expression"))) }
    }
    fn ternary(&mut self) -> Result<Expr> {
        let a = self.or()?;
        if self.eat_name("if") {
            let cond = self.or()?;
            if !self.eat_name("else") {
                return Err(PamError::InvalidValue("expected 'else' in expression".into()));
            }
            let b = self.ternary()?;
            return Ok(Expr::IfElse(Box::new(cond), Box::new(a), Box::new(b)));
        }
        Ok(a)
    }
    fn or(&mut self) -> Result<Expr> {
        let mut a = self.and()?;
        while self.eat_name("or") {
            a = Expr::Or(Box::new(a), Box::new(self.and()?));
        }
        Ok(a)
    }
    fn and(&mut self) -> Result<Expr> {
        let mut a = self.not()?;
        while self.eat_name("and") {
            a = Expr::And(Box::new(a), Box::new(self.not()?));
        }
        Ok(a)
    }
    fn not(&mut self) -> Result<Expr> {
        if self.eat_name("not") {
            return Ok(Expr::Not(Box::new(self.not()?)));
        }
        self.comparison()
    }
    fn comparison(&mut self) -> Result<Expr> {
        let mut left = self.bitor()?;
        let mut result: Option<Expr> = None;
        loop {
            let op: &'static str = if self.eat_op("==") {
                "=="
            } else if self.eat_op("!=") {
                "!="
            } else if self.eat_op("<=") {
                "<="
            } else if self.eat_op(">=") {
                ">="
            } else if self.eat_op("<") {
                "<"
            } else if self.eat_op(">") {
                ">"
            } else if self.eat_name("in") {
                "in"
            } else if self.is_name("not") && matches!(self.toks.get(self.pos + 1), Some(Tok::Name(n)) if n == "in") {
                self.pos += 2;
                "not in"
            } else if self.eat_name("is") {
                if self.eat_name("not") { "!=" } else { "==" }
            } else {
                break;
            };
            let right = self.bitor()?;
            let cmp = Expr::Bin(op, Box::new(left.clone()), Box::new(right.clone()));
            result = Some(match result {
                None => cmp,
                Some(r) => Expr::And(Box::new(r), Box::new(cmp)),
            });
            left = right;
        }
        Ok(result.unwrap_or(left))
    }
    fn bitor(&mut self) -> Result<Expr> {
        let mut a = self.bitand()?;
        while self.eat_op("|") {
            a = Expr::Bin("|", Box::new(a), Box::new(self.bitand()?));
        }
        Ok(a)
    }
    fn bitand(&mut self) -> Result<Expr> {
        let mut a = self.sum()?;
        while self.eat_op("&") {
            a = Expr::Bin("&", Box::new(a), Box::new(self.sum()?));
        }
        Ok(a)
    }
    fn sum(&mut self) -> Result<Expr> {
        let mut a = self.term()?;
        loop {
            let op = if self.eat_op("+") {
                "+"
            } else if self.eat_op("-") {
                "-"
            } else {
                break;
            };
            a = Expr::Bin(op, Box::new(a), Box::new(self.term()?));
        }
        Ok(a)
    }
    fn term(&mut self) -> Result<Expr> {
        let mut a = self.unary()?;
        loop {
            let op = if self.eat_op("*") {
                "*"
            } else if self.eat_op("//") {
                "//"
            } else if self.eat_op("/") {
                "/"
            } else if self.eat_op("%") {
                "%"
            } else {
                break;
            };
            a = Expr::Bin(op, Box::new(a), Box::new(self.unary()?));
        }
        Ok(a)
    }
    fn unary(&mut self) -> Result<Expr> {
        if self.eat_op("-") {
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        if self.eat_op("+") {
            return self.unary();
        }
        if self.eat_op("~") {
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        self.power()
    }
    fn power(&mut self) -> Result<Expr> {
        let base = self.postfix()?;
        if self.eat_op("**") {
            let exp = self.unary()?;
            return Ok(Expr::Bin("**", Box::new(base), Box::new(exp)));
        }
        Ok(base)
    }
    fn args(&mut self, close: &str) -> Result<Vec<Expr>> {
        let mut out = Vec::new();
        while !self.is_op(close) {
            if self.eat_op(":") {
                out.push(Expr::Slice);
            } else {
                out.push(self.ternary()?);
            }
            if !self.eat_op(",") {
                break;
            }
        }
        self.expect(close)?;
        Ok(out)
    }
    fn postfix(&mut self) -> Result<Expr> {
        let mut e = self.atom()?;
        loop {
            if self.eat_op(".") {
                match self.peek().cloned() {
                    Some(Tok::Name(n)) => {
                        self.pos += 1;
                        e = Expr::Attr(Box::new(e), n);
                    }
                    _ => return Err(PamError::InvalidValue("expected attribute name after '.'".into())),
                }
            } else if self.eat_op("[") {
                e = Expr::Index(Box::new(e), self.args("]")?);
            } else if self.eat_op("(") {
                e = Expr::Call(Box::new(e), self.args(")")?);
            } else {
                return Ok(e);
            }
        }
    }
    fn atom(&mut self) -> Result<Expr> {
        match self.peek().cloned() {
            Some(Tok::Num(n)) => {
                self.pos += 1;
                Ok(Expr::Num(n))
            }
            Some(Tok::Str(s)) => {
                self.pos += 1;
                Ok(Expr::Str(s))
            }
            Some(Tok::Name(n)) => {
                self.pos += 1;
                Ok(Expr::Name(n))
            }
            Some(Tok::Op("(")) => {
                self.pos += 1;
                let items = self.args(")")?;
                if items.len() == 1 { Ok(items.into_iter().next().unwrap()) } else { Ok(Expr::List(items)) }
            }
            Some(Tok::Op("[")) => {
                self.pos += 1;
                Ok(Expr::List(self.args("]")?))
            }
            other => Err(PamError::InvalidValue(format!("unexpected token {other:?} in expression"))),
        }
    }
}

/// A parsed expression, ready to be evaluated many times.
#[derive(Debug, Clone)]
pub struct Expression {
    source: String,
    ast: Expr,
}

impl Expression {
    /// Parse the text of an expression. The expression is checked here, so mistakes are reported
    /// before any person is evaluated.
    ///
    /// This reads the Python form; [`super::formula`] is the native one.
    pub fn from_python(source: &str) -> Result<Expression> {
        Ok(Expression { source: source.to_string(), ast: python_ast(source)? })
    }
    /// An expression from a syntax tree built elsewhere in the planner.
    pub(super) fn from_ast(source: &str, ast: Expr) -> Expression {
        Expression { source: source.to_string(), ast }
    }
}

/// The syntax tree of a Python form expression.
pub(super) fn python_ast(source: &str) -> Result<Expr> {
    let toks = tokenise(source)?;
    let mut p = Parser { toks, pos: 0 };
    let ast = p.ternary()?;
    if p.pos != p.toks.len() {
        return Err(PamError::InvalidValue(format!("unexpected trailing input in expression: {source}")));
    }
    Ok(ast)
}

/// Collect the measures read from `od` under `e`. False if one of them cannot be told.
fn od_measures(e: &Expr, found: &mut Vec<String>) -> bool {
    match e {
        Expr::Num(_) | Expr::Str(_) | Expr::Slice => true,
        // `od` by itself, not subscripted: what is read from it cannot be told
        Expr::Name(n) => n != "od",
        Expr::List(items) => {
            let mut known = true;
            for i in items {
                known = od_measures(i, found) && known;
            }
            known
        }
        Expr::Neg(a) | Expr::Not(a) => od_measures(a, found),
        Expr::Bin(_, a, b) | Expr::And(a, b) | Expr::Or(a, b) => {
            let (a, b) = (od_measures(a, found), od_measures(b, found));
            a && b
        }
        Expr::Attr(a, _) => od_measures(a, found),
        Expr::Index(of, index) => {
            let mut known = true;
            if matches!(of.as_ref(), Expr::Name(n) if n == "od") {
                // od[('time', zone)] and od['time', zone] are the same
                let first = match index.first() {
                    Some(Expr::List(items)) if index.len() == 1 => items.first(),
                    other => other,
                };
                match first {
                    Some(Expr::Str(measure)) => {
                        if !found.contains(measure) {
                            found.push(measure.clone());
                        }
                    }
                    _ => known = false,
                }
            } else {
                known = od_measures(of, found);
            }
            for i in index {
                known = od_measures(i, found) && known;
            }
            known
        }
        Expr::Call(f, args) => {
            let mut known = od_measures(f, found);
            for a in args {
                known = od_measures(a, found) && known;
            }
            known
        }
        Expr::IfElse(a, b, c) => {
            let (a, b, c) = (od_measures(a, found), od_measures(b, found), od_measures(c, found));
            a && b && c
        }
    }
}

impl Expression {
    /// Parse a formula in the native form (see [`super::formula`]).
    pub fn parse(source: &str) -> Result<Expression> {
        super::formula::parse(source)
    }
    /// The text the expression was parsed from.
    pub fn source(&self) -> &str {
        &self.source
    }
    /// The travel data measures the expression reads, such as `time` and `cost`, in the
    /// order they first appear. `None` if that cannot be told from the text, because a
    /// measure is named by something worked out when the expression is evaluated; a caller
    /// then has to assume it may read any of them.
    pub fn od_measures(&self) -> Option<Vec<String>> {
        let mut found = Vec::new();
        od_measures(&self.ast, &mut found).then_some(found)
    }
    /// Work out the value of the expression for the names in `ctx`.
    pub fn eval<'a>(&self, ctx: &Context<'a>) -> Result<Val<'a>> {
        eval(&self.ast, ctx)
    }
    /// Evaluate to a boolean (Python truthiness).
    pub fn eval_bool(&self, ctx: &Context) -> Result<bool> {
        truthy(&self.eval(ctx)?)
    }
}

fn from_value<'a>(v: &Value) -> Val<'a> {
    match v {
        Value::Null => Val::None,
        Value::Bool(b) => Val::Bool(*b),
        Value::Int(i) => Val::Num(*i as f64),
        Value::Float(f) => Val::Num(*f),
        Value::Str(s) => Val::Str(s.clone()),
        Value::Map(_) => Val::Str(v.to_text()),
    }
}

fn opt_str<'a>(s: Option<crate::sym::Sym>) -> Val<'a> {
    match s {
        Some(s) => Val::Str(s.to_string()),
        None => Val::None,
    }
}

fn truthy(v: &Val) -> Result<bool> {
    Ok(match v {
        Val::None => false,
        Val::Bool(b) => *b,
        Val::Num(n) => *n != 0.0,
        Val::Str(s) => !s.is_empty(),
        Val::List(l) => !l.is_empty(),
        Val::Arr(a) if a.data.len() == 1 => a.data[0] != 0.0,
        Val::Arr(_) => {
            return Err(PamError::InvalidValue(
                "The truth value of an array with more than one element is ambiguous".into(),
            ));
        }
        _ => true,
    })
}

fn to_arr(v: &Val) -> Result<Option<Arr>> {
    Ok(match v {
        Val::Arr(a) => Some(a.clone()),
        Val::List(items) => {
            let mut data = Vec::new();
            let mut cols: Option<usize> = None;
            let mut nested = false;
            for it in items {
                match it {
                    Val::Num(n) => data.push(*n),
                    Val::Bool(b) => data.push(*b as i64 as f64),
                    Val::List(_) | Val::Arr(_) => {
                        let inner = to_arr(it)?.unwrap();
                        if inner.shape.len() != 1 || cols.is_some_and(|c| c != inner.data.len()) {
                            return Err(PamError::InvalidValue("ragged nested list in expression".into()));
                        }
                        cols = Some(inner.data.len());
                        nested = true;
                        data.extend(inner.data);
                    }
                    _ => return Err(PamError::WrongKind("list in arithmetic must contain numbers".into())),
                }
            }
            Some(if nested {
                Arr { shape: vec![items.len(), cols.unwrap_or(0)], data }
            } else {
                Arr { shape: vec![data.len()], data }
            })
        }
        _ => None,
    })
}

fn num(v: &Val) -> Option<f64> {
    match v {
        Val::Num(n) => Some(*n),
        Val::Bool(b) => Some(*b as i64 as f64),
        _ => None,
    }
}

fn broadcast(a: &Arr, b: &Arr, f: &dyn Fn(f64, f64) -> f64) -> Result<Arr> {
    let ((ar, ac), (br, bc)) = (a.rc(), b.rc());
    let rows = if ar == br || br == 1 {
        ar
    } else if ar == 1 {
        br
    } else {
        0
    };
    let cols = if ac == bc || bc == 1 {
        ac
    } else if ac == 1 {
        bc
    } else {
        0
    };
    if (rows == 0 && !(ar == 0 || br == 0)) || (cols == 0 && !(ac == 0 || bc == 0)) {
        return Err(PamError::InvalidValue(format!(
            "operands could not be broadcast together with shapes {:?} {:?}",
            a.shape, b.shape
        )));
    }
    let mut data = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for c in 0..cols {
            let x = a.data[(if ar == 1 { 0 } else { r }) * ac + if ac == 1 { 0 } else { c }];
            let y = b.data[(if br == 1 { 0 } else { r }) * bc + if bc == 1 { 0 } else { c }];
            data.push(f(x, y));
        }
    }
    let shape = if a.shape.len() == 1 && b.shape.len() == 1 { vec![cols] } else { vec![rows, cols] };
    Ok(Arr { shape, data })
}

fn numeric<'a>(a: &Val<'a>, b: &Val<'a>, f: &dyn Fn(f64, f64) -> f64, what: &str) -> Result<Val<'a>> {
    if let (Some(x), Some(y)) = (num(a), num(b)) {
        return Ok(Val::Num(f(x, y)));
    }
    let scalar = |x: f64| Arr { shape: vec![1], data: vec![x] };
    let left = match num(a) {
        Some(x) => Some((scalar(x), true)),
        None => to_arr(a)?.map(|x| (x, false)),
    };
    let right = match num(b) {
        Some(x) => Some((scalar(x), true)),
        None => to_arr(b)?.map(|x| (x, false)),
    };
    match (left, right) {
        (Some((x, xs)), Some((y, ys))) => {
            let mut out = broadcast(&x, &y, f)?;
            // a scalar operand does not add a dimension
            if xs {
                out.shape = y.shape.clone();
            } else if ys {
                out.shape = x.shape.clone();
            }
            Ok(Val::Arr(out))
        }
        _ => Err(PamError::WrongKind(format!("unsupported operand types for {what}"))),
    }
}

fn equals(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::None, Val::None) => true,
        (Val::Str(x), Val::Str(y)) => x == y,
        (Val::List(x), Val::List(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| equals(p, q)),
        _ => match (num(a), num(b)) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        },
    }
}

fn b2f(b: bool) -> f64 {
    b as i64 as f64
}

fn binary<'a>(op: &str, a: Val<'a>, b: Val<'a>) -> Result<Val<'a>> {
    let has_arr = matches!(a, Val::Arr(_)) || matches!(b, Val::Arr(_));
    match op {
        "+" => match (&a, &b) {
            (Val::Str(x), Val::Str(y)) => Ok(Val::Str(format!("{x}{y}"))),
            (Val::List(x), Val::List(y)) => Ok(Val::List(x.iter().chain(y.iter()).cloned().collect())),
            _ => numeric(&a, &b, &|x, y| x + y, "+"),
        },
        "-" => numeric(&a, &b, &|x, y| x - y, "-"),
        "*" => numeric(&a, &b, &|x, y| x * y, "*"),
        "/" => numeric(&a, &b, &|x, y| x / y, "/"),
        "//" => numeric(&a, &b, &|x, y| (x / y).floor(), "//"),
        "%" => numeric(&a, &b, &|x, y| x - y * (x / y).floor(), "%"),
        "**" => numeric(&a, &b, &|x, y| x.powf(y), "**"),
        "&" => numeric(&a, &b, &|x, y| b2f(x != 0.0 && y != 0.0), "&").map(boolish),
        "|" => numeric(&a, &b, &|x, y| b2f(x != 0.0 || y != 0.0), "|").map(boolish),
        "==" | "!=" => {
            if has_arr {
                let r = match (&a, &b) {
                    (Val::Str(_), _) | (_, Val::Str(_)) | (Val::None, _) | (_, Val::None) => Val::Bool(false),
                    _ => numeric(&a, &b, &|x, y| b2f(x == y), "==")?,
                };
                return Ok(if op == "==" { r } else { negate(r)? });
            }
            let eq = equals(&a, &b);
            Ok(Val::Bool(if op == "==" { eq } else { !eq }))
        }
        "<" | "<=" | ">" | ">=" => {
            if let (Val::Str(x), Val::Str(y)) = (&a, &b) {
                return Ok(Val::Bool(match op {
                    "<" => x < y,
                    "<=" => x <= y,
                    ">" => x > y,
                    _ => x >= y,
                }));
            }
            let f: &dyn Fn(f64, f64) -> f64 = match op {
                "<" => &|x, y| b2f(x < y),
                "<=" => &|x, y| b2f(x <= y),
                ">" => &|x, y| b2f(x > y),
                _ => &|x, y| b2f(x >= y),
            };
            numeric(&a, &b, f, op).map(boolish)
        }
        "in" | "not in" => {
            let found = match &b {
                Val::List(items) => items.iter().any(|x| equals(&a, x)),
                Val::Str(s) => matches!(&a, Val::Str(x) if s.contains(x.as_str())),
                Val::Attrs(m) => matches!(&a, Val::Str(k) if m.contains_key(k)),
                Val::Arr(arr) => num(&a).is_some_and(|x| arr.data.contains(&x)),
                _ => return Err(PamError::WrongKind("argument of 'in' is not iterable".into())),
            };
            Ok(Val::Bool(if op == "in" { found } else { !found }))
        }
        other => Err(PamError::InvalidValue(format!("unsupported operator '{other}'"))),
    }
}

/// True for an array of more than one value, where "and", "or" and "if"
/// work value by value.
fn is_array(v: &Val) -> bool {
    matches!(v, Val::Arr(a) if a.data.len() != 1)
}

fn boolish(v: Val) -> Val {
    match v {
        Val::Num(n) => Val::Bool(n != 0.0),
        other => other,
    }
}

fn negate(v: Val) -> Result<Val> {
    Ok(match v {
        Val::Arr(mut a) => {
            a.data.iter_mut().for_each(|x| *x = b2f(*x == 0.0));
            Val::Arr(a)
        }
        other => Val::Bool(!truthy(&other)?),
    })
}

fn map_num<'a>(v: &Val<'a>, f: &dyn Fn(f64) -> f64) -> Result<Val<'a>> {
    if let Some(x) = num(v) {
        return Ok(Val::Num(f(x)));
    }
    match to_arr(v)? {
        Some(mut a) => {
            a.data.iter_mut().for_each(|x| *x = f(*x));
            Ok(Val::Arr(a))
        }
        None => Err(PamError::WrongKind("expected a number or array".into())),
    }
}

fn call<'a>(name: &str, args: Vec<Val<'a>>) -> Result<Val<'a>> {
    let arg = |i: usize| args.get(i).ok_or_else(|| PamError::WrongKind(format!("{name}() missing argument {}", i + 1)));
    let unary: Option<&dyn Fn(f64) -> f64> = match name {
        "np.log" | "math.log" | "log" => Some(&|x: f64| x.ln()),
        "np.log1p" => Some(&|x: f64| x.ln_1p()),
        "np.log10" => Some(&|x: f64| x.log10()),
        "np.exp" | "math.exp" | "exp" => Some(&|x: f64| x.exp()),
        "np.sqrt" | "math.sqrt" | "sqrt" => Some(&|x: f64| x.sqrt()),
        "np.abs" | "np.absolute" | "abs" => Some(&|x: f64| x.abs()),
        "np.floor" => Some(&|x: f64| x.floor()),
        "np.ceil" => Some(&|x: f64| x.ceil()),
        "float" | "int" if matches!(args.first(), Some(Val::Num(_)) | Some(Val::Bool(_))) => {
            if name == "int" {
                Some(&|x: f64| x.trunc())
            } else {
                Some(&|x: f64| x)
            }
        }
        _ => None,
    };
    if let Some(f) = unary {
        return map_num(arg(0)?, f);
    }
    match name {
        "np.array" | "np.asarray" | "list" => match to_arr(arg(0)?)? {
            Some(a) => Ok(Val::Arr(a)),
            None => Ok(arg(0)?.clone()),
        },
        "np.power" => numeric(arg(0)?, arg(1)?, &|x, y| x.powf(y), name),
        "np.minimum" => numeric(arg(0)?, arg(1)?, &|x, y| x.min(y), name),
        "np.maximum" => numeric(arg(0)?, arg(1)?, &|x, y| x.max(y), name),
        "min" | "max" => {
            let items: Vec<f64> = if args.len() == 1 {
                to_arr(arg(0)?)?.map(|a| a.data).unwrap_or_default()
            } else {
                args.iter().filter_map(num).collect()
            };
            let init = if name == "min" { f64::INFINITY } else { f64::NEG_INFINITY };
            Ok(Val::Num(items.into_iter().fold(init, |a, b| if name == "min" { a.min(b) } else { a.max(b) })))
        }
        "np.where" => {
            let cond = numeric(arg(0)?, &Val::Num(0.0), &|x, _| x, name)?;
            let picked_a = numeric(&cond, arg(1)?, &|c, x| if c != 0.0 { x } else { f64::NAN }, name)?;
            let picked_b = numeric(&cond, arg(2)?, &|c, y| if c == 0.0 { y } else { f64::NAN }, name)?;
            numeric(&picked_a, &picked_b, &|x, y| if x.is_nan() { y } else { x }, name)
        }
        "float" | "int" => match arg(0)? {
            Val::Str(s) => s
                .trim()
                .parse::<f64>()
                .map(|x| Val::Num(if name == "int" { x.trunc() } else { x }))
                .map_err(|_| PamError::InvalidValue(format!("could not convert string to float: '{s}'"))),
            _ => Err(PamError::WrongKind(format!("{name}() argument must be a string or a number"))),
        },
        "str" => Ok(Val::Str(match arg(0)? {
            Val::Str(s) => s.clone(),
            Val::Num(n) => {
                if n.fract() == 0.0 {
                    format!("{}", *n as i64)
                } else {
                    crate::text::float_str(*n)
                }
            }
            Val::Bool(b) => if *b { "True" } else { "False" }.to_string(),
            Val::None => "None".into(),
            _ => return Err(PamError::WrongKind("str() argument not supported".into())),
        })),
        "len" => match arg(0)? {
            Val::Str(s) => Ok(Val::Num(s.chars().count() as f64)),
            Val::List(l) => Ok(Val::Num(l.len() as f64)),
            Val::Arr(a) => Ok(Val::Num(a.shape[0] as f64)),
            Val::Attrs(a) => Ok(Val::Num(a.len() as f64)),
            _ => Err(PamError::WrongKind("object has no len()".into())),
        },
        other => Err(PamError::Unsupported(format!("function '{other}' is not supported in expressions"))),
    }
}

fn attribute<'a>(obj: Val<'a>, name: &str, ctx: &Context<'a>) -> Result<Val<'a>> {
    let unsupported = |what: &str| PamError::Unsupported(format!("'{what}.{name}' is not supported in expressions"));
    match obj {
        Val::Person(p) => match name {
            "attributes" => Ok(Val::Attrs(&p.attributes)),
            "home" | "home_location" => Ok(Val::Location(p.home())),
            "pid" => Ok(Val::Str(p.pid.clone())),
            "freq" => Ok(p.freq().map(|f| Val::Num(f.as_f64())).unwrap_or(Val::None)),
            "subpopulation" => Ok(p.subpopulation().map(from_value).unwrap_or(Val::None)),
            _ => Err(unsupported("person")),
        },
        Val::Hh(h) => match name {
            "attributes" => Ok(Val::Attrs(&h.attributes)),
            "location" => Ok(Val::Location(h.location())),
            "hid" => Ok(Val::Str(h.hid.clone())),
            "freq" => Ok(h.freq().map(|f| Val::Num(f.as_f64())).unwrap_or(Val::None)),
            _ => Err(unsupported("hh")),
        },
        Val::Act(a) => match name {
            "act" => Ok(opt_str(a.act)),
            "location" => Ok(Val::Location(a.location.clone())),
            "seq" => Ok(a.seq.map(|s| Val::Num(s as f64)).unwrap_or(Val::None)),
            "hours" => Ok(Val::Num(a.hours())),
            _ => Err(unsupported("act")),
        },
        Val::Location(l) => match name {
            "area" => Ok(opt_str(l.area)),
            "link" => Ok(opt_str(l.link)),
            "x" => Ok(l.x().map(Val::Num).unwrap_or(Val::None)),
            "y" => Ok(l.y().map(Val::Num).unwrap_or(Val::None)),
            _ => Err(unsupported("location")),
        },
        Val::Zones(z) => zone_column(z, name, ctx),
        Val::Np => match name {
            "e" => Ok(Val::Num(std::f64::consts::E)),
            "pi" => Ok(Val::Num(std::f64::consts::PI)),
            "inf" => Ok(Val::Num(f64::INFINITY)),
            "nan" => Ok(Val::Num(f64::NAN)),
            _ => Ok(Val::Func(format!("np.{name}"))),
        },
        Val::Attrs(_) if name == "get" => Ok(Val::Func("attrs.get".into())),
        Val::Str(_) if matches!(name, "lower" | "upper" | "startswith" | "endswith") => {
            Ok(Val::Func(format!("str.{name}")))
        }
        _ => Err(PamError::Unsupported(format!("attribute '{name}' is not supported in expressions"))),
    }
}

fn zone_column<'a>(z: &Zones, name: &str, ctx: &Context<'a>) -> Result<Val<'a>> {
    let col = z.get(name)?.clone();
    let shape = if ctx.zone_columns { vec![col.len(), 1] } else { vec![col.len()] };
    Ok(Val::Arr(Arr { shape, data: col }))
}

enum Sel {
    One(usize),
    All,
}

fn subscript<'a>(obj: Val<'a>, idx: Vec<Val<'a>>, ctx: &Context<'a>) -> Result<Val<'a>> {
    let key = |v: &Val| -> Result<String> {
        match v {
            Val::Str(s) => Ok(s.clone()),
            Val::Num(n) if n.fract() == 0.0 => Ok(format!("{}", *n as i64)),
            _ => Err(PamError::WrongKind("subscript must be a string".into())),
        }
    };
    match obj {
        Val::Attrs(m) => {
            let k = key(idx.first().ok_or_else(|| PamError::WrongKind("missing subscript".into()))?)?;
            m.get(&k).map(from_value).ok_or_else(|| PamError::NotFound(format!("'{k}'")))
        }
        Val::Zones(z) => {
            zone_column(z, &key(idx.first().ok_or_else(|| PamError::WrongKind("missing subscript".into()))?)?, ctx)
        }
        Val::Od(od) => {
            let dims: [&Vec<String>; 4] =
                [&od.labels.vars, &od.labels.origin_zones, &od.labels.destination_zones, &od.labels.mode];
            let shape = od.shape();
            let mut sels: Vec<Sel> = Vec::new();
            for (d, labels) in dims.iter().enumerate() {
                sels.push(match idx.get(d) {
                    None | Some(Val::Slice) => Sel::All,
                    Some(Val::Num(n)) if !labels.iter().any(|l| *l == format!("{}", *n as i64)) => {
                        let i = *n as usize;
                        if i >= shape[d] {
                            return Err(PamError::OutOfRange(format!("Invalid slice value {n}")));
                        }
                        Sel::One(i)
                    }
                    Some(v) => {
                        let k = key(v)?;
                        Sel::One(
                            labels
                                .iter()
                                .position(|l| *l == k)
                                .ok_or_else(|| PamError::OutOfRange(format!("Invalid slice value {k}")))?,
                        )
                    }
                });
            }
            let ranges: Vec<Vec<usize>> = sels
                .iter()
                .enumerate()
                .map(|(d, s)| match s {
                    Sel::One(i) => vec![*i],
                    Sel::All => (0..shape[d]).collect(),
                })
                .collect();
            let out_shape: Vec<usize> =
                sels.iter().enumerate().filter(|(_, s)| matches!(s, Sel::All)).map(|(d, _)| shape[d]).collect();
            // a row or a column is read whole, which matters for a matrix whose rows are worked out
            let data = match (&sels[0], &sels[1], &sels[2], &sels[3]) {
                (Sel::One(v), Sel::One(o), Sel::All, Sel::One(m)) => od.row(*v, *o, *m).into_owned(),
                (Sel::One(v), Sel::All, Sel::One(d), Sel::One(m)) => od.column(*v, *d, *m),
                (Sel::One(v), Sel::One(o), Sel::All, Sel::All) => {
                    let rows: Vec<_> = (0..shape[3]).map(|m| od.row(*v, *o, m)).collect();
                    let mut data = Vec::with_capacity(shape[2] * shape[3]);
                    for d in 0..shape[2] {
                        for row in &rows {
                            data.push(row[d]);
                        }
                    }
                    data
                }
                _ => {
                    let mut data = Vec::new();
                    for v in &ranges[0] {
                        for o in &ranges[1] {
                            for d in &ranges[2] {
                                for m in &ranges[3] {
                                    data.push(od.at(*v, *o, *d, *m));
                                }
                            }
                        }
                    }
                    data
                }
            };
            match out_shape.len() {
                0 => Ok(Val::Num(data[0])),
                1 | 2 => Ok(Val::Arr(Arr { shape: out_shape, data })),
                _ => Err(PamError::Unsupported(
                    "OD slices with more than two free dimensions are not supported in expressions".into(),
                )),
            }
        }
        Val::List(items) => match idx.first() {
            Some(Val::Num(n)) => {
                let i = if *n < 0.0 { items.len() as f64 + n } else { *n } as usize;
                items.get(i).cloned().ok_or_else(|| PamError::OutOfRange("list index out of range".into()))
            }
            _ => Err(PamError::WrongKind("list indices must be integers".into())),
        },
        Val::Arr(a) => match idx.first() {
            Some(Val::Num(n)) if a.shape.len() == 1 => {
                let i = if *n < 0.0 { a.data.len() as f64 + n } else { *n } as usize;
                a.data.get(i).map(|x| Val::Num(*x)).ok_or_else(|| PamError::OutOfRange("index out of bounds".into()))
            }
            _ => Err(PamError::Unsupported("array subscripts are not supported in expressions".into())),
        },
        _ => Err(PamError::WrongKind("object is not subscriptable".into())),
    }
}

fn eval<'a>(e: &Expr, ctx: &Context<'a>) -> Result<Val<'a>> {
    match e {
        Expr::Num(n) => Ok(Val::Num(*n)),
        Expr::Str(s) => Ok(Val::Str(s.clone())),
        Expr::Slice => Ok(Val::Slice),
        Expr::List(items) => Ok(Val::List(items.iter().map(|i| eval(i, ctx)).collect::<Result<_>>()?)),
        Expr::Name(n) => {
            let missing = || PamError::InvalidValue(format!("name '{n}' is not defined"));
            match n.as_str() {
                "True" => Ok(Val::Bool(true)),
                "False" => Ok(Val::Bool(false)),
                "None" => Ok(Val::None),
                "person" => ctx.person.map(Val::Person).ok_or_else(missing),
                "hh" => ctx.hh.map(Val::Hh).ok_or_else(missing),
                "act" => ctx.act.map(Val::Act).ok_or_else(missing),
                "od" => ctx.od.map(Val::Od).ok_or_else(missing),
                "zones" => ctx.zones.map(Val::Zones).ok_or_else(missing),
                "mode" => ctx.mode.map(|m| Val::Str(m.to_string())).ok_or_else(missing),
                "start" => ctx.start.map(Val::Act).ok_or_else(missing),
                "previous" => ctx.previous.map(Val::Act).ok_or_else(missing),
                "anchor" => ctx.anchor.map(Val::Act).ok_or_else(missing),
                "last_mode" => ctx.last_mode.map(|m| Val::Str(m.to_string())).ok_or_else(missing),
                "stop_number" => ctx.stop_number.map(|n| Val::Num(n as f64)).ok_or_else(missing),
                "pid" => ctx.person.map(|p| Val::Str(p.pid.clone())).ok_or_else(missing),
                "hid" => ctx.hh.map(|h| Val::Str(h.hid.clone())).ok_or_else(missing),
                "i" => ctx.i.map(|i| Val::Num(i as f64)).ok_or_else(missing),
                "np" | "numpy" | "math" => Ok(Val::Np),
                "min" | "max" | "abs" | "float" | "int" | "str" | "len" | "list" => Ok(Val::Func(n.clone())),
                _ => Err(missing()),
            }
        }
        Expr::Neg(x) => map_num(&eval(x, ctx)?, &|v| -v),
        Expr::Not(x) => negate(eval(x, ctx)?),
        Expr::And(a, b) => {
            let left = eval(a, ctx)?;
            if is_array(&left) {
                return binary("&", left, eval(b, ctx)?);
            }
            if !truthy(&left)? {
                return Ok(left);
            }
            eval(b, ctx)
        }
        Expr::Or(a, b) => {
            let left = eval(a, ctx)?;
            if is_array(&left) {
                return binary("|", left, eval(b, ctx)?);
            }
            if truthy(&left)? {
                return Ok(left);
            }
            eval(b, ctx)
        }
        Expr::IfElse(c, a, b) => {
            let cond = eval(c, ctx)?;
            if is_array(&cond) {
                return call("np.where", vec![cond, eval(a, ctx)?, eval(b, ctx)?]);
            }
            if truthy(&cond)? { eval(a, ctx) } else { eval(b, ctx) }
        }
        Expr::Bin(op, a, b) => binary(op, eval(a, ctx)?, eval(b, ctx)?),
        Expr::Attr(obj, name) => attribute(eval(obj, ctx)?, name, ctx),
        Expr::Index(obj, idx) => {
            let o = eval(obj, ctx)?;
            let idx: Vec<Val> = idx.iter().map(|i| eval(i, ctx)).collect::<Result<_>>()?;
            // a tuple subscript such as od[('time', zone)] arrives as one list
            let idx = match (idx.len(), idx.first()) {
                (1, Some(Val::List(items))) if matches!(o, Val::Od(_)) => items.clone(),
                _ => idx,
            };
            subscript(o, idx, ctx)
        }
        Expr::Call(f, args) => {
            // method calls on values
            if let Expr::Attr(target, method) = f.as_ref() {
                let t = eval(target, ctx)?;
                let argv: Vec<Val> = args.iter().map(|a| eval(a, ctx)).collect::<Result<_>>()?;
                match (&t, method.as_str()) {
                    (Val::Attrs(m), "get") => {
                        let k = match argv.first() {
                            Some(Val::Str(s)) => s.clone(),
                            _ => return Err(PamError::WrongKind("get() key must be a string".into())),
                        };
                        return Ok(m
                            .get(&k)
                            .map(from_value)
                            .unwrap_or_else(|| argv.get(1).cloned().unwrap_or(Val::None)));
                    }
                    (Val::Str(s), "lower") => return Ok(Val::Str(s.to_lowercase())),
                    (Val::Str(s), "upper") => return Ok(Val::Str(s.to_uppercase())),
                    (Val::Str(s), "startswith") => {
                        return Ok(Val::Bool(matches!(argv.first(), Some(Val::Str(p)) if s.starts_with(p.as_str()))));
                    }
                    (Val::Str(s), "endswith") => {
                        return Ok(Val::Bool(matches!(argv.first(), Some(Val::Str(p)) if s.ends_with(p.as_str()))));
                    }
                    (Val::Arr(a), "flatten") => {
                        return Ok(Val::Arr(Arr { shape: vec![a.data.len()], data: a.data.clone() }));
                    }
                    (Val::Arr(a), "sum") => return Ok(Val::Num(a.data.iter().sum())),
                    (Val::Np, _) => return call(&format!("np.{method}"), argv),
                    _ => {}
                }
                return Err(PamError::Unsupported(format!("method '{method}' is not supported in expressions")));
            }
            let argv: Vec<Val> = args.iter().map(|a| eval(a, ctx)).collect::<Result<_>>()?;
            match eval(f, ctx)? {
                Val::Func(name) => call(&name, argv),
                _ => Err(PamError::WrongKind("object is not callable".into())),
            }
        }
    }
}

/// Flatten an evaluated value to a vector of `n` numbers (scalars are repeated).
pub fn to_vector(v: &Val, n: usize, allow_scalar: bool) -> Result<Vec<f64>> {
    if let Some(x) = num(v) {
        if allow_scalar {
            return Ok(vec![x; n]);
        }
        return Err(PamError::InvalidValue("Utility expression returned a scalar; expected an array".into()));
    }
    match to_arr(v)? {
        Some(a) => Ok(a.data),
        None => Err(PamError::WrongKind("Utility expression must evaluate to a number or array".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ctx<'a>() -> Context<'a> {
        Context {
            hh: None,
            person: None,
            act: None,
            od: None,
            zones: None,
            mode: None,
            zone_columns: true,
            i: None,
            start: None,
            previous: None,
            anchor: None,
            last_mode: None,
            stop_number: None,
        }
    }
    #[test]
    fn arithmetic() {
        let e = Expression::from_python("[0, -1] + (np.array([0, 2]) * ('a' == 'a')) + 2 ** 3 / 4").unwrap();
        match e.eval(&ctx()).unwrap() {
            Val::Arr(a) => assert_eq!(a.data, vec![2.0, 3.0]),
            other => panic!("{other:?}"),
        }
        assert!(Expression::from_python("'x' in ['x', 'y'] and not 1 > 2").unwrap().eval_bool(&ctx()).unwrap());
        assert!(!Expression::from_python("3 if False else 0").unwrap().eval_bool(&ctx()).unwrap());
    }
}
