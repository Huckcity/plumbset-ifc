//! Common IFC semantics over the raw model (CONTRACT — orchestrator-owned).
//!
//! Property sets, type objects, spatial containment, decomposition, materials,
//! classifications and units — the relationships every component needs.

use crate::model::{EntityRef, Model};
use crate::value::Value;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum PropKind {
    Single,
    Enumerated,
    List,
    Bounded,
    Table,
    Reference,
    Complex,
    /// IfcQuantityLength / Area / Volume / Count / Weight / Time / Number
    Quantity,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Property {
    pub id: u32,
    pub name: String,
    /// Entity name, e.g. `IfcPropertySingleValue`, `IfcQuantityArea`.
    pub entity: String,
    pub kind: PropKind,
    /// Values with their IFC type wrapper (e.g. `Typed(("IFCLABEL", String))`).
    /// Single: one value (or `Null`). Enumerated/List: many. Bounded: [upper, lower, set_point].
    /// Quantity: one `Typed(("IFCLENGTHMEASURE", Real))`-style value.
    #[serde(skip)]
    pub values: Vec<Value>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PropertySet {
    pub id: u32,
    pub name: String,
    /// `IfcPropertySet`, `IfcElementQuantity`, or a predefined pset entity name.
    pub entity: String,
    pub properties: Vec<Property>,
    /// True if inherited from the element's type object.
    pub from_type: bool,
}

fn quantity_measure(entity: &str) -> Option<(&'static str, &'static str)> {
    // (value attribute, measure type)
    Some(match entity {
        "IfcQuantityLength" => ("LengthValue", "IFCLENGTHMEASURE"),
        "IfcQuantityArea" => ("AreaValue", "IFCAREAMEASURE"),
        "IfcQuantityVolume" => ("VolumeValue", "IFCVOLUMEMEASURE"),
        "IfcQuantityCount" => ("CountValue", "IFCCOUNTMEASURE"),
        "IfcQuantityWeight" => ("WeightValue", "IFCMASSMEASURE"),
        "IfcQuantityTime" => ("TimeValue", "IFCTIMEMEASURE"),
        "IfcQuantityNumber" => ("NumberValue", "IFCNUMERICMEASURE"),
        _ => return None,
    })
}

/// Read one property or quantity instance.
pub fn property(p: EntityRef<'_>) -> Option<Property> {
    let entity = p.type_name().to_string();
    let name = p.get_str("Name").unwrap_or("").to_string();
    let (kind, values) = if let Some((attr, measure)) = quantity_measure(&entity) {
        let v = p.get(attr).cloned().unwrap_or(Value::Null);
        let v = match v {
            Value::Typed(_) | Value::Null => v,
            other => Value::Typed(Box::new((measure.into(), other))),
        };
        (PropKind::Quantity, vec![v])
    } else if p.is_a("IfcPropertySingleValue") {
        (PropKind::Single, vec![p.get("NominalValue").cloned().unwrap_or(Value::Null)])
    } else if p.is_a("IfcPropertyEnumeratedValue") {
        (
            PropKind::Enumerated,
            p.get("EnumerationValues")
                .and_then(|v| v.as_list())
                .map(|l| l.to_vec())
                .unwrap_or_default(),
        )
    } else if p.is_a("IfcPropertyListValue") {
        (
            PropKind::List,
            p.get("ListValues")
                .and_then(|v| v.as_list())
                .map(|l| l.to_vec())
                .unwrap_or_default(),
        )
    } else if p.is_a("IfcPropertyBoundedValue") {
        (
            PropKind::Bounded,
            ["UpperBoundValue", "LowerBoundValue", "SetPointValue"]
                .iter()
                .map(|a| p.get(a).cloned().unwrap_or(Value::Null))
                .collect(),
        )
    } else if p.is_a("IfcPropertyTableValue") {
        (
            PropKind::Table,
            p.get("DefiningValues")
                .and_then(|v| v.as_list())
                .map(|l| l.to_vec())
                .unwrap_or_default(),
        )
    } else if p.is_a("IfcPropertyReferenceValue") {
        (
            PropKind::Reference,
            vec![p.get("PropertyReference").cloned().unwrap_or(Value::Null)],
        )
    } else if p.is_a("IfcComplexProperty") || p.is_a("IfcPhysicalComplexQuantity") {
        (PropKind::Complex, vec![])
    } else {
        return None;
    };
    Some(Property {
        id: p.id(),
        name,
        entity,
        kind,
        values,
    })
}

/// Read a property set definition (IfcPropertySet, IfcElementQuantity, predefined sets).
pub fn property_set(ps: EntityRef<'_>, from_type: bool) -> Option<PropertySet> {
    if !ps.is_a("IfcPropertySetDefinition") {
        return None;
    }
    let mut properties = vec![];
    let list_attr = if ps.is_a("IfcPropertySet") {
        Some("HasProperties")
    } else if ps.is_a("IfcElementQuantity") {
        Some("Quantities")
    } else {
        None
    };
    if let Some(a) = list_attr {
        for p in ps.get_refs(a) {
            if let Some(pr) = property(p) {
                properties.push(pr);
            }
        }
    } else {
        // Predefined property set (e.g. IfcDoorLiningProperties): expose its explicit
        // attributes after IfcPropertySetDefinition's as single values.
        if let Some(def) = ps.def() {
            let base = ps
                .model
                .schema
                .entity("IfcPropertySetDefinition")
                .map(|d| d.all_attrs.len())
                .unwrap_or(4);
            for (i, a) in def.all_attrs.iter().enumerate().skip(base) {
                let v = ps.attrs().get(i).cloned().unwrap_or(Value::Null);
                if v.as_ref().is_some() {
                    continue;
                }
                properties.push(Property {
                    id: ps.id(),
                    name: a.name.clone(),
                    entity: def.name.clone(),
                    kind: PropKind::Single,
                    values: vec![v],
                });
            }
        }
    }
    Some(PropertySet {
        id: ps.id(),
        name: ps.get_str("Name").unwrap_or("").to_string(),
        entity: ps.type_name().to_string(),
        properties,
        from_type,
    })
}

/// The type object (`IfcTypeObject`) assigned to an occurrence, if any.
pub fn type_object<'m>(e: EntityRef<'m>) -> Option<EntityRef<'m>> {
    // IFC4+: IsTypedBy; IFC2x3: IsDefinedBy -> IfcRelDefinesByType
    for rel in e.inverse("IsTypedBy") {
        if let Some(t) = rel.get_ref("RelatingType") {
            return Some(t);
        }
    }
    for rel in e.inverse("IsDefinedBy") {
        if rel.is_a("IfcRelDefinesByType") {
            if let Some(t) = rel.get_ref("RelatingType") {
                return Some(t);
            }
        }
    }
    None
}

