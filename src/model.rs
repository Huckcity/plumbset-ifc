//! The IFC model: instances resolved against a schema (CONTRACT — orchestrator-owned).

use crate::schema::{builtin, EntityDef, EntityIdx, Schema, SchemaId};
use crate::step::{self, ParseError};
use crate::value::Value;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// Marker for instances whose entity name is not in the schema (or complex instances).
pub const UNKNOWN_TYPE: EntityIdx = u32::MAX;

#[derive(Debug, Clone)]
pub struct Instance {
    /// STEP id (`#id`), file-local.
    pub id: u32,
    /// Index into `schema.entities`, or [`UNKNOWN_TYPE`].
    pub ty: EntityIdx,
    pub attrs: Box<[Value]>,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Header {
    pub description: Vec<String>,
    pub implementation_level: String,
    pub file_name: String,
    pub time_stamp: String,
    pub author: Vec<String>,
    pub organization: Vec<String>,
    pub preprocessor_version: String,
    pub originating_system: String,
    pub authorization: String,
    /// FILE_SCHEMA identifiers as written.
    pub schema_identifiers: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error(transparent)]
    Parse(#[from] ParseError),
    #[error("unsupported or missing FILE_SCHEMA: {0:?}")]
    UnsupportedSchema(Vec<String>),
    #[error("{0}")]
    Other(String),
}

/// Compressed inverse index: for each instance position, who references it.
struct Inverse {
    offsets: Vec<u32>,
    /// (referrer position, attribute index)
    entries: Vec<(u32, u16)>,
}

pub struct Model {
    pub header: Header,
    pub schema: Arc<Schema>,
    pub schema_id: SchemaId,
    /// Instances in file order.
    pub instances: Vec<Instance>,
    /// Entity names of instances with `ty == UNKNOWN_TYPE` (by position).
    pub unknown_types: HashMap<u32, String>,
    /// Non-fatal parse problems.
    pub warnings: Vec<String>,
    dense: Vec<u32>,
    sparse: HashMap<u32, u32>,
    by_type: Vec<Vec<u32>>,
    inverse: OnceLock<Inverse>,
    guid_index: OnceLock<HashMap<Box<str>, u32>>,
}

impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Model({}, {} instances)", self.schema.name, self.instances.len())
    }
}

fn strs(v: Option<&Value>) -> Vec<String> {
    match v.map(|v| v.inner()) {
        Some(Value::List(l)) => l.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect(),
        Some(Value::String(s)) => vec![s.to_string()],
        _ => vec![],
    }
}
fn str1(v: Option<&Value>) -> String {
    v.and_then(|v| v.as_str()).unwrap_or("").to_string()
}

impl Model {
    /// Parse an IFC-SPF file (`.ifc`).
    pub fn parse(bytes: &[u8]) -> Result<Model, ModelError> {
        let raw = step::parse(bytes)?;
        let mut header = Header::default();
        for (k, p) in &raw.header.entries {
            match k.as_str() {
                "FILE_DESCRIPTION" => {
                    header.description = strs(p.first());
                    header.implementation_level = str1(p.get(1));
                }
                "FILE_NAME" => {
                    header.file_name = str1(p.first());
                    header.time_stamp = str1(p.get(1));
                    header.author = strs(p.get(2));
                    header.organization = strs(p.get(3));
                    header.preprocessor_version = str1(p.get(4));
                    header.originating_system = str1(p.get(5));
                    header.authorization = str1(p.get(6));
                }
                "FILE_SCHEMA" => header.schema_identifiers = strs(p.first()),
                _ => {}
            }
        }
        let sid = header
            .schema_identifiers
            .iter()
            .find_map(|s| SchemaId::from_file_schema(s))
            .ok_or_else(|| ModelError::UnsupportedSchema(header.schema_identifiers.clone()))?;
        Ok(Self::from_raw(header, sid, raw.records, raw.warnings))
    }

