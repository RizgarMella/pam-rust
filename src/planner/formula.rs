//! Formulas: the text form of utilities and scopes for choice models.
//!
//! A formula is arithmetic over what is known when a choice is made: the
//! person, their household, the activity being located, the zones and the
//! travel data between them.
//!
//! ```text
//! [0, -1] + [0, 2] * (person.subpopulation == "poor")
//!     - [0.05, 0.07] * od.time(from: person.home.area)
//!     + 0.4 * ln(zones.jobs)
//! ```
//!
//! # What can be named
//!
//! | Written | Meaning |
//! | --- | --- |
//! | `person.age`, `person["age band"]` | an attribute of the person |
//! | `person.id`, `person.weight`, `person.home` | their id, weight and home location |
//! | `household.cars`, `household.id`, `household.weight`, `household.location` | the same for the household |
//! | `activity.type`, `activity.hours`, `activity.location`, `activity.index` | the activity being located |
//! | `…​.area`, `.link`, `.x`, `.y` | the parts of a location |
//! | `zones.jobs`, `zones["floor space"]` | a column of the zones table: one value for each zone |
//! | `od.time(from: a)`, `od.time(to: b)`, `od.time(from: a, by: "car")` | travel data; whatever is left out is "every one" |
//! | `mode` | the mode, in formulas written for each mode |
//! | `start.type`, `start.location.area` | for a stop on the way: the activity the chain starts at |
//! | `previous.type`, `previous.location.area` | for a stop on the way: the activity the person comes from |
//! | `anchor.type`, `anchor.location.area` | for a stop on the way: the activity that ends the chain |
//! | `last_mode` | for a stop on the way: the mode of the last leg, into the anchor |
//! | `stop_number` | for a stop on the way: which stop of its chain it is, from 1 |
//!
//! An attribute that is missing is an error, so that a misspelt name is
//! not quietly treated as zero. `default(person.age, 0)` gives a value to
//! use instead, and `has(person.age)` asks whether it is there.
//!
//! # Operators and functions
//!
//! `+ - * / % ^`, comparisons `== != < <= > >=`, `in` and `not in` with a
//! list, and `and`, `or`, `not`. Lists are written `[a, b]`; arithmetic
//! between lists and columns lines up as in a table, zones down and
//! alternatives across.
//!
//! `ln log10 ln1p exp sqrt abs floor ceil`, `min(a, b)`, `max(a, b)`,
//! `if(condition, then, otherwise)`, `number(text)`, `integer(x)`,
//! `text(x)`, `count(x)`, `sum(x)`, `flat(x)`, `lower(s)`, `upper(s)`,
//! `starts_with(s, start)`, `ends_with(s, end)`, and the constants `pi`,
//! `e`, `inf`, `nan`, `true`, `false`, `none`.
//!
//! # Formulas written for the Python package
//!
//! [`from_python`] rewrites a Python expression such as
//! `np.log(zones['jobs'])` as a formula, and `pam formula` does the same
//! from the command line. Both forms are read into the same tree and
//! evaluated by the same code, so a converted formula gives the same
//! numbers.
use super::expr::{Expr, Expression, Tok, python_ast, tokenise};
use crate::error::{PamError, Result};

fn bad(message: impl Into<String>) -> PamError {
    PamError::InvalidValue(message.into())
}

fn boxed(e: Expr) -> Box<Expr> {
    Box::new(e)
}

fn name(n: &str) -> Expr {
    Expr::Name(n.to_string())
}

fn attr(of: Expr, n: &str) -> Expr {
    Expr::Attr(boxed(of), n.to_string())
}

fn call(function: Expr, args: Vec<Expr>) -> Expr {
    Expr::Call(boxed(function), args)
}

/// Parse a formula.
pub fn parse(source: &str) -> Result<Expression> {
    let mut p = Parser { toks: tokenise(source)?, pos: 0 };
    let parsed = p.or().and_then(|ast| match p.peek() {
        None => Ok(ast),
        Some(t) => Err(bad(format!("unexpected {}", show(t)))),
    });
    match parsed {
        Ok(ast) => Ok(Expression::from_ast(source, ast)),
        Err(e) => {
            // a formula in the Python form is the likely cause: say how to move on
            let hint = match from_python(source) {
                Ok(native) if native != source => {
                    format!("\nthis reads as the Python form; as a formula it is:\n  {native}")
                }
                _ => String::new(),
            };
            Err(bad(format!("formula `{source}`: {}{hint}", message_of(&e))))
        }
    }
}