/// Property sets attached directly to an object (occurrence or type).
pub fn own_property_sets(e: EntityRef<'_>) -> Vec<PropertySet> {
    let mut out = vec![];
    if e.is_a("IfcTypeObject") {
        for ps in e.get_refs("HasPropertySets") {
            if let Some(p) = property_set(ps, false) {
                out.push(p);
            }
        }
        // IFC4: types may also be related by IfcRelDefinesByProperties
    }
    let rels = {
        let mut r = e.inverse("IsDefinedBy");
        r.extend(e.inverse("DefinedByProperties"));
        r
    };
    for rel in rels {
        if !rel.is_a("IfcRelDefinesByProperties") {
            continue;
        }
        for ps in rel.get_refs("RelatingPropertyDefinition") {
            if let Some(p) = property_set(ps, false) {
                if !out.iter().any(|o: &PropertySet| o.id == p.id) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// Occurrence property sets plus those inherited from the type (occurrence wins
/// per property name within a same-named set).
pub fn property_sets(e: EntityRef<'_>) -> Vec<PropertySet> {
    let mut out = own_property_sets(e);
    if let Some(t) = type_object(e) {
        for mut tp in own_property_sets(t) {
            tp.from_type = true;
            if let Some(existing) = out.iter_mut().find(|o| o.name == tp.name && !o.from_type) {
                for p in tp.properties {
                    if !existing.properties.iter().any(|q| q.name == p.name) {
                        existing.properties.push(p);
                    }
                }
            } else {
                out.push(tp);
            }
        }
    }
    out
}

/// Spatial structure element directly containing the element (IfcRelContainedInSpatialStructure).
pub fn container<'m>(e: EntityRef<'m>) -> Option<EntityRef<'m>> {
    for rel in e.inverse("ContainedInStructure") {
        if let Some(s) = rel.get_ref("RelatingStructure") {
            return Some(s);
        }
    }
    None
}

/// Whole that this object is aggregated into (IfcRelAggregates / IfcRelNests via Decomposes / Nests).
pub fn parent<'m>(e: EntityRef<'m>) -> Option<EntityRef<'m>> {
    for name in ["Decomposes", "Nests"] {
        for rel in e.inverse(name) {
            if let Some(s) = rel.get_ref("RelatingObject") {
                return Some(s);
            }
        }
    }
    None
}