    fn from_raw(header: Header, sid: SchemaId, records: Vec<step::RawRecord>, mut warnings: Vec<String>) -> Model {
        let schema = builtin(sid);
        let mut instances = Vec::with_capacity(records.len());
        let mut unknown_types = HashMap::new();
        let mut by_type = vec![Vec::new(); schema.entities.len()];
        let mut max_id = 0u32;
        let mut name_cache: HashMap<Box<str>, EntityIdx> = HashMap::new();
        for r in records {
            max_id = max_id.max(r.id);
            let pos = instances.len() as u32;
            let (ty, attrs) = match r.ty {
                Some(name) => {
                    let idx = match name_cache.get(&name) {
                        Some(i) => *i,
                        None => {
                            let i = schema.entity_idx(&name).unwrap_or(UNKNOWN_TYPE);
                            name_cache.insert(name.clone(), i);
                            i
                        }
                    };
                    if idx == UNKNOWN_TYPE {
                        unknown_types.insert(pos, name.to_string());
                    } else {
                        let n = schema.entities[idx as usize].all_attrs.len();
                        if r.attrs.len() != n {
                            warnings.push(format!("#{}={}: {} attributes, schema expects {}", r.id, name, r.attrs.len(), n));
                        }
                    }
                    (idx, r.attrs)
                }
                None => {
                    let names: Vec<&str> = r.parts.iter().map(|p| &*p.0).collect();
                    unknown_types.insert(pos, format!("({})", names.join(",")));
                    (UNKNOWN_TYPE, r.parts.into_iter().flat_map(|p| p.1).collect())
                }
            };
            if ty != UNKNOWN_TYPE {
                by_type[ty as usize].push(pos);
            }
            instances.push(Instance {
                id: r.id,
                ty,
                attrs: attrs.into_boxed_slice(),
            });
        }
        let (dense, sparse) = if (max_id as usize) <= instances.len() * 4 + 1024 {
            let mut d = vec![u32::MAX; max_id as usize + 1];
            for (p, inst) in instances.iter().enumerate() {
                if d[inst.id as usize] != u32::MAX {
                    warnings.push(format!("duplicate id #{}", inst.id));
                }
                d[inst.id as usize] = p as u32;
            }
            (d, HashMap::new())
        } else {
            let mut m = HashMap::with_capacity(instances.len());
            for (p, inst) in instances.iter().enumerate() {
                if m.insert(inst.id, p as u32).is_some() {
                    warnings.push(format!("duplicate id #{}", inst.id));
                }
            }
            (vec![], m)
        };
        Model {
            header,
            schema,
            schema_id: sid,
            instances,
            unknown_types,
            warnings,
            dense,
            sparse,
            by_type,
            inverse: OnceLock::new(),
            guid_index: OnceLock::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.instances.len()
    }
    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    /// Position of instance `#id`.
    #[inline]
    pub fn pos_of(&self, id: u32) -> Option<u32> {
        if !self.dense.is_empty() {
            match self.dense.get(id as usize) {
                Some(&p) if p != u32::MAX => Some(p),
                _ => None,
            }
        } else {
            self.sparse.get(&id).copied()
        }
    }

    #[inline]
    pub fn by_id(&self, id: u32) -> Option<EntityRef<'_>> {
        self.pos_of(id).map(|pos| EntityRef { model: self, pos })
    }

