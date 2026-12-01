//! Attribute values (CONTRACT — orchestrator-owned).

/// A Part-21 attribute value. 24 bytes.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// `$` — unset optional attribute.
    Null,
    /// `*` — attribute derived in this subtype.
    Derived,
    Integer(i64),
    Real(f64),
    /// Decoded UTF-8 string.
    String(Box<str>),
    /// Enumeration literal without dots, upper-case (`ELEMENT`, `T`, `F`, `U`).
    Enum(Box<str>),
    /// Binary literal as hex digits (first digit = unused bit count).
    Binary(Box<str>),
    /// `#id`
    Ref(u32),
    List(Box<[Value]>),
    /// Typed parameter, e.g. `IFCLABEL('x')` → ("IFCLABEL", String("x")).
    Typed(Box<(Box<str>, Value)>),
}

impl Value {
    /// Strip any `Typed` wrappers.
    #[inline]
    pub fn inner(&self) -> &Value {
        let mut v = self;
        while let Value::Typed(t) = v {
            v = &t.1;
        }
        v
    }
    /// Type name of a typed value (upper-case), if wrapped.
    pub fn type_name(&self) -> Option<&str> {
        match self {
            Value::Typed(t) => Some(&t.0),
            _ => None,
        }
    }
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }
    pub fn as_ref(&self) -> Option<u32> {
        match self.inner() {
            Value::Ref(r) => Some(*r),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self.inner() {
            Value::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_enum(&self) -> Option<&str> {
        match self.inner() {
            Value::Enum(s) => Some(s),
            _ => None,
        }
    }
    /// Integer or real as f64.
    pub fn as_f64(&self) -> Option<f64> {
        match self.inner() {
            Value::Real(r) => Some(*r),
            Value::Integer(i) => Some(*i as f64),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self.inner() {
            Value::Integer(i) => Some(*i),
            _ => None,
        }
    }
    /// `.T.`/`.F.` → Some(bool); `.U.` or other → None.
    pub fn as_bool(&self) -> Option<bool> {
        match self.inner() {
            Value::Enum(s) if &**s == "T" || &**s == "TRUE" => Some(true),
            Value::Enum(s) if &**s == "F" || &**s == "FALSE" => Some(false),
            _ => None,
        }
    }
    pub fn as_list(&self) -> Option<&[Value]> {
        match self.inner() {
            Value::List(l) => Some(l),
            _ => None,
        }
    }
    /// All entity references in this value (recursively through lists/typed).
    pub fn refs(&self, out: &mut Vec<u32>) {
        match self {
            Value::Ref(r) => out.push(*r),
            Value::List(l) => l.iter().for_each(|v| v.refs(out)),
            Value::Typed(t) => t.1.refs(out),
            _ => {}
        }
    }
    /// List of f64 (e.g. coordinates).
    pub fn as_f64_list(&self) -> Option<Vec<f64>> {
        self.as_list()?.iter().map(|v| v.as_f64()).collect()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn size() {
        assert!(std::mem::size_of::<super::Value>() <= 24);
    }
}
