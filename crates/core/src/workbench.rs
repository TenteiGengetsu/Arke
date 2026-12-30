//! Optional tools: no resident workers or file-system watches.
pub mod batch;
pub mod filediff;
mod panecompare;
pub mod rename;
pub mod scan;
pub mod text;
/// License for adapted RustyFiles algorithms.
pub const MIT: &str = include_str!("workbench/LICENSE-MIT");