/// Parts aggregated into this object.
pub fn children<'m>(e: EntityRef<'m>) -> Vec<EntityRef<'m>> {
    let mut out = vec![];
    for name in ["IsDecomposedBy", "IsNestedBy"] {
        for rel in e.inverse(name) {
            out.extend(rel.get_refs("RelatedObjects"));
        }
    }
    out
}

/// Elements contained in a spatial structure element.
pub fn contained<'m>(s: EntityRef<'m>) -> Vec<EntityRef<'m>> {
    let mut out = vec![];
    for rel in s.inverse("ContainsElements") {
        out.extend(rel.get_refs("RelatedElements"));
    }
    out
}

/// Spatial path from the project down to the element's container (inclusive).
pub fn spatial_path<'m>(e: EntityRef<'m>) -> Vec<EntityRef<'m>> {
    let mut path = vec![];
    let mut cur = container(e).or_else(|| parent(e));
    let mut guard = 0;
    while let Some(c) = cur {
        path.push(c);
        guard += 1;
        if guard > 64 {
            break;
        }
        cur = parent(c).or_else(|| container(c));
    }
    path.reverse();
    path
}

/// Materials associated with an object (resolving layer sets, profile sets, constituents, lists).
pub fn materials<'m>(e: EntityRef<'m>) -> Vec<EntityRef<'m>> {
    fn expand<'m>(m: EntityRef<'m>, out: &mut Vec<EntityRef<'m>>) {
        let t = m.type_name();
        match t {
            "IfcMaterial" => out.push(m),
            "IfcMaterialList" => m.get_refs("Materials").into_iter().for_each(|x| expand(x, out)),
            "IfcMaterialLayerSetUsage" => {
                if let Some(s) = m.get_ref("ForLayerSet") {
                    expand(s, out)
                }
            }
            "IfcMaterialLayerSet" => m.get_refs("MaterialLayers").into_iter().for_each(|x| expand(x, out)),
            "IfcMaterialProfileSetUsage" | "IfcMaterialProfileSetUsageTapering" => {
                if let Some(s) = m.get_ref("ForProfileSet") {
                    expand(s, out)
                }
            }
            "IfcMaterialProfileSet" => m.get_refs("MaterialProfiles").into_iter().for_each(|x| expand(x, out)),
            "IfcMaterialConstituentSet" => m.get_refs("MaterialConstituents").into_iter().for_each(|x| expand(x, out)),
            "IfcMaterialLayer"
            | "IfcMaterialLayerWithOffsets"
            | "IfcMaterialProfile"
            | "IfcMaterialProfileWithOffsets"
            | "IfcMaterialConstituent" => {
                if let Some(x) = m.get_ref("Material") {
                    expand(x, out)
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    for rel in e.inverse("HasAssociations") {
        if rel.is_a("IfcRelAssociatesMaterial") {
            if let Some(m) = rel.get_ref("RelatingMaterial") {
                expand(m, &mut out);
            }
        }
    }
    out
}

/// The `RelatingMaterial` definitions themselves (layer set usage, list, …).
pub fn material_definitions<'m>(e: EntityRef<'m>) -> Vec<EntityRef<'m>> {
    e.inverse("HasAssociations")
        .into_iter()
        .filter(|r| r.is_a("IfcRelAssociatesMaterial"))
        .filter_map(|r| r.get_ref("RelatingMaterial"))
        .collect()
}