    #[inline]
    pub fn at(&self, pos: u32) -> EntityRef<'_> {
        EntityRef { model: self, pos }
    }

    pub fn iter(&self) -> impl Iterator<Item = EntityRef<'_>> + '_ {
        (0..self.instances.len() as u32).map(move |pos| EntityRef { model: self, pos })
    }

    /// All instances of `entity` including subtypes, in file order per type.
    pub fn by_type<'a>(&'a self, entity: &str) -> impl Iterator<Item = EntityRef<'a>> + 'a {
        let list: &[EntityIdx] = match self.schema.entity_idx(entity) {
            Some(i) => self.schema.descendants(i),
            None => &[],
        };
        list.iter()
            .flat_map(move |&t| self.by_type[t as usize].iter().map(move |&pos| EntityRef { model: self, pos }))
    }

    /// Instances whose type is exactly `entity` (no subtypes).
    pub fn by_type_exact<'a>(&'a self, entity: &str) -> impl Iterator<Item = EntityRef<'a>> + 'a {
        let list: &[u32] = match self.schema.entity_idx(entity) {
            Some(i) => &self.by_type[i as usize],
            None => &[],
        };
        list.iter().map(move |&pos| EntityRef { model: self, pos })
    }

    /// Look up an `IfcRoot` by GlobalId.
    pub fn by_guid(&self, guid: &str) -> Option<EntityRef<'_>> {
        let idx = self.guid_index.get_or_init(|| {
            let mut m = HashMap::new();
            for e in self.by_type("IfcRoot") {
                if let Some(g) = e.attrs().first().and_then(|v| v.as_str()) {
                    m.entry(g.into()).or_insert(e.pos);
                }
            }
            m
        });
        idx.get(guid).map(|&pos| EntityRef { model: self, pos })
    }

    fn inverse_index(&self) -> &Inverse {
        self.inverse.get_or_init(|| {
            let n = self.instances.len();
            let mut counts = vec![0u32; n + 1];
            let mut buf = Vec::new();
            for inst in &self.instances {
                for a in inst.attrs.iter() {
                    buf.clear();
                    a.refs(&mut buf);
                    for r in &buf {
                        if let Some(p) = self.pos_of(*r) {
                            counts[p as usize + 1] += 1;
                        }
                    }
                }
            }
            for i in 0..n {
                counts[i + 1] += counts[i];
            }
            let mut fill = counts.clone();
            let mut entries = vec![(0u32, 0u16); counts[n] as usize];
            for (src, inst) in self.instances.iter().enumerate() {
                for (ai, a) in inst.attrs.iter().enumerate() {
                    buf.clear();
                    a.refs(&mut buf);
                    for r in &buf {
                        if let Some(p) = self.pos_of(*r) {
                            let slot = &mut fill[p as usize];
                            entries[*slot as usize] = (src as u32, ai as u16);
                            *slot += 1;
                        }
                    }
                }
            }
            Inverse { offsets: counts, entries }
        })
    }

    /// (referrer position, attribute index) for every reference to `pos`.
    pub fn referrers(&self, pos: u32) -> &[(u32, u16)] {
        let inv = self.inverse_index();
        let a = inv.offsets[pos as usize] as usize;
        let b = inv.offsets[pos as usize + 1] as usize;
        &inv.entries[a..b]
    }

    /// Build the inverse index now (it is otherwise built on first use).
    pub fn warm(&self) {
        let _ = self.inverse_index();
    }
}

/// A borrowed handle to one instance.
#[derive(Clone, Copy)]
pub struct EntityRef<'m> {
    pub model: &'m Model,
    pub pos: u32,
}

impl PartialEq for EntityRef<'_> {
    fn eq(&self, o: &Self) -> bool {
        self.pos == o.pos && std::ptr::eq(self.model, o.model)
    }
}
impl Eq for EntityRef<'_> {}
impl std::hash::Hash for EntityRef<'_> {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.pos.hash(h)
    }
}

impl std::fmt::Debug for EntityRef<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{}={}", self.id(), self.type_name())
    }
}

