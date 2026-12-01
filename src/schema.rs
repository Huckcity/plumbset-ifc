//! Runtime EXPRESS schema model (CONTRACT — orchestrator-owned).
//!
//! Built from the official buildingSMART `.exp` files by [`crate::express`].
//! Everything is indexed: entities and types by upper-case name, attributes
//! flattened into Part-21 order (inherited first) so that `Instance::attrs[i]`
//! lines up with `EntityDef::all_attrs[i]`.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

pub type EntityIdx = u32;
pub type TypeIdx = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
pub enum SimpleType {
    Integer,
    Real,
    Number,
    String,
    Boolean,
    Logical,
    Binary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum AggKind {
    List,
    Set,
    Array,
    Bag,
}

/// A reference to a type as written in an attribute or type declaration.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum TypeRef {
    Simple(SimpleType),
    /// Named entity or defined/enum/select type (upper-case name).
    Named(String),
    Aggregate {
        kind: AggKind,
        lower: i64,
        /// `None` = `?` (unbounded)
        upper: Option<i64>,
        unique: bool,
        /// ARRAY [..] OF OPTIONAL
        optional_elems: bool,
        elem: Box<TypeRef>,
    },
    /// GENERIC / GENERIC_ENTITY etc. (only inside functions; tolerated)
    Generic,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct WhereRule {
    pub label: String,
    /// Raw EXPRESS expression source (parsed by the validator).
    pub expr: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AttrDef {
    /// Canonical case as written in the schema, e.g. `GlobalId`.
    pub name: String,
    pub ty: TypeRef,
    pub optional: bool,
    /// Entity that declares the attribute.
    pub owner: EntityIdx,
    /// True when a subtype redeclares this inherited attribute as DERIVE
    /// (serialised as `*` in Part-21 for that subtype).
    pub derived_in_subtype: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DerivedAttr {
    pub name: String,
    pub ty: TypeRef,
    pub expr: String,
    /// `Some(entity)` when this redeclares `SELF\entity.name`.
    pub redeclares: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct InverseDef {
    pub name: String,
    /// Referencing entity (upper-case name).
    pub entity: String,
    /// Attribute on the referencing entity that points at us.
    pub attribute: String,
    /// `None` = single-valued inverse; otherwise (kind, lower, upper).
    pub aggregate: Option<(AggKind, i64, Option<i64>)>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct UniqueRule {
    pub label: String,
    pub attrs: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct EntityDef {
    pub name: String,
    pub upper: String,
    pub is_abstract: bool,
    /// Direct supertype (IFC uses single inheritance).
    pub supertype: Option<EntityIdx>,
    /// Direct subtypes.
    pub subtypes: Vec<EntityIdx>,
    /// Raw `SUPERTYPE OF (...)` constraint text, if any.
    pub supertype_constraint: Option<String>,
    /// Attributes declared on this entity (excludes redeclarations).
    pub own_attrs: Vec<AttrDef>,
    /// Flattened explicit attributes in Part-21 order (inherited first).
    pub all_attrs: Vec<AttrDef>,
    /// Explicit-attribute redeclarations `SELF\Super.Attr : Type;`
    pub redeclared: Vec<(String, String, TypeRef)>,
    pub derived: Vec<DerivedAttr>,
    pub inverses: Vec<InverseDef>,
    pub unique: Vec<UniqueRule>,
    pub where_rules: Vec<WhereRule>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub enum TypeKind {
    Defined(TypeRef),
    Enumeration(Vec<String>),
    Select(Vec<String>),
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TypeDef {
    pub name: String,
    pub upper: String,
    pub kind: TypeKind,
    pub where_rules: Vec<WhereRule>,
}

/// A FUNCTION or RULE block, kept as source for the validator.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Algorithm {
    pub name: String,
    pub is_rule: bool,
    pub source: String,
}

#[derive(Debug, serde::Serialize)]
pub struct Schema {
    /// e.g. `IFC4X3_ADD2`, `IFC4`, `IFC2X3`
    pub name: String,
    pub entities: Vec<EntityDef>,
    pub types: Vec<TypeDef>,
    pub algorithms: Vec<Algorithm>,
    #[serde(skip)]
    pub(crate) entity_index: HashMap<String, EntityIdx>,
    #[serde(skip)]
    pub(crate) type_index: HashMap<String, TypeIdx>,
    /// `subtype_matrix[a]` contains every entity that is `a` or a subtype of `a`.
    #[serde(skip)]
    pub(crate) descendants: Vec<Vec<EntityIdx>>,
}

impl Schema {
    pub fn entity(&self, upper_or_any_case: &str) -> Option<&EntityDef> {
        self.entity_idx(upper_or_any_case).map(|i| &self.entities[i as usize])
    }
    pub fn entity_idx(&self, name: &str) -> Option<EntityIdx> {
        if let Some(i) = self.entity_index.get(name) {
            return Some(*i);
        }
        self.entity_index.get(&name.to_ascii_uppercase()).copied()
    }
    pub fn type_def(&self, name: &str) -> Option<&TypeDef> {
        let i = match self.type_index.get(name) {
            Some(i) => *i,
            None => *self.type_index.get(&name.to_ascii_uppercase())?,
        };
        Some(&self.types[i as usize])
    }
    /// `a` is `b` or a subtype of `b`.
    pub fn is_subtype_of(&self, a: EntityIdx, b: EntityIdx) -> bool {
        let mut cur = Some(a);
        while let Some(c) = cur {
            if c == b {
                return true;
            }
            cur = self.entities[c as usize].supertype;
        }
        false
    }
    /// `b` and all its (transitive) subtypes.
    pub fn descendants(&self, b: EntityIdx) -> &[EntityIdx] {
        &self.descendants[b as usize]
    }
    /// Supertype chain, starting with `a` itself.
    pub fn ancestry(&self, a: EntityIdx) -> Vec<EntityIdx> {
        let mut v = vec![];
        let mut cur = Some(a);
        while let Some(c) = cur {
            v.push(c);
            cur = self.entities[c as usize].supertype;
        }
        v
    }
    /// Index of an explicit attribute (flattened Part-21 position).
    pub fn attr_index(&self, entity: EntityIdx, attr: &str) -> Option<usize> {
        self.entities[entity as usize]
            .all_attrs
            .iter()
            .position(|a| a.name.eq_ignore_ascii_case(attr))
    }
    /// Find an inverse attribute declared on the entity or a supertype.
    pub fn inverse(&self, entity: EntityIdx, name: &str) -> Option<&InverseDef> {
        for e in self.ancestry(entity) {
            if let Some(inv) = self.entities[e as usize]
                .inverses
                .iter()
                .find(|i| i.name.eq_ignore_ascii_case(name))
            {
                return Some(inv);
            }
        }
        None
    }
    /// Resolve a TypeRef through defined types down to its base (non-defined) form.
    pub fn underlying<'a>(&'a self, t: &'a TypeRef) -> &'a TypeRef {
        let mut cur = t;
        for _ in 0..32 {
            match cur {
                TypeRef::Named(n) => match self.type_def(n) {
                    Some(TypeDef {
                        kind: TypeKind::Defined(inner),
                        ..
                    }) => cur = inner,
                    _ => return cur,
                },
                _ => return cur,
            }
        }
        cur
    }
}

/// Supported schema identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum SchemaId {
    Ifc2x3,
    Ifc4,
    Ifc4x3,
}

impl SchemaId {
    /// Map a FILE_SCHEMA identifier to the schema we load for it.
    pub fn from_file_schema(s: &str) -> Option<SchemaId> {
        let u = s.trim().to_ascii_uppercase();
        if u.starts_with("IFC2X3") {
            Some(SchemaId::Ifc2x3)
        } else if u.starts_with("IFC4X3") || u.starts_with("IFC4X4") {
            Some(SchemaId::Ifc4x3)
        } else if u.starts_with("IFC4") {
            // IFC4, IFC4_ADD1, IFC4_ADD2_TC1, IFC4X1, IFC4X2 → IFC4 (closest released)
            Some(SchemaId::Ifc4)
        } else {
            None
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            SchemaId::Ifc2x3 => "IFC2X3",
            SchemaId::Ifc4 => "IFC4",
            SchemaId::Ifc4x3 => "IFC4X3_ADD2",
        }
    }
}

static IFC2X3: OnceLock<Arc<Schema>> = OnceLock::new();
static IFC4: OnceLock<Arc<Schema>> = OnceLock::new();
static IFC4X3: OnceLock<Arc<Schema>> = OnceLock::new();

/// Load (once) and return a built-in schema.
pub fn builtin(id: SchemaId) -> Arc<Schema> {
    let (cell, src) = match id {
        SchemaId::Ifc2x3 => (&IFC2X3, include_str!("../schemas/IFC2X3_TC1.exp")),
        SchemaId::Ifc4 => (&IFC4, include_str!("../schemas/IFC4_ADD2_TC1.exp")),
        SchemaId::Ifc4x3 => (&IFC4X3, include_str!("../schemas/IFC4X3_ADD2.exp")),
    };
    cell.get_or_init(|| {
        let mut s = crate::express::parse_schema(src).expect("built-in schema parses");
        s.name = id.name().to_string();
        Arc::new(s)
    })
    .clone()
}