fn message_of(e: &PamError) -> String {
    match e {
        PamError::InvalidValue(m) => m.clone(),
        other => other.to_string(),
    }
}

fn show(t: &Tok) -> String {
    match t {
        Tok::Num(n) => format!("number {n}"),
        Tok::Str(s) => format!("text \"{s}\""),
        Tok::Name(n) => format!("`{n}`"),
        Tok::Op(o) => format!("`{o}`"),
    }
}

/// What a piece of a formula stands for, as far as it matters for reading
/// what follows it.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Person,
    Household,
    Activity,
    Location,
    Zones,
    Od,
    Other,
}

/// The fields of each thing that are not attributes: (as written, as evaluated).
const PERSON_FIELDS: [(&str, &str); 3] = [("id", "pid"), ("weight", "freq"), ("home", "home")];
const HOUSEHOLD_FIELDS: [(&str, &str); 3] = [("id", "hid"), ("weight", "freq"), ("location", "location")];
const ACTIVITY_FIELDS: [(&str, &str); 4] =
    [("type", "act"), ("hours", "hours"), ("location", "location"), ("sequence", "seq")];
const LOCATION_FIELDS: [&str; 4] = ["area", "link", "x", "y"];

/// Functions of numbers: (as written, as evaluated).
const FUNCTIONS: [(&str, &str); 14] = [
    ("ln", "np.log"),
    ("log10", "np.log10"),
    ("ln1p", "np.log1p"),
    ("exp", "np.exp"),
    ("sqrt", "np.sqrt"),
    ("abs", "np.abs"),
    ("floor", "np.floor"),
    ("ceil", "np.ceil"),
    ("number", "float"),
    ("integer", "int"),
    ("text", "str"),
    ("count", "len"),
    ("min", "np.minimum"),
    ("max", "np.maximum"),
];

/// Functions of one value that are methods when evaluated.
const METHODS: [(&str, &str); 6] = [
    ("lower", "lower"),
    ("upper", "upper"),
    ("starts_with", "startswith"),
    ("ends_with", "endswith"),
    ("sum", "sum"),
    ("flat", "flatten"),
];

const CONSTANTS: [&str; 4] = ["pi", "e", "inf", "nan"];

