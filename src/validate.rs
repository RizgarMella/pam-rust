//! Validation of xml files against the MATSim document type definitions.
//!
//! A small DTD validator: element content models, required attributes and
//! enumerated attribute values are checked. The MATSim population (v6),
//! object attributes (v1) and electric vehicles (v1) definitions are built in.
use crate::error::{PamError, Result};
use crate::xml::{Element, for_each_element};
use indexmap::IndexMap;

#[derive(Debug, Clone)]
enum Model {
    Empty,
    Any,
    /// Text only, or mixed content of text and the named elements.
    Mixed(Vec<String>),
    Children(Particle),
}

#[derive(Debug, Clone)]
enum Kind {
    Name(String),
    Seq(Vec<Particle>),
    Choice(Vec<Particle>),
}

#[derive(Debug, Clone)]
struct Particle {
    kind: Kind,
    /// `' '`, `'?'`, `'*'` or `'+'`.
    repeat: char,
}

#[derive(Debug, Clone)]
struct AttributeDef {
    name: String,
    allowed: Option<Vec<String>>,
    required: bool,
}

/// A parsed document type definition.
#[derive(Debug, Clone)]
pub struct Dtd {
    elements: IndexMap<String, Model>,
    attributes: IndexMap<String, Vec<AttributeDef>>,
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn name(&mut self) -> String {
        self.ws();
        let start = self.i;
        while self.i < self.s.len() && (self.s[self.i].is_ascii_alphanumeric() || b"_-.:#".contains(&self.s[self.i])) {
            self.i += 1;
        }
        String::from_utf8_lossy(&self.s[start..self.i]).to_string()
    }
    fn peek(&mut self) -> u8 {
        self.ws();
        self.s.get(self.i).copied().unwrap_or(0)
    }
    fn repeat(&mut self) -> char {
        match self.s.get(self.i).copied() {
            Some(c @ (b'?' | b'*' | b'+')) => {
                self.i += 1;
                c as char
            }
            _ => ' ',
        }
    }
    fn particle(&mut self) -> Result<Particle> {
        if self.peek() == b'(' {
            self.i += 1;
            let mut items = vec![self.particle()?];
            let mut choice = false;
            loop {
                match self.peek() {
                    b',' => self.i += 1,
                    b'|' => {
                        choice = true;
                        self.i += 1
                    }
                    b')' => {
                        self.i += 1;
                        break;
                    }
                    _ => return Err(PamError::InvalidValue("Invalid DTD content model".into())),
                }
                items.push(self.particle()?);
            }
            let repeat = self.repeat();
            Ok(Particle { kind: if choice { Kind::Choice(items) } else { Kind::Seq(items) }, repeat })
        } else {
            let name = self.name();
            if name.is_empty() {
                return Err(PamError::InvalidValue("Invalid DTD content model".into()));
            }
            let repeat = self.repeat();
            Ok(Particle { kind: Kind::Name(name), repeat })
        }
    }
}

fn names_of(p: &Particle, out: &mut Vec<String>) {
    match &p.kind {
        Kind::Name(n) => out.push(n.clone()),
        Kind::Seq(items) | Kind::Choice(items) => items.iter().for_each(|i| names_of(i, out)),
    }
}

/// Positions reachable after matching `p` once from `at`.
fn once(p: &Particle, names: &[&str], at: usize) -> Vec<usize> {
    match &p.kind {
        Kind::Name(n) => {
            if names.get(at) == Some(&n.as_str()) {
                vec![at + 1]
            } else {
                vec![]
            }
        }
        Kind::Seq(items) => {
            let mut positions = vec![at];
            for item in items {
                let mut next: Vec<usize> = positions.iter().flat_map(|p| matches(item, names, *p)).collect();
                next.sort_unstable();
                next.dedup();
                positions = next;
                if positions.is_empty() {
                    break;
                }
            }
            positions
        }
        Kind::Choice(items) => {
            let mut out: Vec<usize> = items.iter().flat_map(|i| matches(i, names, at)).collect();
            out.sort_unstable();
            out.dedup();
            out
        }
    }
}

