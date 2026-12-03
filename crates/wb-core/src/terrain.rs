//! Heightfield terrain tools: load and save fields, droplet and thermal erosion, checks for the
//! tells of procedural terrain, sections along a polyline and hillshade drawings. Everything is
//! deterministic and runs on one core. The command line is `gaw terrain` (terraincmd.rs).
//!
//! Format: `NAME.f32` holds little-endian float32 heights in meters, row-major (z rows, then x
//! columns). `NAME.hf.json` holds `{"nx", "nz", "cell", "originX", "originZ", "seaLevel"}`, with
//! `seaLevel` optional. A mask has the same layout with values 0 to 1. Cell (i, j) (column i, row
//! j) sits at world (originX + i * cell, originZ + j * cell).
pub mod artifacts;
pub mod draw;
pub mod erode;
pub mod fft;
pub mod field;
pub mod look;
pub mod section;
pub mod synth;
#[cfg(test)]
mod tests;

pub use field::Field;
