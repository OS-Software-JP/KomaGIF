use std::num::NonZeroU16;

use crate::Limits;

/// The loop extension as stored on disk. A missing extension is preserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopCount {
    /// No loop extension.
    Unspecified,
    /// A loop extension with value zero.
    Infinite,
    /// The raw nonzero value, without adding a first play.
    Finite(NonZeroU16),
}

impl LoopCount {
    pub(crate) fn from_raw(raw: Option<u16>) -> Self {
        match raw {
            None => Self::Unspecified,
            Some(n) => NonZeroU16::new(n).map_or(Self::Infinite, Self::Finite),
        }
    }

    pub(crate) fn to_raw(self) -> Option<u16> {
        match self {
            Self::Unspecified => None,
            Self::Infinite => Some(0),
            Self::Finite(n) => Some(n.get()),
        }
    }
}

/// Logical canvas and timing for one traversal of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GifInfo {
    /// Logical screen width in pixels.
    pub width: u16,
    /// Logical screen height in pixels.
    pub height: u16,
    /// Number of image descriptors, independent of looping.
    pub frame_count: u32,
    /// Loop metadata, if present.
    pub loop_count: LoopCount,
    /// Sum of unadjusted delays in hundredths of a second.
    pub duration_cs: u64,
    /// Number of frames with zero or omitted delay.
    pub zero_delay_frames: u32,
}

/// One full canvas. Copy the bytes if needed beyond the next decoder operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRef<'frame> {
    /// Top-to-bottom, tightly packed RGBA8 with straight alpha.
    pub rgba: &'frame [u8],
    /// Unadjusted display time in hundredths of a second.
    pub delay_cs: u16,
}

/// An owned, editable canvas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StillImage {
    /// Width in pixels.
    pub width: u16,
    /// Height in pixels.
    pub height: u16,
    /// Top-to-bottom, tightly packed RGBA8 with straight alpha.
    pub rgba: Vec<u8>,
}

/// Color mapping when a frame has more colors than the available palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Dither {
    /// Choose a palette entry without diffusing errors.
    None,
    /// Distribute quantization errors to neighboring pixels.
    FloydSteinberg,
}

/// Shared options for still images and animations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodeOptions {
    /// Pixels with alpha at or below this value are transparent.
    pub alpha_threshold: u8,
    /// Applied only if the frame needs color reduction.
    pub dither: Dither,
    /// Limits for this encoder.
    pub limits: Limits,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        Self {
            alpha_threshold: 127,
            dither: Dither::FloydSteinberg,
            limits: Limits::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_absent_infinite_and_finite_loops() {
        for raw in [None, Some(0), Some(1), Some(u16::MAX)] {
            assert_eq!(LoopCount::from_raw(raw).to_raw(), raw);
        }
    }
}
