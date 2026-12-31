//! Structural drafting tools (S1, `plan/phases/S1.md`): Column, Opening,
//! Beam, Wall and Slab. Each tool draws on the layer its data names and
//! writes the object's `TYREX_STRUCT` record (`crate::structural`). `ribbon` is
//! the `Structure` tab that offers them, the check and the ETABS export.

pub mod attach;
pub mod beam;
pub mod column;
pub mod colgroup;
pub mod footing;
pub mod footing_combine;
pub mod footing_pc;
pub mod labels;
pub mod level;
pub mod opening;
pub mod ribbon;
pub mod slab;
pub mod wall;
pub mod wall_join;

pub use ribbon::StructureModule;
