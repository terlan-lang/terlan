//! Legacy MD5 compatibility for std.encoding.Md5.

#![forbid(unsafe_code)]

mod bindings;
mod md5;

pub use bindings::MD5;
