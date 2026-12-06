use serde::{Deserialize, Serialize};

/// What sort of control a parameter is. The UI builds a control from this alone.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamKind {
    Float { min: f64, max: f64, log: bool },
    Int { min: i64, max: i64, log: bool },
    Choice(&'static [&'static str]),
    Bool,
    Text,
    /// A one-shot action. The node reads it with [`Params::take_button`].
    Button,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ParamValue {
    F(f64),
    I(i64),
    C(usize),
    B(bool),
    T(String),
}

#[derive(Clone, Debug)]
pub struct ParamSpec {
    pub name: &'static str,
    pub label: &'static str,
    pub kind: ParamKind,
    pub default: ParamValue,
    pub help: &'static str,
}

impl ParamSpec {
    pub fn float(name: &'static str, label: &'static str, min: f64, max: f64, default: f64) -> Self {
        ParamSpec { name, label, kind: ParamKind::Float { min, max, log: false }, default: ParamValue::F(default), help: "" }
    }
    pub fn int(name: &'static str, label: &'static str, min: i64, max: i64, default: i64) -> Self {
        ParamSpec { name, label, kind: ParamKind::Int { min, max, log: false }, default: ParamValue::I(default), help: "" }
    }
    pub fn choice(name: &'static str, label: &'static str, options: &'static [&'static str], default: usize) -> Self {
        ParamSpec { name, label, kind: ParamKind::Choice(options), default: ParamValue::C(default), help: "" }
    }
    pub fn boolean(name: &'static str, label: &'static str, default: bool) -> Self {
        ParamSpec { name, label, kind: ParamKind::Bool, default: ParamValue::B(default), help: "" }
    }
    pub fn text(name: &'static str, label: &'static str, default: &str) -> Self {
        ParamSpec { name, label, kind: ParamKind::Text, default: ParamValue::T(default.into()), help: "" }
    }
    pub fn button(name: &'static str, label: &'static str) -> Self {
        ParamSpec { name, label, kind: ParamKind::Button, default: ParamValue::B(false), help: "" }
    }
    /// Show a logarithmic slider (floats and ints).
    pub fn log(mut self) -> Self {
        match &mut self.kind {
            ParamKind::Float { log, .. } | ParamKind::Int { log, .. } => *log = true,
            _ => {}
        }
        self
    }
    pub fn help(mut self, help: &'static str) -> Self {
        self.help = help;
        self
    }

    /// Bring a value into range and into this parameter's type, or `None` if it can't be.
    pub fn coerce(&self, v: ParamValue) -> Option<ParamValue> {
        use ParamValue::*;
        Some(match (&self.kind, v) {
            (ParamKind::Float { min, max, .. }, F(x)) if x.is_finite() => F(x.clamp(*min, *max)),
            (ParamKind::Float { min, max, .. }, I(x)) => F((x as f64).clamp(*min, *max)),
            (ParamKind::Int { min, max, .. }, I(x)) => I(x.clamp(*min, *max)),
            (ParamKind::Int { min, max, .. }, F(x)) if x.is_finite() => I((x.round() as i64).clamp(*min, *max)),
            (ParamKind::Choice(opts), C(i)) => C(i.min(opts.len().saturating_sub(1))),
            (ParamKind::Bool | ParamKind::Button, B(b)) => B(b),
            (ParamKind::Text, T(s)) => T(s),
            _ => return None,
        })
    }
}

/// A node's parameters and their current values.
#[derive(Clone, Debug)]
pub struct Params {
    specs: Vec<ParamSpec>,
    values: Vec<ParamValue>,
    version: u64,
}

impl Params {
    pub fn new(specs: Vec<ParamSpec>) -> Params {
        let values = specs.iter().map(|s| s.default.clone()).collect();
        Params { specs, values, version: 0 }
    }

    pub fn specs(&self) -> &[ParamSpec] {
        &self.specs
    }

    pub fn value(&self, name: &str) -> Option<&ParamValue> {
        self.specs.iter().position(|s| s.name == name).map(|i| &self.values[i])
    }

    /// Goes up by one on every change; nodes compare it to notice edits.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Set a value, clamped to its range. Returns false for an unknown name or wrong type.
    pub fn set(&mut self, name: &str, v: ParamValue) -> bool {
        let Some(i) = self.specs.iter().position(|s| s.name == name) else { return false };
        let Some(v) = self.specs[i].coerce(v) else { return false };
        if self.values[i] != v {
            self.values[i] = v;
            self.version += 1;
        }
        true
    }

    pub fn f(&self, name: &str) -> f64 {
        match self.value(name) {
            Some(ParamValue::F(x)) => *x,
            Some(ParamValue::I(x)) => *x as f64,
            _ => 0.0,
        }
    }
    pub fn i(&self, name: &str) -> i64 {
        match self.value(name) {
            Some(ParamValue::I(x)) => *x,
            Some(ParamValue::F(x)) => *x as i64,
            _ => 0,
        }
    }
    pub fn c(&self, name: &str) -> usize {
        match self.value(name) {
            Some(ParamValue::C(x)) => *x,
            _ => 0,
        }
    }
    /// The chosen option's text for a choice parameter.
    pub fn choice(&self, name: &str) -> &'static str {
        let i = self.c(name);
        self.specs
            .iter()
            .find(|s| s.name == name)
            .and_then(|s| match s.kind {
                ParamKind::Choice(o) => o.get(i).copied(),
                _ => None,
            })
            .unwrap_or("")
    }
    pub fn b(&self, name: &str) -> bool {
        matches!(self.value(name), Some(ParamValue::B(true)))
    }
    pub fn t(&self, name: &str) -> &str {
        match self.value(name) {
            Some(ParamValue::T(s)) => s,
            _ => "",
        }
    }

    /// True once after a button was pressed.
    pub fn take_button(&mut self, name: &str) -> bool {
        let Some(i) = self.specs.iter().position(|s| s.name == name) else { return false };
        let pressed = self.values[i] == ParamValue::B(true);
        self.values[i] = ParamValue::B(false);
        pressed
    }

    /// Values worth saving in a graph file (buttons left out).
    pub fn saved(&self) -> Vec<(String, ParamValue)> {
        self.specs
            .iter()
            .zip(&self.values)
            .filter(|(s, _)| s.kind != ParamKind::Button)
            .map(|(s, v)| (s.name.to_string(), v.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_clamp_float() {
        let mut p = Params::new(vec![ParamSpec::float("a", "A", 0.0, 1.0, 0.5)]);
        assert!(p.set("a", ParamValue::F(5.0)));
        assert_eq!(p.f("a"), 1.0);
        assert!(!p.set("a", ParamValue::T("x".into())));
        assert!(!p.set("nope", ParamValue::F(0.0)));
    }

    #[test]
    fn buttons_fire_once() {
        let mut p = Params::new(vec![ParamSpec::button("go", "Go")]);
        p.set("go", ParamValue::B(true));
        assert!(p.take_button("go"));
        assert!(!p.take_button("go"));
        assert!(p.saved().is_empty());
    }
}
