//! Isolated ONNX Runtime worker for the scene and animal packs (implementation plan
//! §6.7, ADR 0029).
//!
//! The executable reads newline-delimited [`mochi_core::vision::EmbedRequest`]s
//! on standard input and answers each with one
//! [`mochi_core::vision::EmbedResponse`] line on standard output. It holds no
//! state between requests besides the loaded model, so the supervisor can
//! kill and restart it after a timeout or native crash without losing work.
//!
//! Animal mode reads DetectRequest and writes DetectResponse lines using a
//! detector, a BioCLIP classifier, and a species table.
//!
//! ONNX Runtime is loaded at run time from a verified artifact; its unsafe
//! FFI stays inside the `ort` crate.
#![deny(unsafe_code)]

mod animals;
mod model;
pub mod preprocess;
mod worker;

pub use animals::{AnimalDetector, AnimalModels};
pub use model::{Embedder, LoadError, OnnxEmbedder};
pub use worker::{serve, serve_animals};