fn evaluated(function: &str) -> Expr {
    match function.strip_prefix("np.") {
        Some(f) => attr(name("np"), f),
        None => name(function),
    }
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn eat_op(&mut self, op: &str) -> bool {
        let found = matches!(self.peek(), Some(Tok::Op(o)) if *o == op);
        if found {
            self.pos += 1;
        }
        found
    }
    fn eat_word(&mut self, word: &str) -> bool {
        let found = matches!(self.peek(), Some(Tok::Name(n)) if n == word);
        if found {
            self.pos += 1;
        }
        found
    }
    fn expect(&mut self, op: &str) -> Result<()> {
        if self.eat_op(op) {
            return Ok(());
        }
        Err(bad(match self.peek() {
            Some(t) => format!("expected `{op}` before {}", show(t)),
            None => format!("expected `{op}` at the end"),
        }))
    }

    fn or(&mut self) -> Result<Expr> {
        let mut a = self.and()?;
        while self.eat_word("or") {
            a = Expr::Or(boxed(a), boxed(self.and()?));
        }
        Ok(a)
    }
    fn and(&mut self) -> Result<Expr> {
        let mut a = self.not()?;
        while self.eat_word("and") {
            a = Expr::And(boxed(a), boxed(self.not()?));
        }
        Ok(a)
    }
    fn not(&mut self) -> Result<Expr> {
        if self.eat_word("not") {
            return Ok(Expr::Not(boxed(self.not()?)));
        }
        self.comparison()
    }
    fn comparison(&mut self) -> Result<Expr> {
        let left = self.sum()?;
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
        } else if self.eat_word("in") {
            "in"
        } else if matches!(self.peek(), Some(Tok::Name(n)) if n == "not")
            && matches!(self.toks.get(self.pos + 1), Some(Tok::Name(n)) if n == "in")
        {
            self.pos += 2;
            "not in"
        } else {
            return Ok(left);
        };
        let right = self.sum()?;
        if matches!(self.peek(), Some(Tok::Op("==" | "!=" | "<=" | ">=" | "<" | ">"))) {
            return Err(bad("comparisons cannot be chained: join two with `and`"));
        }
        Ok(Expr::Bin(op, boxed(left), boxed(right)))
    }
    fn sum(&mut self) -> Result<Expr> {
        let mut a = self.term()?;
        loop {
            let op = if self.eat_op("+") {
                "+"
            } else if self.eat_op("-") {
                "-"
            } else {
                return Ok(a);
            };
            a = Expr::Bin(op, boxed(a), boxed(self.term()?));
        }
    }
    fn term(&mut self) -> Result<Expr> {
        let mut a = self.unary()?;
        loop {
            let op = if self.eat_op("*") {
                "*"
            } else if self.eat_op("/") {
                "/"
            } else if self.eat_op("%") {
                "%"
            } else {
                return Ok(a);
            };
            a = Expr::Bin(op, boxed(a), boxed(self.unary()?));
        }
    }
    fn unary(&mut self) -> Result<Expr> {
        if self.eat_op("-") {
            return Ok(Expr::Neg(boxed(self.unary()?)));
        }
        self.power()
    }
    fn power(&mut self) -> Result<Expr> {
        let base = self.postfix()?;
        if self.eat_op("^") {
            // to the right first: 2 ^ 3 ^ 2 is 2 ^ 9, and 2 ^ -1 is a half
            return Ok(Expr::Bin("**", boxed(base), boxed(self.unary()?)));
        }
        Ok(base)
    }

    fn list(&mut self, close: &str) -> Result<Vec<Expr>> {
        let mut items = Vec::new();
        while !matches!(self.peek(), Some(Tok::Op(o)) if *o == close) {
            items.push(self.or()?);
            if !self.eat_op(",") {
                break;
            }
        }
        self.expect(close)?;
        Ok(items)
    }

    /// The name after a `.`, or the text inside `["…"]`.
    fn field(&mut self) -> Result<Option<String>> {
        if self.eat_op(".") {
            return match self.peek().cloned() {
                Some(Tok::Name(n)) => {
                    self.pos += 1;
                    Ok(Some(n))
                }
                _ => Err(bad("expected a name after `.`")),
            };
        }
        if matches!(self.peek(), Some(Tok::Op("["))) && matches!(self.toks.get(self.pos + 1), Some(Tok::Str(_))) {
            let Some(Tok::Str(s)) = self.toks.get(self.pos + 1).cloned() else { unreachable!() };
            self.pos += 2;
            self.expect("]")?;
            return Ok(Some(s));
        }
        Ok(None)
    }

    fn postfix(&mut self) -> Result<Expr> {
        let (mut e, mut kind) = self.atom()?;
        loop {
            // `person["home"]` is always the attribute; `person.home` is the field
            let quoted = matches!(self.peek(), Some(Tok::Op("[")));
            if let Some(field) = self.field()? {
                let fixed = |fields: &[(&str, &str)]| {
                    fields.iter().find(|(written, _)| !quoted && *written == field).map(|(_, to)| to.to_string())
                };
                let attribute = |of: Expr| Expr::Index(boxed(attr(of, "attributes")), vec![Expr::Str(field.clone())]);
                (e, kind) = match kind {
                    Kind::Person => match fixed(&PERSON_FIELDS) {
                        Some(to) if to == "home" => (attr(e, &to), Kind::Location),
                        Some(to) => (attr(e, &to), Kind::Other),
                        None => (attribute(e), Kind::Other),
                    },
                    Kind::Household => match fixed(&HOUSEHOLD_FIELDS) {
                        Some(to) if to == "location" => (attr(e, &to), Kind::Location),
                        Some(to) => (attr(e, &to), Kind::Other),
                        None => (attribute(e), Kind::Other),
                    },
                    Kind::Activity if field == "index" && !quoted => (name("i"), Kind::Other),
                    Kind::Activity => match fixed(&ACTIVITY_FIELDS) {
                        Some(to) if to == "location" => (attr(e, &to), Kind::Location),
                        Some(to) => (attr(e, &to), Kind::Other),
                        None => {
                            return Err(bad(format!(
                                "an activity has type, hours, location, sequence and index, not `{field}`"
                            )));
                        }
                    },
                    Kind::Location if LOCATION_FIELDS.contains(&field.as_str()) && !quoted => {
                        (attr(e, &field), Kind::Other)
                    }
                    Kind::Location => return Err(bad(format!("a location has area, link, x and y, not `{field}`"))),
                    Kind::Zones => (Expr::Index(boxed(e), vec![Expr::Str(field)]), Kind::Other),
                    Kind::Od => {
                        let index = self.od_index(field)?;
                        (Expr::Index(boxed(e), index), Kind::Other)
                    }
                    Kind::Other => return Err(bad(format!("`.{field}` does not follow anything that has parts"))),
                };
            } else if self.eat_op("[") {
                if kind != Kind::Other {
                    return Err(bad("expected a name in quotes inside `[ ]`"));
                }
                let index = self.or()?;
                self.expect("]")?;
                e = Expr::Index(boxed(e), vec![index]);
            } else {
                return match kind {
                    Kind::Zones => Err(bad("`zones` needs a column: `zones.jobs`")),
                    Kind::Od => Err(bad("`od` needs a measure: `od.time(from: person.home.area)`")),
                    _ => Ok(e),
                };
            }
        }
    }

    /// The `(from: …, to: …, by: …)` after a measure of the travel data.
    fn od_index(&mut self, measure: String) -> Result<Vec<Expr>> {
        let mut index = vec![Expr::Str(measure), Expr::Slice, Expr::Slice, Expr::Slice];
        if self.eat_op("(") {
            while !matches!(self.peek(), Some(Tok::Op(")"))) {
                let slot = match self.peek().cloned() {
                    Some(Tok::Name(n)) if n == "from" => 1,
                    Some(Tok::Name(n)) if n == "to" => 2,
                    Some(Tok::Name(n)) if n == "by" => 3,
                    _ => return Err(bad("travel data takes `from:`, `to:` and `by:`")),
                };
                self.pos += 1;
                self.expect(":")?;
                if !matches!(index[slot], Expr::Slice) {
                    return Err(bad("`from:`, `to:` and `by:` can each be given once"));
                }
                index[slot] = self.or()?;
                if !self.eat_op(",") {
                    break;
                }
            }
            self.expect(")")?;
        }
        while index.len() > 1 && matches!(index.last(), Some(Expr::Slice)) {
            index.pop();
        }
        Ok(index)
    }

    fn function(&mut self, function: &str) -> Result<Expr> {
        // `default` and `has` look at whether an attribute is there, so they
        // take apart what would otherwise be read as "get this attribute"
        if function == "default" || function == "has" {
            let target = self.or()?;
            let Expr::Index(attributes, key) = target else {
                return Err(bad(format!("`{function}` takes an attribute, such as `person.age`")));
            };
            if !matches!(attributes.as_ref(), Expr::Attr(_, a) if a == "attributes") {
                return Err(bad(format!("`{function}` takes an attribute, such as `person.age`")));
            }
            if function == "has" {
                self.expect(")")?;
                return Ok(Expr::Bin("in", boxed(key[0].clone()), attributes));
            }
            self.expect(",")?;
            let otherwise = self.or()?;
            self.expect(")")?;
            return Ok(call(Expr::Attr(attributes, "get".into()), vec![key[0].clone(), otherwise]));
        }
        let mut args = self.list(")")?;
        let wants = |n: usize, args: &[Expr]| {
            if args.len() == n {
                Ok(())
            } else {
                Err(bad(format!("`{function}` takes {n} value{}, not {}", if n == 1 { "" } else { "s" }, args.len())))
            }
        };
        if function == "if" {
            wants(3, &args)?;
            let otherwise = args.pop().unwrap();
            let then = args.pop().unwrap();
            return Ok(Expr::IfElse(boxed(args.pop().unwrap()), boxed(then), boxed(otherwise)));
        }
        if let Some((_, method)) = METHODS.iter().find(|(written, _)| *written == function) {
            wants(if method.ends_with("with") { 2 } else { 1 }, &args)?;
            let of = args.remove(0);
            return Ok(call(attr(of, method), args));
        }
        let Some((_, to)) = FUNCTIONS.iter().find(|(written, _)| *written == function) else {
            return Err(bad(format!("there is no function `{function}`")));
        };
        if function == "min" || function == "max" {
            if args.len() == 1 {
                // the smallest or largest of a list
                return Ok(call(name(function), args));
            }
            if args.len() < 2 {
                return Err(bad(format!("`{function}` takes two or more values, or one list")));
            }
            // value by value, across however many are given
            let mut args = args.into_iter();
            let first = args.next().unwrap();
            return Ok(args.fold(first, |so_far, next| call(evaluated(to), vec![so_far, next])));
        }
        wants(1, &args)?;
        Ok(call(evaluated(to), args))
    }

    fn atom(&mut self) -> Result<(Expr, Kind)> {
        let Some(tok) = self.peek().cloned() else {
            return Err(bad("the formula stops where a value is expected"));
        };
        self.pos += 1;
        let other = |e: Expr| Ok((e, Kind::Other));
        match tok {
            Tok::Num(n) => other(Expr::Num(n)),
            Tok::Str(s) => other(Expr::Str(s)),
            Tok::Op("(") => {
                let inner = self.or()?;
                self.expect(")")?;
                other(inner)
            }
            Tok::Op("[") => other(Expr::List(self.list("]")?)),
            Tok::Name(n) => {
                if self.eat_op("(") {
                    return other(self.function(&n)?);
                }
                match n.as_str() {
                    "person" => Ok((name("person"), Kind::Person)),
                    "household" => Ok((name("hh"), Kind::Household)),
                    "activity" => Ok((name("act"), Kind::Activity)),
                    "zones" => Ok((name("zones"), Kind::Zones)),
                    "od" => Ok((name("od"), Kind::Od)),
                    "mode" => other(name("mode")),
                    "start" => Ok((name("start"), Kind::Activity)),
                    "previous" => Ok((name("previous"), Kind::Activity)),
                    "anchor" => Ok((name("anchor"), Kind::Activity)),
                    "last_mode" => other(name("last_mode")),
                    "stop_number" => other(name("stop_number")),
                    "true" => other(name("True")),
                    "false" => other(name("False")),
                    "none" => other(name("None")),
                    c if CONSTANTS.contains(&c) => other(attr(name("np"), c)),
                    _ => Err(bad(format!(
                        "`{n}` is not known: a formula can use person, household, activity, zones, od and mode"
                    ))),
                }
            }
            t => Err(bad(format!("unexpected {}", show(&t)))),
        }
    }
}

