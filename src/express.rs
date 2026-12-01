//! EXPRESS (ISO 10303-11) schema reader for the data-definition subset used by IFC.
//!
//! Types, entities (explicit/derive/inverse/unique/where), and FUNCTION/RULE
//! blocks (kept as source). Expressions are kept as raw text for the validator.

use crate::schema::*;
use std::collections::HashMap;

#[derive(Debug, thiserror::Error)]
#[error("EXPRESS parse error: {0}")]
pub struct ExpressError(pub String);

fn strip_comments(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let mut in_str = false;
    let mut start = 0;
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\'' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == b'\'' {
            in_str = true;
            i += 1;
            continue;
        }
        if c == b'(' && i + 1 < b.len() && b[i + 1] == b'*' {
            out.push_str(&src[start..i]);
            let mut j = i + 2;
            let mut depth = 1;
            while j + 1 < b.len() && depth > 0 {
                if b[j] == b'(' && b[j + 1] == b'*' {
                    depth += 1;
                    j += 2;
                } else if b[j] == b'*' && b[j + 1] == b')' {
                    depth -= 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            out.push(' ');
            i = j;
            start = i;
            continue;
        }
        if c == b'-' && i + 1 < b.len() && b[i + 1] == b'-' {
            out.push_str(&src[start..i]);
            let mut j = i;
            while j < b.len() && b[j] != b'\n' {
                j += 1;
            }
            i = j;
            start = i;
            continue;
        }
        i += 1;
    }
    out.push_str(&src[start..]);
    out
}

/// Split on `sep` at paren/bracket depth 0, outside string literals.
fn split_top(s: &str, sep: u8) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut depth = 0i32;
    let mut in_str = false;
    let mut start = 0;
    for (i, &c) in b.iter().enumerate() {
        if in_str {
            if c == b'\'' {
                in_str = false;
            }
            continue;
        }
        match c {
            b'\'' => in_str = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ if c == sep && depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

fn is_ident_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// Find keyword `kw` as a whole word at or after `from` (outside strings).
fn find_word(s: &str, kw: &str, from: usize) -> Option<usize> {
    let b = s.as_bytes();
    let k = kw.as_bytes();
    let mut i = from;
    let mut in_str = false;
    while i + k.len() <= b.len() {
        let c = b[i];
        if in_str {
            if c == b'\'' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == b'\'' {
            in_str = true;
            i += 1;
            continue;
        }
        if b[i..i + k.len()].eq_ignore_ascii_case(k)
            && (i == 0 || !is_ident_byte(b[i - 1]))
            && (i + k.len() == b.len() || !is_ident_byte(b[i + k.len()]))
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn starts_with_word(s: &str, kw: &str) -> bool {
    let t = s.trim_start();
    t.len() >= kw.len()
        && t.as_bytes()[..kw.len()].eq_ignore_ascii_case(kw.as_bytes())
        && (t.len() == kw.len() || !is_ident_byte(t.as_bytes()[kw.len()]))
}

fn strip_word<'a>(s: &'a str, kw: &str) -> &'a str {
    let t = s.trim_start();
    t[kw.len()..].trim_start()
}

fn parse_bound(s: &str) -> Option<i64> {
    let s = s.trim();
    if s == "?" {
        None
    } else {
        s.parse().ok()
    }
}

pub fn parse_typeref(s: &str) -> Result<TypeRef, ExpressError> {
    let s = s.trim();
    for (kw, kind) in [
        ("LIST", AggKind::List),
        ("SET", AggKind::Set),
        ("ARRAY", AggKind::Array),
        ("BAG", AggKind::Bag),
    ] {
        if starts_with_word(s, kw) {
            let rest = strip_word(s, kw);
            let (lower, upper, rest) = if rest.starts_with('[') {
                let close = rest.find(']').ok_or_else(|| ExpressError(format!("bad bounds: {s}")))?;
                let inner = &rest[1..close];
                let mut parts = inner.splitn(2, ':');
                let lo = parts.next().unwrap_or("0");
                let hi = parts.next().unwrap_or("?");
                (parse_bound(lo).unwrap_or(0), parse_bound(hi), rest[close + 1..].trim_start())
            } else {
                (0, None, rest)
            };
            if !starts_with_word(rest, "OF") {
                return Err(ExpressError(format!("expected OF in {s}")));
            }
            let mut rest = strip_word(rest, "OF");
            let mut optional_elems = false;
            let mut unique = false;
            loop {
                if starts_with_word(rest, "OPTIONAL") {
                    optional_elems = true;
                    rest = strip_word(rest, "OPTIONAL");
                } else if starts_with_word(rest, "UNIQUE") {
                    unique = true;
                    rest = strip_word(rest, "UNIQUE");
                } else {
                    break;
                }
            }
            return Ok(TypeRef::Aggregate {
                kind,
                lower,
                upper,
                unique,
                optional_elems,
                elem: Box::new(parse_typeref(rest)?),
            });
        }
    }
    let word: String = s.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    let up = word.to_ascii_uppercase();
    Ok(match up.as_str() {
        "INTEGER" => TypeRef::Simple(SimpleType::Integer),
        "REAL" => TypeRef::Simple(SimpleType::Real),
        "NUMBER" => TypeRef::Simple(SimpleType::Number),
        "STRING" => TypeRef::Simple(SimpleType::String),
        "BOOLEAN" => TypeRef::Simple(SimpleType::Boolean),
        "LOGICAL" => TypeRef::Simple(SimpleType::Logical),
        "BINARY" => TypeRef::Simple(SimpleType::Binary),
        "GENERIC" | "GENERIC_ENTITY" | "AGGREGATE" => TypeRef::Generic,
        "" => return Err(ExpressError(format!("empty type: {s:?}"))),
        _ => TypeRef::Named(up),
    })
}

fn parse_where(section: &str) -> Vec<WhereRule> {
    let mut out = vec![];
    for stmt in split_top(section, b';') {
        let stmt = stmt.trim();
        if stmt.is_empty() {
            continue;
        }
        // label : expr   (label optional in EXPRESS; IFC always labels)
        let (label, expr) = match split_label(stmt) {
            Some((l, e)) => (l.to_string(), e.trim().to_string()),
            None => (String::new(), stmt.to_string()),
        };
        out.push(WhereRule { label, expr });
    }
    out
}

/// `label : rest` where label is an identifier (and the colon is not `:=`).
fn split_label(stmt: &str) -> Option<(&str, &str)> {
    let i = stmt.find(':')?;
    if stmt.as_bytes().get(i + 1) == Some(&b'=') {
        return None;
    }
    let label = stmt[..i].trim();
    if !label.is_empty() && label.bytes().all(is_ident_byte) {
        Some((label, &stmt[i + 1..]))
    } else {
        None
    }
}

struct RawEntity {
    name: String,
    is_abstract: bool,
    supertype: Option<String>,
    supertype_constraint: Option<String>,
    explicit: Vec<(String, TypeRef, bool)>,
    redeclared: Vec<(String, String, TypeRef)>,
    derived: Vec<DerivedAttr>,
    inverses: Vec<InverseDef>,
    unique: Vec<UniqueRule>,
    where_rules: Vec<WhereRule>,
}

fn parse_entity(block: &str) -> Result<RawEntity, ExpressError> {
    // block: "ENTITY Name ... ; body END_ENTITY" (END_ENTITY already cut)
    let parts = split_top(block, b';');
    let header = parts[0].trim();
    let header = strip_word(header, "ENTITY");
    let name: String = header.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    let after = &header[name.len()..];
    let is_abstract = find_word(after, "ABSTRACT", 0).is_some();
    let mut supertype = None;
    let mut supertype_constraint = None;
    if let Some(p) = find_word(after, "SUBTYPE", 0) {
        // Make sure this is "SUBTYPE OF", not part of "SUPERTYPE OF (ONEOF(...))"
        let rest = after[p + 7..].trim_start();
        if starts_with_word(rest, "OF") {
            let rest = strip_word(rest, "OF");
            let open = rest.find('(').unwrap_or(0);
            let close = rest.find(')').unwrap_or(rest.len());
            let n = rest[open + 1..close].trim();
            supertype = Some(n.split(',').next().unwrap_or(n).trim().to_ascii_uppercase());
        }
    }
    if let Some(p) = find_word(after, "SUPERTYPE", 0) {
        let rest = &after[p..];
        let end = find_word(rest, "SUBTYPE", 1).unwrap_or(rest.len());
        supertype_constraint = Some(rest[..end].trim().to_string());
    }

    let mut e = RawEntity {
        name,
        is_abstract,
        supertype,
        supertype_constraint,
        explicit: vec![],
        redeclared: vec![],
        derived: vec![],
        inverses: vec![],
        unique: vec![],
        where_rules: vec![],
    };
    #[derive(PartialEq)]
    enum Sec {
        Explicit,
        Derive,
        Inverse,
        Unique,
        Where,
    }
    let mut sec = Sec::Explicit;
    for raw in &parts[1..] {
        let mut stmt = raw.trim();
        if stmt.is_empty() {
            continue;
        }
        loop {
            if starts_with_word(stmt, "DERIVE") {
                sec = Sec::Derive;
                stmt = strip_word(stmt, "DERIVE");
            } else if starts_with_word(stmt, "INVERSE") {
                sec = Sec::Inverse;
                stmt = strip_word(stmt, "INVERSE");
            } else if starts_with_word(stmt, "UNIQUE") {
                sec = Sec::Unique;
                stmt = strip_word(stmt, "UNIQUE");
            } else if starts_with_word(stmt, "WHERE") {
                sec = Sec::Where;
                stmt = strip_word(stmt, "WHERE");
            } else {
                break;
            }
        }
        if stmt.is_empty() {
            continue;
        }
        match sec {
            Sec::Explicit => {
                let colon = stmt
                    .find(':')
                    .ok_or_else(|| ExpressError(format!("attr without colon in {}: {stmt}", e.name)))?;
                let lhs = stmt[..colon].trim();
                let mut rhs = stmt[colon + 1..].trim();
                let mut optional = false;
                if starts_with_word(rhs, "OPTIONAL") {
                    optional = true;
                    rhs = strip_word(rhs, "OPTIONAL");
                }
                let ty = parse_typeref(rhs)?;
                if let Some(rest) = lhs.strip_prefix("SELF\\") {
                    let (ent, attr) = rest.split_once('.').unwrap_or((rest, ""));
                    e.redeclared.push((ent.trim().to_ascii_uppercase(), attr.trim().to_string(), ty));
                } else {
                    for n in lhs.split(',') {
                        e.explicit.push((n.trim().to_string(), ty.clone(), optional));
                    }
                }
            }
            Sec::Derive => {
                let colon = stmt.find(':').ok_or_else(|| ExpressError(format!("bad derive {stmt}")))?;
                let lhs = stmt[..colon].trim();
                let rest = &stmt[colon + 1..];
                let (ty, expr) = match rest.find(":=") {
                    Some(i) => (&rest[..i], rest[i + 2..].trim()),
                    None => (rest, ""),
                };
                let ty = parse_typeref(ty)?;
                let (redeclares, name) = if let Some(r) = lhs.strip_prefix("SELF\\") {
                    let (ent, attr) = r.split_once('.').unwrap_or((r, ""));
                    (Some(ent.trim().to_ascii_uppercase()), attr.trim().to_string())
                } else {
                    (None, lhs.to_string())
                };
                e.derived.push(DerivedAttr {
                    name,
                    ty,
                    expr: expr.to_string(),
                    redeclares,
                });
            }
            Sec::Inverse => {
                let colon = stmt.find(':').ok_or_else(|| ExpressError(format!("bad inverse {stmt}")))?;
                let name = stmt[..colon].trim().to_string();
                let mut rhs = stmt[colon + 1..].trim();
                let mut aggregate = None;
                for (kw, kind) in [("SET", AggKind::Set), ("BAG", AggKind::Bag), ("LIST", AggKind::List)] {
                    if starts_with_word(rhs, kw) {
                        let r = strip_word(rhs, kw);
                        let (lo, hi, r2) = if r.starts_with('[') {
                            let close = r.find(']').unwrap();
                            let inner = &r[1..close];
                            let (a, b) = inner.split_once(':').unwrap_or((inner, "?"));
                            (parse_bound(a).unwrap_or(0), parse_bound(b), r[close + 1..].trim_start())
                        } else {
                            (0, None, r)
                        };
                        aggregate = Some((kind, lo, hi));
                        rhs = strip_word(r2, "OF");
                        break;
                    }
                }
                let for_pos = find_word(rhs, "FOR", 0).ok_or_else(|| ExpressError(format!("inverse without FOR: {stmt}")))?;
                let entity = rhs[..for_pos].trim().to_ascii_uppercase();
                let mut attribute = rhs[for_pos + 3..].trim();
                // `FOR Ent.Attr` form (rare)
                if let Some((_, a)) = attribute.split_once('.') {
                    attribute = a.trim();
                }
                e.inverses.push(InverseDef {
                    name,
                    entity,
                    attribute: attribute.to_string(),
                    aggregate,
                });
            }
            Sec::Unique => {
                if let Some((label, rest)) = split_label(stmt) {
                    e.unique.push(UniqueRule {
                        label: label.to_string(),
                        attrs: rest.split(',').map(|s| s.trim().to_string()).collect(),
                    });
                }
            }
            Sec::Where => {
                e.where_rules.extend(parse_where(stmt));
            }
        }
    }
    Ok(e)
}

fn parse_type(block: &str) -> Result<TypeDef, ExpressError> {
    // "TYPE Name = body; [WHERE ...]"
    let body = strip_word(block.trim(), "TYPE");
    let eq = body.find('=').ok_or_else(|| ExpressError(format!("type without '=': {body}")))?;
    let name = body[..eq].trim().to_string();
    let rest = &body[eq + 1..];
    let parts = split_top(rest, b';');
    let def = parts[0].trim();
    let mut where_rules = vec![];
    let tail: Vec<&str> = parts[1..].to_vec();
    let tail = tail.join(";");
    if let Some(p) = find_word(&tail, "WHERE", 0) {
        where_rules = parse_where(&tail[p + 5..]);
    }
    let kind = if starts_with_word(def, "ENUMERATION") {
        let open = def.find('(').ok_or_else(|| ExpressError(format!("enum: {def}")))?;
        let close = def.rfind(')').unwrap_or(def.len());
        TypeKind::Enumeration(
            def[open + 1..close]
                .split(',')
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty())
                .collect(),
        )
    } else if find_word(def, "SELECT", 0).is_some() {
        let p = find_word(def, "SELECT", 0).unwrap();
        let r = &def[p..];
        let items = match (r.find('('), r.find(')')) {
            (Some(o), Some(c)) => r[o + 1..c]
                .split(',')
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty())
                .collect(),
            _ => vec![],
        };
        TypeKind::Select(items)
    } else {
        TypeKind::Defined(parse_typeref(def)?)
    };
    Ok(TypeDef {
        upper: name.to_ascii_uppercase(),
        name,
        kind,
        where_rules,
    })
}

/// Parse an EXPRESS schema file into a resolved [`Schema`].
pub fn parse_schema(src: &str) -> Result<Schema, ExpressError> {
    let text = strip_comments(src);
    let mut name = String::new();
    if let Some(p) = find_word(&text, "SCHEMA", 0) {
        let rest = text[p + 6..].trim_start();
        name = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    }
    let mut raw_entities = vec![];
    let mut types = vec![];
    let mut algorithms = vec![];
    let mut pos = 0;
    let kws = [
        ("TYPE", "END_TYPE"),
        ("ENTITY", "END_ENTITY"),
        ("FUNCTION", "END_FUNCTION"),
        ("RULE", "END_RULE"),
    ];
    // cached next occurrence of each keyword (None = not found again)
    let mut next: Vec<Option<usize>> = kws.iter().map(|(kw, _)| find_word(&text, kw, 0)).collect();
    loop {
        // next declaration start
        let mut best: Option<(usize, usize)> = None;
        for (k, (kw, _)) in kws.iter().enumerate() {
            if matches!(next[k], Some(p) if p < pos) {
                next[k] = find_word(&text, kw, pos);
            }
            if let Some(p) = next[k] {
                if best.is_none_or(|(bp, _)| p < bp) {
                    best = Some((p, k));
                }
            }
        }
        let Some((start, k)) = best else { break };
        let (kw, end_kw) = kws[k];
        let end = find_word(&text, end_kw, start).ok_or_else(|| ExpressError(format!("unterminated {kw}")))?;
        let block = &text[start..end];
        match kw {
            "TYPE" => types.push(parse_type(block)?),
            "ENTITY" => raw_entities.push(parse_entity(block)?),
            _ => {
                let rest = strip_word(block, kw);
                let n: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
                algorithms.push(Algorithm {
                    name: n,
                    is_rule: kw == "RULE",
                    source: text[start..end + end_kw.len()].to_string(),
                });
            }
        }
        pos = end + end_kw.len();
    }
    resolve(name, raw_entities, types, algorithms)
}

fn resolve(name: String, raw: Vec<RawEntity>, types: Vec<TypeDef>, algorithms: Vec<Algorithm>) -> Result<Schema, ExpressError> {
    let mut entity_index = HashMap::new();
    for (i, e) in raw.iter().enumerate() {
        entity_index.insert(e.name.to_ascii_uppercase(), i as EntityIdx);
    }
    let mut type_index = HashMap::new();
    for (i, t) in types.iter().enumerate() {
        type_index.insert(t.upper.clone(), i as TypeIdx);
    }
    let n = raw.len();
    let supers: Vec<Option<EntityIdx>> = raw
        .iter()
        .map(|e| e.supertype.as_ref().and_then(|s| entity_index.get(s).copied()))
        .collect();
    for (i, e) in raw.iter().enumerate() {
        if e.supertype.is_some() && supers[i].is_none() {
            return Err(ExpressError(format!("unknown supertype {:?} of {}", e.supertype, e.name)));
        }
    }
    // topological order: ancestors first
    let mut order = vec![];
    let mut done = vec![false; n];
    fn visit(i: usize, supers: &[Option<EntityIdx>], done: &mut [bool], order: &mut Vec<usize>) {
        if done[i] {
            return;
        }
        if let Some(s) = supers[i] {
            visit(s as usize, supers, done, order);
        }
        done[i] = true;
        order.push(i);
    }
    for i in 0..n {
        visit(i, &supers, &mut done, &mut order);
    }
    let mut entities: Vec<Option<EntityDef>> = (0..n).map(|_| None).collect();
    for &i in &order {
        let e = &raw[i];
        let own_attrs: Vec<AttrDef> = e
            .explicit
            .iter()
            .map(|(n, t, o)| AttrDef {
                name: n.clone(),
                ty: t.clone(),
                optional: *o,
                owner: i as EntityIdx,
                derived_in_subtype: false,
            })
            .collect();
        let mut all_attrs = match supers[i] {
            Some(s) => entities[s as usize].as_ref().unwrap().all_attrs.clone(),
            None => vec![],
        };
        // apply explicit redeclarations (type narrowing)
        for (_, attr, ty) in &e.redeclared {
            if let Some(a) = all_attrs.iter_mut().find(|a| a.name.eq_ignore_ascii_case(attr)) {
                a.ty = ty.clone();
            }
        }
        // derived redeclarations
        for d in &e.derived {
            if d.redeclares.is_some() {
                if let Some(a) = all_attrs.iter_mut().find(|a| a.name.eq_ignore_ascii_case(&d.name)) {
                    a.derived_in_subtype = true;
                }
            }
        }
        all_attrs.extend(own_attrs.iter().cloned());
        entities[i] = Some(EntityDef {
            name: e.name.clone(),
            upper: e.name.to_ascii_uppercase(),
            is_abstract: e.is_abstract,
            supertype: supers[i],
            subtypes: vec![],
            supertype_constraint: e.supertype_constraint.clone(),
            own_attrs,
            all_attrs,
            redeclared: e.redeclared.clone(),
            derived: e.derived.clone(),
            inverses: e.inverses.clone(),
            unique: e.unique.clone(),
            where_rules: e.where_rules.clone(),
        });
    }
    let mut entities: Vec<EntityDef> = entities.into_iter().map(|e| e.unwrap()).collect();
    for (i, sup) in supers.iter().enumerate() {
        if let Some(s) = sup {
            entities[*s as usize].subtypes.push(i as EntityIdx);
        }
    }
    let mut descendants = vec![vec![]; n];
    for i in 0..n {
        let mut cur = Some(i as EntityIdx);
        while let Some(c) = cur {
            descendants[c as usize].push(i as EntityIdx);
            cur = supers[c as usize];
        }
    }
    Ok(Schema {
        name,
        entities,
        types,
        algorithms,
        entity_index,
        type_index,
        descendants,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{builtin, SchemaId};

    #[test]
    fn builtin_schemas_load() {
        for (id, n) in [(SchemaId::Ifc2x3, 653), (SchemaId::Ifc4, 776), (SchemaId::Ifc4x3, 876)] {
            let s = builtin(id);
            assert_eq!(s.entities.len(), n, "{:?}", id);
            let wall = s.entity("IfcWall").unwrap();
            assert!(wall.all_attrs.len() >= 8);
            assert_eq!(wall.all_attrs[0].name, "GlobalId");
        }
        let s = builtin(SchemaId::Ifc4);
        let si = s.entity("IFCSIUNIT").unwrap();
        let dims = si.all_attrs.iter().find(|a| a.name == "Dimensions").unwrap();
        assert!(dims.derived_in_subtype);
        assert!(s.inverse(s.entity_idx("IfcWall").unwrap(), "IsDefinedBy").is_some());
    }

    #[test]
    fn typeref() {
        let t = parse_typeref("LIST [2:3] OF IfcLengthMeasure").unwrap();
        assert!(matches!(
            t,
            TypeRef::Aggregate {
                kind: AggKind::List,
                lower: 2,
                upper: Some(3),
                ..
            }
        ));
    }
}
