//! A zero-dependency GIF codec for native Rust and WebAssembly.
//!
//! Use [`decode_still`] to avoid silently discarding an animation during editing.
//! [`Decoder`] scans a complete GIF for metadata and lends one composited RGBA8
//! canvas at a time. [`Encoder`] accepts full canvases and writes incrementally.
//!
//! ```
//! use komagif::{decode_still, encode_still, EncodeOptions, Limits};
//!
//! let rgba = [85, 170, 51, 255, 0, 0, 0, 0];
//! let gif = encode_still(2, 1, &rgba, EncodeOptions::default())?;
//! let image = decode_still(&gif, Limits::default())?;
//! assert_eq!(&image.rgba[..4], &rgba[..4]);
//! assert_eq!(image.rgba[7], 0);
//! # Ok::<(), komagif::Error>(())
//! ```
//!
//! ```
//! use komagif::{Decoder, Encoder, EncodeOptions, Limits, LoopCount};
//!
//! let mut encoder = Encoder::new(Vec::new(), 1, 1, LoopCount::Infinite, EncodeOptions::default())?;
//! encoder.write_frame(&[255, 0, 0, 255], 8)?;
//! encoder.write_frame(&[0, 0, 0, 0], 12)?;
//! let gif = encoder.finish()?;
//!
//! let mut decoder = Decoder::new(&gif, Limits::default())?;
//! assert_eq!(decoder.info().duration_cs, 20);
//! while let Some(frame) = decoder.next_frame()? {
//!     assert_eq!(frame.rgba.len(), 4);
//! }
//! # Ok::<(), komagif::Error>(())
//! ```

mod composite;
mod decode;
mod dither;
mod encode;
mod error;
mod format;
mod limits;
mod lzw;
mod quantize;
mod types;

#[cfg(all(target_arch = "wasm32", target_os = "unknown", feature = "wasm-api"))]
mod wasm;

pub use decode::{Decoder, decode_still};
pub use encode::{Encoder, encode_still};
pub use error::{Error, ErrorKind, Result};
pub use limits::Limits;
pub use types::{Dither, EncodeOptions, FrameRef, GifInfo, LoopCount, StillImage};
