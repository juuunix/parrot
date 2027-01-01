//! Runs the TinyASR models: speech to text in one language per file, and spoken language detection.
//!
//! The models and their file formats come from TinyASR (Apache-2.0, https://github.com/dkaraush/tinyasr). Much of this code is TinyASR's, rewritten in Rust and changed for Parrot: it transcribes finished recordings on a Mac, and leaves matrix products to Accelerate.
mod decode;
mod file;
mod hear;
mod lid;
mod math;
mod mel;
mod model;
mod words;
mod zap;
mod zip;

pub use hear::{flags, Hearing, Piece};
pub use lid::Lid;
pub use model::Model;
pub use words::Word;

/// Samples per second of all audio. Mono, from -1 to 1.
pub const RATE: usize = 16_000;

pub(crate) type Res<T> = Result<T, String>;
