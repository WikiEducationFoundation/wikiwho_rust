//! Storing analysed pages, one small file each.
//!
//! [`encode`] and [`decode`] convert a [`Page`](wikiwho_attribute::Page) to and
//! from bytes; [`Store`] keeps them in a directory. The format is described in
//! `STORAGE.md`.

mod codec;
mod lists;
mod store;

pub use codec::{Corrupt, decode, encode};
pub use store::{Error, Store};