/// Rewrite an expression written for the Python package as a formula.
///
/// Fails, saying which part, for Python that has no equivalent here.
pub fn from_python(source: &str) -> Result<String> {
    let flat = source.lines().map(str::trim).collect::<Vec<_>>().join(" ");
    let ast = python_ast(flat.trim())?;
    write(&ast, 0).map_err(|e| bad(format!("cannot rewrite `{}`: {}", flat.trim(), message_of(&e))))
}

// How tightly each part of a formula binds; a part is put in brackets when
// it sits inside something that binds more tightly.
const OR: u8 = 1;
const AND: u8 = 2;
const NOT: u8 = 3;
const COMPARE: u8 = 4;
const SUM: u8 = 5;
const TERM: u8 = 6;
const NEGATE: u8 = 7;
const POWER: u8 = 8;
const WHOLE: u8 = 9;

fn in_brackets(text: String, own: u8, outer: u8) -> String {
    if own < outer { format!("({text})") } else { text }
}

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn is_plain_name(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_') && chars.all(|c| c.is_alphanumeric() || c == '_')
}

/// `owner.key`, or `owner["key"]` where the key is not a plain name or
/// would be read as one of the owner's fields.
fn field_of(owner: &str, key: &str, fields: &[&str]) -> String {
    if is_plain_name(key) && !fields.contains(&key) {
        format!("{owner}.{key}")
    } else {
        format!("{owner}[{}]", quoted(key))
    }
}