/// Classification references associated with an object.
pub fn classification_references<'m>(e: EntityRef<'m>) -> Vec<EntityRef<'m>> {
    e.inverse("HasAssociations")
        .into_iter()
        .filter(|r| r.is_a("IfcRelAssociatesClassification"))
        .filter_map(|r| r.get_ref("RelatingClassification"))
        .collect()
}

/// PredefinedType of an occurrence: own value, or USERDEFINED → ObjectType,
/// or inherited from its type (ElementType for USERDEFINED types).
pub fn predefined_type(e: EntityRef<'_>) -> Option<String> {
    let own = e.get_enum("PredefinedType").map(|s| s.to_string());
    match own.as_deref() {
        Some("USERDEFINED") => {
            return e.get_str("ObjectType").map(|s| s.to_string()).or(Some("USERDEFINED".into()));
        }
        Some("NOTDEFINED") | None => {}
        Some(x) => return Some(x.to_string()),
    }
    if let Some(t) = type_object(e) {
        match t.get_enum("PredefinedType") {
            Some("USERDEFINED") => return t.get_str("ElementType").map(|s| s.to_string()).or(Some("USERDEFINED".into())),
            Some("NOTDEFINED") | None => {}
            Some(x) => return Some(x.to_string()),
        }
    }
    own
}

/// Scale factor converting the project's length unit to metres (1.0 if unknown).
pub fn length_unit_scale(m: &Model) -> f64 {
    unit_scale(m, "LENGTHUNIT").unwrap_or(1.0)
}

/// Scale factor to SI for a unit type (`LENGTHUNIT`, `AREAUNIT`, `VOLUMEUNIT`, `PLANEANGLEUNIT`).
pub fn unit_scale(m: &Model, unit_type: &str) -> Option<f64> {
    let project = m.by_type("IfcProject").next()?;
    let ua = project.get_ref("UnitsInContext")?;
    for u in ua.get_refs("Units") {
        if u.get_enum("UnitType") != Some(unit_type) {
            continue;
        }
        return Some(named_unit_scale(u));
    }
    if unit_type == "PLANEANGLEUNIT" {
        return Some(1.0);
    }
    None
}

fn si_prefix(p: Option<&str>) -> f64 {
    match p {
        Some("EXA") => 1e18,
        Some("PETA") => 1e15,
        Some("TERA") => 1e12,
        Some("GIGA") => 1e9,
        Some("MEGA") => 1e6,
        Some("KILO") => 1e3,
        Some("HECTO") => 1e2,
        Some("DECA") => 1e1,
        Some("DECI") => 1e-1,
        Some("CENTI") => 1e-2,
        Some("MILLI") => 1e-3,
        Some("MICRO") => 1e-6,
        Some("NANO") => 1e-9,
        Some("PICO") => 1e-12,
        Some("FEMTO") => 1e-15,
        Some("ATTO") => 1e-18,
        _ => 1.0,
    }
}

/// Scale of an IfcNamedUnit to SI.
pub fn named_unit_scale(u: EntityRef<'_>) -> f64 {
    if u.is_a("IfcSIUnit") {
        let p = si_prefix(u.get_enum("Prefix"));
        return match u.get_enum("UnitType") {
            Some("AREAUNIT") => p * p,
            Some("VOLUMEUNIT") => p * p * p,
            _ => p,
        };
    }
    if u.is_a("IfcConversionBasedUnit") {
        if let Some(f) = u.get_ref("ConversionFactor") {
            let v = f.get("ValueComponent").and_then(|v| v.as_f64()).unwrap_or(1.0);
            let base = f.get_ref("UnitComponent").map(named_unit_scale).unwrap_or(1.0);
            return v * base;
        }
    }
    1.0
}
