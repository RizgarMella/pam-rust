//! The route of a leg through the network, kept as MATSim wrote it.
use crate::sym::{self, StrMap};
use indexmap::IndexMap;

/// The text of a route element.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum RouteText {
    /// No route text.
    #[default]
    None,
    /// Text kept as written, for example the description of a public transport service.
    Raw(Box<str>),
    /// A network route held as link numbers (see [`sym::link_number`]).
    Links(Box<[u32]>),
}

/// The route element of a simulated MATSim leg.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Route {
    /// The route element of the leg, if it had one.
    pub xml: Option<Box<RouteXml>>,
    /// MATSim v11 style routes encode transit differently.
    pub v11: bool,
}

/// A MATSim `<route>` element: its attributes and its text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RouteXml {
    /// Attributes such as `type`, `start_link`, `end_link`, `trav_time` and `distance`.
    pub attributes: StrMap,
    /// The route itself: a link sequence, a transit description or nothing.
    pub text: RouteText,
}

impl RouteXml {
    /// Build from xml attributes and text. Network routes (type `links`) are
    /// stored as link numbers where that reproduces the text exactly.
    pub fn new<'a>(attributes: impl IntoIterator<Item = (&'a str, &'a str)>, text: Option<&str>) -> RouteXml {
        let attributes: StrMap = attributes.into_iter().collect();
        let text = match text {
            None => RouteText::None,
            Some(t) => {
                let plain = !t.is_empty()
                    && !t.starts_with(' ')
                    && !t.ends_with(' ')
                    && !t.contains("  ")
                    && !t.contains(['\n', '\t', '\r']);
                if attributes.get("type") == Some("links") && plain {
                    RouteText::Links(t.split(' ').map(sym::link_number).collect())
                } else {
                    RouteText::Raw(t.into())
                }
            }
        };
        RouteXml { attributes, text }
    }
    /// The text of the route element, if any.
    pub fn text(&self) -> Option<std::borrow::Cow<'_, str>> {
        match &self.text {
            RouteText::None => None,
            RouteText::Raw(t) => Some(std::borrow::Cow::Borrowed(t)),
            RouteText::Links(ids) => Some(std::borrow::Cow::Owned(sym::link_names(ids).join(" "))),
        }
    }
}

impl Route {
    /// True if the leg had a route element.
    pub fn exists(&self) -> bool {
        self.xml.is_some()
    }
    /// A route attribute by name.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.xml.as_ref().and_then(|x| x.attributes.get(key))
    }
    /// The route type: `links` (a path through the network), `generic` (teleported, such as a walk)
    /// or `default_pt` (public transport).
    pub fn route_type(&self) -> Option<&str> {
        self.get("type")
    }
    /// True for a public transport route.
    pub fn is_transit(&self) -> bool {
        self.route_type() == Some(if self.v11 { "experimentalPt1" } else { "default_pt" })
    }
    /// True for a route that follows network links.
    pub fn is_routed(&self) -> bool {
        self.route_type() == Some("links")
    }
    /// True for a route with no path, travelled at an assumed speed.
    pub fn is_teleported(&self) -> bool {
        self.route_type() == Some("generic")
    }
    fn text(&self) -> std::borrow::Cow<'_, str> {
        self.xml.as_ref().and_then(|x| x.text()).unwrap_or_default()
    }
    /// Sequence of link ids for network routed legs.
    pub fn network_route(&self) -> Vec<String> {
        if self.is_routed() {
            return self.text().split(' ').map(|s| s.to_string()).collect();
        }
        Vec::new()
    }
    /// True if the network route passes any of the given links.
    pub fn uses_any_link(&self, links: &[String]) -> bool {
        if !self.is_routed() {
            return false;
        }
        match self.xml.as_ref().map(|x| &x.text) {
            Some(RouteText::Links(ids)) => {
                let wanted: Vec<u32> = links.iter().map(|l| sym::link_number(l)).collect();
                ids.iter().any(|i| wanted.contains(i))
            }
            _ => self.text().split(' ').any(|l| links.iter().any(|x| x == l)),
        }
    }
    /// Transit route details (empty for non transit legs).
    pub fn transit(&self) -> IndexMap<String, String> {
        let mut out = IndexMap::new();
        if !self.is_transit() {
            return out;
        }
        let text = self.text();
        if self.v11 {
            let parts: Vec<&str> = text.split("===").collect();
            for (i, k) in ["accessFacilityId", "transitLineId", "transitRouteId", "egressFacilityId"].iter().enumerate()
            {
                if let Some(v) = parts.get(i + 1) {
                    out.insert(k.to_string(), v.to_string());
                }
            }
        } else if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(text.trim()) {
            for (k, v) in map {
                let s = match v {
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                };
                out.insert(k, s);
            }
        }
        out
    }
    /// The routed distance in metres, if recorded.
    pub fn distance(&self) -> Option<f64> {
        self.get("distance").and_then(|d| d.parse().ok())
    }
}