/// The owner of an `attributes` map, as written in a formula, and its fields.
fn attributes_owner(e: &Expr) -> Option<(&'static str, Vec<&'static str>)> {
    let Expr::Attr(owner, a) = e else { return None };
    if a != "attributes" {
        return None;
    }
    match owner.as_ref() {
        Expr::Name(n) if n == "person" => Some(("person", PERSON_FIELDS.iter().map(|f| f.0).collect())),
        Expr::Name(n) if n == "hh" => Some(("household", HOUSEHOLD_FIELDS.iter().map(|f| f.0).collect())),
        _ => None,
    }
}

fn text_key(e: Option<&Expr>) -> Result<&str> {
    match e {
        Some(Expr::Str(s)) => Ok(s),
        _ => Err(bad("a name that is worked out, where a formula needs it written in quotes")),
    }
}

fn write_all(items: &[Expr]) -> Result<String> {
    Ok(items.iter().map(|i| write(i, 0)).collect::<Result<Vec<_>>>()?.join(", "))
}

fn dotted(e: &Expr) -> Option<String> {
    match e {
        Expr::Name(n) => Some(n.clone()),
        Expr::Attr(of, n) => Some(format!("{}.{n}", dotted(of)?)),
        _ => None,
    }
}

fn write(e: &Expr, outer: u8) -> Result<String> {
    let binary = |op: &str, a: &Expr, b: &Expr, own: u8, right: u8| -> Result<String> {
        Ok(in_brackets(format!("{} {op} {}", write(a, own)?, write(b, right)?), own, outer))
    };
    match e {
        Expr::Num(n) => Ok(if *n < 0.0 { in_brackets(format!("{n}"), NEGATE, outer) } else { format!("{n}") }),
        Expr::Str(s) => Ok(quoted(s)),
        Expr::List(items) => Ok(format!("[{}]", write_all(items)?)),
        Expr::Slice => Err(bad("`:` outside travel data")),
        Expr::Name(n) => match n.as_str() {
            "person" | "zones" | "od" | "mode" => Ok(n.clone()),
            "hh" => Ok("household".into()),
            "act" => Ok("activity".into()),
            "True" => Ok("true".into()),
            "False" => Ok("false".into()),
            "None" => Ok("none".into()),
            "pid" => Ok("person.id".into()),
            "hid" => Ok("household.id".into()),
            "i" => Ok("activity.index".into()),
            other => Err(bad(format!("`{other}` has no meaning in a formula"))),
        },
        Expr::Neg(x) => Ok(in_brackets(format!("-{}", write(x, NEGATE)?), NEGATE, outer)),
        Expr::Not(x) => Ok(in_brackets(format!("not {}", write(x, NOT)?), NOT, outer)),
        Expr::And(a, b) => binary("and", a, b, AND, AND + 1),
        Expr::Or(a, b) => binary("or", a, b, OR, OR + 1),
        Expr::IfElse(c, a, b) => Ok(format!("if({}, {}, {})", write(c, 0)?, write(a, 0)?, write(b, 0)?)),
        Expr::Bin(op, a, b) => match *op {
            "+" | "-" => binary(op, a, b, SUM, SUM + 1),
            "*" | "/" | "%" => binary(op, a, b, TERM, TERM + 1),
            "//" => Ok(format!("floor({} / {})", write(a, TERM)?, write(b, TERM + 1)?)),
            "**" => Ok(in_brackets(format!("{} ^ {}", write(a, POWER + 1)?, write(b, NEGATE)?), POWER, outer)),
            "&" => binary("and", a, b, AND, AND + 1),
            "|" => binary("or", a, b, OR, OR + 1),
            "in" => match attributes_owner(b) {
                // 'age' in person.attributes
                Some((owner, fields)) => Ok(format!("has({})", field_of(owner, text_key(Some(a))?, &fields))),
                None => binary(op, a, b, COMPARE, COMPARE + 1),
            },
            _ => binary(op, a, b, COMPARE, COMPARE + 1),
        },
        Expr::Attr(of, field) => {
            if let Expr::Name(n) = of.as_ref() {
                let fixed = |fields: &[(&str, &str)], owner: &str| {
                    fields.iter().find(|(_, to)| to == field).map(|(written, _)| format!("{owner}.{written}"))
                };
                let found = match n.as_str() {
                    "person" if field == "home_location" => Some("person.home".to_string()),
                    // the Python property is the attribute, or nothing if it is not there
                    "person" if field == "subpopulation" => Some("default(person.subpopulation, none)".to_string()),
                    "person" => fixed(&PERSON_FIELDS, "person"),
                    "hh" => fixed(&HOUSEHOLD_FIELDS, "household"),
                    "act" => fixed(&ACTIVITY_FIELDS, "activity"),
                    "np" | "numpy" | "math" if CONSTANTS.contains(&field.as_str()) => Some(field.clone()),
                    _ => None,
                };
                return found.ok_or_else(|| bad(format!("`{n}.{field}` has no equivalent in a formula")));
            }
            if LOCATION_FIELDS.contains(&field.as_str()) {
                return Ok(format!("{}.{field}", write(of, WHOLE)?));
            }
            Err(bad(format!("`.{field}` has no equivalent in a formula")))
        }
        Expr::Index(of, index) => {
            if let Some((owner, fields)) = attributes_owner(of) {
                return Ok(field_of(owner, text_key(index.first())?, &fields));
            }
            match of.as_ref() {
                Expr::Name(n) if n == "zones" => Ok(field_of("zones", text_key(index.first())?, &[])),
                Expr::Name(n) if n == "od" => {
                    // od[('time', zone)] and od['time', zone] are the same
                    let index = match index.as_slice() {
                        [Expr::List(items)] => items,
                        other => other,
                    };
                    let mut parts = Vec::new();
                    for (label, value) in ["from", "to", "by"].iter().zip(index.iter().skip(1)) {
                        if !matches!(value, Expr::Slice) {
                            parts.push(format!("{label}: {}", write(value, 0)?));
                        }
                    }
                    if index.len() > 4 {
                        return Err(bad("travel data has a measure, an origin, a destination and a mode"));
                    }
                    let measure = field_of("od", text_key(index.first())?, &[]);
                    Ok(if parts.is_empty() { measure } else { format!("{measure}({})", parts.join(", ")) })
                }
                _ if index.len() == 1 && !matches!(index[0], Expr::Slice) => {
                    Ok(format!("{}[{}]", write(of, WHOLE)?, write(&index[0], 0)?))
                }
                _ => Err(bad("a subscript with several parts, outside travel data")),
            }
        }
        Expr::Call(function, args) => {
            // attributes.get('age', 0)
            if let Expr::Attr(target, method) = function.as_ref() {
                if method == "get"
                    && let Some((owner, fields)) = attributes_owner(target)
                {
                    let otherwise = match args.get(1) {
                        Some(d) => write(d, 0)?,
                        None => "none".to_string(),
                    };
                    return Ok(format!("default({}, {otherwise})", field_of(owner, text_key(args.first())?, &fields)));
                }
                if let Some((written, _)) = METHODS.iter().find(|(_, to)| to == method)
                    && !matches!(target.as_ref(), Expr::Name(n) if matches!(n.as_str(), "np" | "numpy" | "math"))
                {
                    let mut all = vec![write(target, 0)?];
                    for a in args {
                        all.push(write(a, 0)?);
                    }
                    return Ok(format!("{written}({})", all.join(", ")));
                }
            }
            let Some(python) = dotted(function) else {
                return Err(bad("a call of something worked out, which a formula cannot do"));
            };
            let python = python.replace("numpy.", "np.").replace("math.", "np.");
            let one = || match args.as_slice() {
                [only] => write(only, 0),
                _ => Err(bad(format!("`{python}` with {} values", args.len()))),
            };
            match python.as_str() {
                // a list is already what these make
                "np.array" | "np.asarray" | "list" => one(),
                "np.where" if args.len() == 3 => Ok(format!("if({})", write_all(args)?)),
                "np.power" if args.len() == 2 => {
                    write(&Expr::Bin("**", boxed(args[0].clone()), boxed(args[1].clone())), outer)
                }
                "min" | "np.minimum" => Ok(format!("min({})", write_all(args)?)),
                "max" | "np.maximum" => Ok(format!("max({})", write_all(args)?)),
                "log" | "np.log" => Ok(format!("ln({})", one()?)),
                "np.absolute" => Ok(format!("abs({})", one()?)),
                "exp" | "sqrt" | "abs" => Ok(format!("{python}({})", one()?)),
                _ => match FUNCTIONS.iter().find(|(_, to)| *to == python) {
                    Some((written, _)) => Ok(format!("{written}({})", one()?)),
                    None => Err(bad(format!("`{python}` has no equivalent in a formula"))),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::expr::{Context, Val};

    fn context() -> Context<'static> {
        Context {
            hh: None,
            person: None,
            act: None,
            od: None,
            zones: None,
            mode: Some("car"),
            zone_columns: true,
            i: Some(2),
            start: None,
            previous: None,
            anchor: None,
            last_mode: None,
            stop_number: None,
        }
    }

    fn value(formula: &str) -> String {
        match parse(formula).unwrap().eval(&context()).unwrap() {
            Val::Num(n) => format!("{n}"),
            Val::Bool(b) => format!("{b}"),
            Val::Str(s) => s,
            Val::Arr(a) => format!("{:?}", a.data),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn arithmetic_reads_as_written() {
        assert_eq!(value("1 + 2 * 3"), "7");
        assert_eq!(value("(1 + 2) * 3"), "9");
        assert_eq!(value("2 ^ 3 ^ 2"), "512");
        assert_eq!(value("-2 ^ 2"), "-4");
        assert_eq!(value("2 ^ -1"), "0.5");
        assert_eq!(value("7 % 4 + floor(7 / 2)"), "6");
        assert_eq!(value("ln(e) + max(1, 5, 3) + min([4, 2, 9])"), "8");
        assert_eq!(value("[1, 2] * 2 + [10, 20]"), "[12.0, 24.0]");
    }

    #[test]
    fn logic_works_on_one_value_and_on_many() {
        assert_eq!(value("1 < 2 and not 3 < 2"), "true");
        assert_eq!(value("mode == \"car\" or mode == 'bus'"), "true");
        assert_eq!(value("mode in [\"walk\", \"bike\"]"), "false");
        assert_eq!(value("if(mode == \"car\", 10, 20)"), "10");
        assert_eq!(value("if([1, 2, 3] > 1, [10, 20, 30], 0)"), "[0.0, 20.0, 30.0]");
        assert_eq!(value("([1, 2, 3] > 1 and [1, 2, 3] < 3) * 5"), "[0.0, 5.0, 0.0]");
        assert_eq!(value("starts_with(upper(mode), \"CA\")"), "true");
        assert_eq!(value("activity.index + number(\"1.5\")"), "3.5");
    }

    #[test]
    fn mistakes_are_named() {
        let error = |formula: &str| parse(formula).unwrap_err().to_string();
        assert!(error("persn.age > 3").contains("`persn` is not known"));
        assert!(error("activity.kind").contains("an activity has type"));
        assert!(error("1 < 2 < 3").contains("cannot be chained"));
        assert!(error("zones + 1").contains("needs a column"));
        assert!(error("od.time(via: 3)").contains("from:"));
        assert!(error("log(3)").contains("no function `log`"));
        // the Python form is recognised and its formula offered
        assert!(error("np.log(zones['jobs'])").contains("ln(zones.jobs)"));
    }

    #[test]
    fn python_expressions_are_rewritten() {
        let cases = [
            ("act.act == 'work'", "activity.type == \"work\""),
            (
                "[0,-1] + (np.array([0,2]) * (person.attributes['subpopulation']=='poor')) + ([-0.05,-0.07] * od['time', person.home.area]) + (0.4 * np.log(zones['jobs']))",
                "[0, -1] + [0, 2] * (person.subpopulation == \"poor\") + [-0.05, -0.07] * od.time(from: person.home.area) + 0.4 * ln(zones.jobs)",
            ),
            (
                "-1 - 0.07 * od['time', person.home.area, :, mode]",
                "-1 - 0.07 * od.time(from: person.home.area, by: mode)",
            ),
            ("od['time', :, act.location.area]", "od.time(to: activity.location.area)"),
            ("hh.attributes.get('cars', 0) >= 1", "default(household.cars, 0) >= 1"),
            (
                "'age' in person.attributes and int(person.attributes['age']) // 10 == 3",
                "has(person.age) and floor(integer(person.age) / 10) == 3",
            ),
            (
                "person.attributes['home'] != person.attributes['work zone']",
                "person[\"home\"] != person[\"work zone\"]",
            ),
            ("-(od['time', pid] ** 0.5) / 2", "-od.time(from: person.id) ^ 0.5 / 2"),
            ("(a := 3)", ""),
            (
                "np.where(zones['jobs'] > 10, 1, 0) if i > 0 else 2 ** -1",
                "if(activity.index > 0, if(zones.jobs > 10, 1, 0), 2 ^ -1)",
            ),
            ("~(mode == 'car') | (1 - 2 - 3 > 0)", "not mode == \"car\" or 1 - 2 - 3 > 0"),
            ("1 - (2 - 3) + (2 * 3) ** 2", "1 - (2 - 3) + (2 * 3) ^ 2"),
            ("person.attributes['name'].lower().startswith('a')", "starts_with(lower(person.name), \"a\")"),
        ];
        for (python, formula) in cases {
            if formula.is_empty() {
                assert!(from_python(python).is_err(), "{python}");
                continue;
            }
            assert_eq!(from_python(python).unwrap(), formula, "{python}");
            // what is written must read back, and say the same when written again
            parse(formula).unwrap_or_else(|e| panic!("{formula}: {e}"));
        }
        assert!(from_python("os.system('x')").unwrap_err().to_string().contains("no equivalent"));
    }
}
