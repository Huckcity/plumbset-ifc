//! # plumbset-ifc
//!
//! A fast, dependency-light IFC reader for Rust: the ISO 10303-21 (STEP physical file) parser, the official
//! buildingSMART EXPRESS schemas for **IFC2X3 TC1, IFC4 ADD2 TC1 and IFC4X3 ADD2**, a typed-by-schema model with
//! an inverse index, and the relationship helpers every IFC tool needs (property sets, type objects, spatial
//! containment, materials, classifications, units).
//!
//! Judged against IfcOpenShell 0.9 instance by instance on 1,412 public IFC files: every one identical.
//! This crate is the open foundation of [Plumbset](https://plumbset.app) (model checking, IDS, clash detection).
//!
//! ```no_run
//! use plumbset_ifc::{Model, query};
//! let bytes = std::fs::read("model.ifc").unwrap();
//! let model = Model::parse(&bytes).unwrap();
//! for wall in model.by_type("IfcWall") {
//!     let fire = query::property_sets(wall).into_iter()
//!         .find(|p| p.name == "Pset_WallCommon")
//!         .and_then(|p| p.properties.into_iter().find(|q| q.name == "FireRating"));
//!     println!("{:?} {:?} fire rating: {:?}", wall, wall.name(), fire.map(|f| f.values));
//! }
//! ```

pub mod express;
pub mod model;
pub mod query;
pub mod schema;
pub mod step;
pub mod value;

pub use model::{EntityRef, Header, Instance, Model, ModelError};
pub use schema::{Schema, SchemaId};
pub use value::Value;
