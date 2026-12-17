//! The methods of the content stream interpreter, split by the kind of
//! operator they serve. `Interpreter`, its state and the operator dispatch
//! stay in `pdf.rs`; each child module adds an `impl Interpreter` block.
//! Child modules of `pdf` see its private fields and helpers, so the
//! methods moved here unchanged; those called from another file are
//! `pub(in crate::pdf)`.

mod annotation;
mod color;
mod ext_gstate;
mod image;
mod path;
mod shading;
mod text;
mod xobject;