impl<'m> EntityRef<'m> {
    #[inline]
    pub fn inst(&self) -> &'m Instance {
        &self.model.instances[self.pos as usize]
    }
    #[inline]
    pub fn id(&self) -> u32 {
        self.inst().id
    }
    #[inline]
    pub fn attrs(&self) -> &'m [Value] {
        &self.inst().attrs
    }
    pub fn def(&self) -> Option<&'m EntityDef> {
        let t = self.inst().ty;
        if t == UNKNOWN_TYPE {
            None
        } else {
            Some(&self.model.schema.entities[t as usize])
        }
    }
    /// Canonical-case entity name (`IfcWall`), or the raw name if unknown.
    pub fn type_name(&self) -> &'m str {
        match self.def() {
            Some(d) => &d.name,
            None => self.model.unknown_types.get(&self.pos).map(|s| s.as_str()).unwrap_or("?"),
        }
    }
    /// True if this is `entity` or a subtype of it.
    pub fn is_a(&self, entity: &str) -> bool {
        let t = self.inst().ty;
        if t == UNKNOWN_TYPE {
            return false;
        }
        match self.model.schema.entity_idx(entity) {
            Some(b) => self.model.schema.is_subtype_of(t, b),
            None => false,
        }
    }
    /// Attribute by name (explicit attributes only). `None` if the entity has no such attribute.
    pub fn get(&self, attr: &str) -> Option<&'m Value> {
        let t = self.inst().ty;
        if t == UNKNOWN_TYPE {
            return None;
        }
        let i = self.model.schema.attr_index(t, attr)?;
        self.attrs().get(i)
    }
    pub fn get_ref(&self, attr: &str) -> Option<EntityRef<'m>> {
        self.get(attr)?.as_ref().and_then(|id| self.model.by_id(id))
    }
    pub fn get_refs(&self, attr: &str) -> Vec<EntityRef<'m>> {
        match self.get(attr) {
            Some(v) => {
                let mut ids = vec![];
                v.refs(&mut ids);
                ids.into_iter().filter_map(|i| self.model.by_id(i)).collect()
            }
            None => vec![],
        }
    }
    pub fn get_str(&self, attr: &str) -> Option<&'m str> {
        self.get(attr)?.as_str()
    }
    pub fn get_f64(&self, attr: &str) -> Option<f64> {
        self.get(attr)?.as_f64()
    }
    pub fn get_enum(&self, attr: &str) -> Option<&'m str> {
        self.get(attr)?.as_enum()
    }
    pub fn get_bool(&self, attr: &str) -> Option<bool> {
        self.get(attr)?.as_bool()
    }
    pub fn global_id(&self) -> Option<&'m str> {
        if self.is_a("IfcRoot") {
            self.attrs().first()?.as_str()
        } else {
            None
        }
    }
    pub fn name(&self) -> Option<&'m str> {
        self.get_str("Name")
    }
    /// Every instance referencing this one, with the attribute index used.
    pub fn referrers(&self) -> impl Iterator<Item = (EntityRef<'m>, u16)> + 'm {
        let m = self.model;
        m.referrers(self.pos).iter().map(move |&(p, a)| (EntityRef { model: m, pos: p }, a))
    }
    /// Evaluate an INVERSE attribute declared in the schema (e.g. `IsDefinedBy`).
    pub fn inverse(&self, name: &str) -> Vec<EntityRef<'m>> {
        let t = self.inst().ty;
        if t == UNKNOWN_TYPE {
            return vec![];
        }
        let schema = &self.model.schema;
        let Some(inv) = schema.inverse(t, name) else { return vec![] };
        let Some(src_ent) = schema.entity_idx(&inv.entity) else {
            return vec![];
        };
        let mut out = vec![];
        for (r, ai) in self.referrers() {
            let rt = r.inst().ty;
            if rt == UNKNOWN_TYPE || !schema.is_subtype_of(rt, src_ent) {
                continue;
            }
            let attr = &schema.entities[rt as usize].all_attrs[ai as usize];
            if attr.name.eq_ignore_ascii_case(&inv.attribute) && !out.contains(&r) {
                out.push(r);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: &[u8] =
        b"ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'2;1');FILE_NAME('','',(''),(''),'','','');FILE_SCHEMA(('IFC4'));ENDSEC;DATA;
#1=IFCWALL('0aBcDeFgHiJkLmNoPqRsTu',$,'W1',$,$,$,$,$,.STANDARD.);
#2=IFCPROPERTYSET('1aBcDeFgHiJkLmNoPqRsTu',$,'Pset_WallCommon',$,(#3));
#3=IFCPROPERTYSINGLEVALUE('IsExternal',$,IFCBOOLEAN(.T.),$);
#4=IFCRELDEFINESBYPROPERTIES('2aBcDeFgHiJkLmNoPqRsTu',$,$,$,(#1),#2);
ENDSEC;END-ISO-10303-21;";

    #[test]
    fn model_basics() {
        let m = Model::parse(F).unwrap();
        assert_eq!(m.schema_id, SchemaId::Ifc4);
        let w = m.by_id(1).unwrap();
        assert_eq!(w.type_name(), "IfcWall");
        assert!(w.is_a("IfcProduct"));
        assert_eq!(w.name(), Some("W1"));
        assert_eq!(w.get_enum("PredefinedType"), Some("STANDARD"));
        let rels = w.inverse("IsDefinedBy");
        assert_eq!(rels.len(), 1);
        assert_eq!(m.by_type("IfcElement").count(), 1);
        assert_eq!(m.by_guid("1aBcDeFgHiJkLmNoPqRsTu").unwrap().id(), 2);
    }
}
