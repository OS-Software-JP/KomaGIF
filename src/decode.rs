use std::{borrow::Cow, fmt, ops::Range};

use crate::composite::{Canvas, Rect};
use crate::format::read::Reader;
use crate::lzw::decode::{Dictionary, WORKING_BYTES};
use crate::{Error, ErrorKind, FrameRef, GifInfo, Limits, LoopCount, Result, StillImage};

/// Decode an editable RGBA8 canvas, rejecting a second image descriptor.
///
/// This reports [`ErrorKind::AnimatedInput`] even when `limits.max_frames` is 1.
/// Use [`Decoder`] to intentionally extract only the first frame of an animation.
pub fn decode_still(input: &[u8], limits: Limits) -> Result<StillImage> {
    let mut decoder = Decoder::open(Cow::Borrowed(input), limits, true)?;
    decoder.render()?;
    let buffers = decoder
        .buffers
        .ok_or_else(|| Error::new(ErrorKind::InvalidState))?;
    Ok(StillImage {
        width: decoder.info.width,
        height: decoder.info.height,
        rgba: buffers.canvas.rgba,
    })
}

struct Buffers {
    canvas: Canvas,
    dictionary: Dictionary,
}

/// A sequential GIF reader over a complete, borrowed input.
///
/// Construction validates the block structure and gathers metadata. Individual
/// LZW streams are checked lazily. Only the current composited canvas and at
/// most one region needed for restore-to-previous are retained.
pub struct Decoder<'src> {
    input: Cow<'src, [u8]>,
    info: GifInfo,
    global: Range<usize>,
    position: usize,
    remaining: u32,
    saved_bytes: usize,
    buffers: Option<Buffers>,
    failed: bool,
}

impl fmt::Debug for Decoder<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decoder")
            .field("info", &self.info)
            .field("remaining", &self.remaining)
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown", feature = "wasm-api"))]
impl Decoder<'static> {
    pub(crate) fn from_owned(input: Vec<u8>, limits: Limits) -> Result<Self> {
        Self::open(Cow::Owned(input), limits, false)
    }
}

impl<'src> Decoder<'src> {
    /// Scan the GIF, including loop extensions after the last image.
    pub fn new(input: &'src [u8], limits: Limits) -> Result<Self> {
        Self::open(Cow::Borrowed(input), limits, false)
    }

    fn open(input: Cow<'src, [u8]>, limits: Limits, still: bool) -> Result<Self> {
        limits.validate()?;
        limits.check_input(input.len())?;
        let mut reader = Reader::new(&input, 0);
        let (width, height, flags) = reader.header()?;
        let pixels = check_dimensions(limits, width, height, 6)?;
        let canvas_bytes = rgba_bytes(pixels, 6)?;
        let mut saved_bytes = 0;
        check_budget(limits, canvas_bytes, saved_bytes, 6)?;

        let start = reader.pos;
        let palette = reader.palette(flags)?;
        let global = start..reader.pos;
        let mut frame_count = 0;
        let mut duration_cs = 0;
        let mut zero_delay_frames = 0;
        while let Some(image) = reader.next_image(frame_count != 0)? {
            if still && frame_count != 0 {
                return Err(Error::at(ErrorKind::AnimatedInput, image.offset));
            }
            // The number of 10-byte descriptors always fits in the u32 input budget.
            frame_count += 1;
            limits
                .check_frames(frame_count)
                .map_err(|e| Error::at(e.kind(), image.offset))?;
            check_dimensions(limits, image.width, image.height, image.offset + 5)?;
            if image.control.disposal == 3 {
                let clipped = Rect::clip(&image, width, height);
                saved_bytes = saved_bytes.max(rgba_bytes(clipped.pixels(), image.offset)?);
                check_budget(limits, canvas_bytes, saved_bytes, image.offset)?;
            }

            reader.image_data(&image, palette)?;
            reader.skip_blocks()?;
            duration_cs += u64::from(image.control.delay);
            zero_delay_frames += u32::from(image.control.delay == 0);
        }
        if frame_count == 0 {
            return Err(Error::at(ErrorKind::InvalidData, reader.pos - 1));
        }
        let info = GifInfo {
            width,
            height,
            frame_count,
            loop_count: LoopCount::from_raw(reader.loop_count),
            duration_cs,
            zero_delay_frames,
        };
        Ok(Self {
            input,
            info,
            position: global.end,
            global,
            remaining: frame_count,
            saved_bytes,
            buffers: None,
            failed: false,
        })
    }

