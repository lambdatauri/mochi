//! Isolated preview worker (implementation plan §5.1).
//!
//! The executable reads newline-delimited [`mochi_core::preview::WorkerRequest`]s
//! (generate from a RAW or TIFF, or transcode a cached JPEG preview to WebP) on
//! standard input and answers each with one
//! [`mochi_core::preview::PreviewResponse`] line on standard output. It holds
//! no state between requests, so the supervisor can kill and restart it after
//! a timeout or native crash without losing work.
//!
//! LibRaw and every `unsafe` block live in [`ffi`]; the rest of the crate is
//! safe Rust.
#![deny(unsafe_code)]

// Linked for LibRaw's deflate DNG decoder; no Rust code calls it.
use libz_sys as _;

mod ffi;
mod processed;
pub mod render;
mod worker;

pub use worker::{WorkerOptions, handle, handle_with, serve, transcode};
