# plumbset-ifc

A fast, dependency-light **IFC reader for Rust**:

- ISO 10303-21 (STEP physical file) parser with full string decoding (`\X\`, `\X2\`, `\X4\`, `\S\`, `''`)
- the official buildingSMART **EXPRESS schemas** for IFC2X3 TC1, IFC4 ADD2 TC1 and IFC4X3 ADD2, parsed at
  runtime into an indexed schema (entities, flattened attributes in Part-21 order, inverses, WHERE rules as source)
- a schema-typed **model**: attribute access by name, `by_type` with subtypes, GUID lookup, inverse attributes
  (`IsDefinedBy`, `ContainedInStructure`, …) from a compressed inverse index
- **query helpers**: property sets and quantities (with type inheritance), type objects, spatial containment
  and paths, aggregation, materials (layer/profile/constituent sets), classifications, predefined types, units

**Accuracy:** every instance and attribute of 1,412 public IFC files reads identically to IfcOpenShell 0.9.
**Speed:** a 73 MB Revit export (1.14 million instances) parses in under a second.

```rust
use plumbset_ifc::{query, Model};

let model = Model::parse(&std::fs::read("model.ifc")?)?;
println!("{} — {} instances", model.schema.name, model.len());
for door in model.by_type("IfcDoor") {
    let storey = query::container(door).and_then(|s| s.name());
    let psets = query::property_sets(door);
    println!("{:?} {:?} on {:?}: {} property sets", door, door.name(), storey, psets.len());
}
```

This crate is the open foundation of **[Plumbset](https://plumbset.app)**: IFC model checking in the browser and
in CI (IDS 1.0, schema validation, buildingSMART implementer rules, clash detection, quantity takeoff, version
compare, BCF). The checking engines are not part of this crate.

MIT licence. The EXPRESS schemas are buildingSMART International's; see [NOTICE.md](NOTICE.md).