    /// Return the metadata for one traversal, even after the last frame.
    pub fn info(&self) -> GifInfo {
        self.info
    }

    /// Borrow the next full canvas before disposal. Returns `Ok(None)` at
    /// the end of the file without looping. A failed read cannot be retried.
    pub fn next_frame(&mut self) -> Result<Option<FrameRef<'_>>> {
        if self.failed {
            return Err(Error::new(ErrorKind::InvalidState));
        }
        if self.remaining == 0 {
            self.release();
            return Ok(None);
        }
        let delay_cs = match self.render() {
            Ok(delay) => delay,
            Err(error) => {
                self.failed = true;
                self.release();
                return Err(error);
            }
        };
        let buffers = self
            .buffers
            .as_ref()
            .ok_or_else(|| Error::new(ErrorKind::InvalidState))?;
        Ok(Some(FrameRef {
            rgba: &buffers.canvas.rgba,
            delay_cs,
        }))
    }

    fn release(&mut self) {
        self.buffers = None;
        self.input = Cow::Borrowed(&[]);
    }

    fn render(&mut self) -> Result<u16> {
        let buffers = match &mut self.buffers {
            Some(buffers) => buffers,
            slot => slot.insert(Buffers {
                canvas: Canvas::new(self.info.width, self.info.height, self.saved_bytes)?,
                dictionary: Dictionary::new()?,
            }),
        };
        let mut reader = Reader::new(&self.input, self.position);
        let image = reader
            .next_image(false)?
            .ok_or_else(|| Error::at(ErrorKind::InvalidData, self.position))?;
        let (palette, minimum) = reader.image_data(&image, &self.input[self.global.clone()])?;
        buffers.dictionary.expand(
            minimum,
            usize::from(image.width) * usize::from(image.height),
            reader.compressed_bytes(),
            buffers.canvas.painter(&image, palette),
        )?;
        reader.skip_blocks()?;
        self.position = reader.pos;
        self.remaining -= 1;
        Ok(image.control.delay)
    }
}

fn check_dimensions(limits: Limits, w: u16, h: u16, offset: usize) -> Result<usize> {
    if w == 0 || h == 0 {
        return Err(Error::at(
            ErrorKind::InvalidData,
            if w == 0 { offset } else { offset + 2 },
        ));
    }
    limits
        .check_pixels(w, h)
        .map_err(|e| Error::at(e.kind(), offset))
}

fn rgba_bytes(pixels: usize, offset: usize) -> Result<usize> {
    pixels
        .checked_mul(4)
        .filter(|&n| n <= isize::MAX as usize)
        .ok_or_else(|| Error::at(ErrorKind::LimitExceeded, offset))
}

fn check_budget(limits: Limits, canvas: usize, saved: usize, offset: usize) -> Result<()> {
    let total = canvas
        .checked_add(saved)
        .and_then(|n| n.checked_add(WORKING_BYTES))
        .ok_or_else(|| Error::at(ErrorKind::LimitExceeded, offset))?;
    limits
        .check_working(total)
        .map_err(|e| Error::at(e.kind(), offset))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_budgets_only_clipped_restore_region_and_allocates_lazily() {
        let mut input = *include_bytes!("../tests/fixtures/restore.gif");
        input[28] = 3 << 2; // disposal 3 on a two-pixel image
        input[34] = 1; // only one pixel visible
        let mut limits = Limits {
            max_working_bytes: WORKING_BYTES as u32 + 2 * 4 + 4,
            ..Limits::default()
        };
        let mut decoder = Decoder::new(&input, limits).unwrap();
        assert_eq!(decoder.saved_bytes, 4);
        assert!(decoder.buffers.is_none());
        decoder.next_frame().unwrap().unwrap();
        assert!(decoder.buffers.is_some());
        decoder.next_frame().unwrap().unwrap();
        assert!(decoder.next_frame().unwrap().is_none());
        assert!(decoder.buffers.is_none());
        limits.max_working_bytes -= 1;
        let error = Decoder::new(&input, limits).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::LimitExceeded);
        assert_eq!(error.offset(), Some(33));
    }
}