/// Positions reachable after matching `p` (with its repetition) from `at`.
fn matches(p: &Particle, names: &[&str], at: usize) -> Vec<usize> {
    let mut out = if matches!(p.repeat, '?' | '*') { vec![at] } else { vec![] };
    let mut frontier = once(p, names, at);
    if matches!(p.repeat, '*' | '+') {
        let mut seen = std::collections::BTreeSet::new();
        while let Some(pos) = frontier.pop() {
            if seen.insert(pos) && pos > at {
                frontier.extend(once(p, names, pos).into_iter().filter(|n| *n > pos));
            }
        }
        out.extend(seen);
    } else {
        out.extend(frontier);
    }
    out.sort_unstable();
    out.dedup();
    out
}

impl Dtd {
    /// Parse the text of a DTD.
    pub fn parse(text: &str) -> Result<Dtd> {
        let mut clean = String::new();
        let mut rest = text;
        while let Some(start) = rest.find("<!--") {
            clean.push_str(&rest[..start]);
            rest = rest[start..].find("-->").map(|end| &rest[start + end + 3..]).unwrap_or("");
        }
        clean.push_str(rest);
        let mut dtd = Dtd { elements: IndexMap::new(), attributes: IndexMap::new() };
        for decl in clean.split("<!").skip(1) {
            let decl = decl.split('>').next().unwrap_or("");
            if let Some(body) = decl.strip_prefix("ELEMENT") {
                let mut p = Parser { s: body.as_bytes(), i: 0 };
                let name = p.name();
                let spec = body[p.i..].trim();
                let model = if spec == "EMPTY" {
                    Model::Empty
                } else if spec == "ANY" {
                    Model::Any
                } else if spec.contains("#PCDATA") {
                    Model::Mixed(
                        spec.trim_matches(|c| "()* ".contains(c))
                            .split('|')
                            .map(|s| s.trim().to_string())
                            .filter(|s| s != "#PCDATA" && !s.is_empty())
                            .collect(),
                    )
                } else {
                    let mut p = Parser { s: spec.as_bytes(), i: 0 };
                    Model::Children(p.particle()?)
                };
                dtd.elements.insert(name, model);
            } else if let Some(body) = decl.strip_prefix("ATTLIST") {
                let mut p = Parser { s: body.as_bytes(), i: 0 };
                let element = p.name();
                let defs = dtd.attributes.entry(element).or_default();
                loop {
                    let name = p.name();
                    if name.is_empty() {
                        break;
                    }
                    let allowed = if p.peek() == b'(' {
                        let end = body[p.i..]
                            .find(')')
                            .ok_or_else(|| PamError::InvalidValue("Invalid DTD attribute list".into()))?;
                        let values = body[p.i + 1..p.i + end].split('|').map(|v| v.trim().to_string()).collect();
                        p.i += end + 1;
                        Some(values)
                    } else {
                        p.name();
                        None
                    };
                    let mut required = false;
                    if p.peek() == b'#' {
                        let default = p.name();
                        required = default == "#REQUIRED";
                        if default == "#FIXED" {
                            p.ws();
                        }
                    }
                    if matches!(p.peek(), b'"' | b'\'') {
                        let quote = p.s[p.i];
                        p.i += 1;
                        while p.i < p.s.len() && p.s[p.i] != quote {
                            p.i += 1;
                        }
                        p.i += 1;
                    }
                    defs.push(AttributeDef { name, allowed, required });
                }
            }
        }
        if dtd.elements.is_empty() {
            return Err(PamError::InvalidValue("DTD declares no elements".into()));
        }
        Ok(dtd)
    }

    /// Check an element and everything below it. Errors name the first
    /// problem found.
    pub fn validate(&self, element: &Element) -> Result<()> {
        let invalid = |msg: String| PamError::InvalidValue(format!("Invalid xml: {msg}"));
        let model = self
            .elements
            .get(&element.name)
            .ok_or_else(|| invalid(format!("no declaration for element '{}'", element.name)))?;
        let defs = self.attributes.get(&element.name).map(|d| d.as_slice()).unwrap_or(&[]);
        for (key, value) in &element.attributes {
            if key == "xmlns" || key.starts_with("xmlns:") || key.starts_with("xml:") {
                continue;
            }
            let def = defs
                .iter()
                .find(|d| &d.name == key)
                .ok_or_else(|| invalid(format!("element '{}' has no attribute '{key}'", element.name)))?;
            if let Some(allowed) = &def.allowed
                && !allowed.contains(value)
            {
                return Err(invalid(format!(
                    "attribute '{key}' of element '{}' is '{value}', expected one of {allowed:?}",
                    element.name
                )));
            }
        }
        if let Some(missing) = defs.iter().find(|d| d.required && !element.attributes.contains_key(&d.name)) {
            return Err(invalid(format!("element '{}' needs attribute '{}'", element.name, missing.name)));
        }
        let names: Vec<&str> = element.children.iter().map(|c| c.name.as_str()).collect();
        let has_text = element.text.as_deref().is_some_and(|t| !t.trim().is_empty());
        let content_ok = match model {
            Model::Any => true,
            Model::Empty => names.is_empty() && !has_text,
            Model::Mixed(allowed) => names.iter().all(|n| allowed.iter().any(|a| a == n)),
            Model::Children(p) => !has_text && matches(p, &names, 0).contains(&names.len()),
        };
        if !content_ok {
            let mut expected = Vec::new();
            if let Model::Children(p) = model {
                names_of(p, &mut expected);
            }
            return Err(invalid(format!(
                "content of element '{}' does not follow its definition (found {names:?}, definition uses {expected:?})",
                element.name
            )));
        }
        element.children.iter().try_for_each(|c| self.validate(c))
    }

    /// Validate every `tag` element of a (possibly gzipped) xml file, one at
    /// a time. Returns the number of elements checked.
    pub fn validate_file(&self, path: &str, tag: &str) -> Result<usize> {
        let mut n = 0;
        for_each_element(path, tag, |e| {
            n += 1;
            self.validate(e)
        })?;
        Ok(n)
    }
}

/// The MATSim population (v6) definition.
pub fn population_v6_dtd() -> Dtd {
    Dtd::parse(include_str!("dtd/population_v6.dtd")).expect("built-in DTD")
}
/// The MATSim object attributes (v1) definition.
pub fn object_attributes_dtd() -> Dtd {
    Dtd::parse(include_str!("dtd/objectattributes_v1.dtd")).expect("built-in DTD")
}
/// The MATSim electric vehicles (v1) definition.
pub fn electric_vehicles_dtd() -> Dtd {
    Dtd::parse(include_str!("dtd/electric_vehicles_v1.dtd")).expect("built-in DTD")
}

/// Validate the persons of a MATSim (v6 format) plans file against the
/// population definition, streaming through the file. Returns the number of
/// persons checked.
pub fn validate_matsim_population(path: &str) -> Result<usize> {
    population_v6_dtd().validate_file(path, "person")
}

/// Validate the objects of a MATSim attributes file.
pub fn validate_matsim_attributes(path: &str) -> Result<usize> {
    object_attributes_dtd().validate_file(path, "object")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn population_definition() {
        let dtd = population_v6_dtd();
        let mut person = Element::with_attrs("person", &[("id", "a")]);
        let mut plan = Element::with_attrs("plan", &[("selected", "yes")]);
        plan.push(Element::with_attrs("activity", &[("type", "home")]));
        let mut leg = Element::with_attrs("leg", &[("mode", "car")]);
        leg.push(Element::new("route"));
        plan.push(leg);
        plan.push(Element::with_attrs("activity", &[("type", "work")]));
        person.push(Element::new("attributes"));
        person.push(plan.clone());
        assert!(dtd.validate(&person).is_ok());
        // attributes must come first
        let mut wrong = Element::with_attrs("person", &[("id", "a")]);
        wrong.push(plan.clone());
        wrong.push(Element::new("attributes"));
        assert!(dtd.validate(&wrong).is_err());
        // required attribute
        assert!(dtd.validate(&Element::new("person")).is_err());
        // enumerated attribute
        let mut bad = Element::with_attrs("person", &[("id", "a")]);
        bad.push(Element::with_attrs("plan", &[("selected", "maybe")]));
        assert!(dtd.validate(&bad).is_err());
        // unknown attribute and unknown child
        assert!(dtd.validate(&Element::with_attrs("person", &[("id", "a"), ("colour", "red")])).is_err());
        let mut odd = Element::with_attrs("person", &[("id", "a")]);
        odd.push(Element::new("trip"));
        assert!(dtd.validate(&odd).is_err());
        assert!(object_attributes_dtd().elements.contains_key("objectAttributes"));
        assert!(electric_vehicles_dtd().elements.len() >= 2);
    }
}
