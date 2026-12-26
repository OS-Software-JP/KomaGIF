use std::{
    fmt,
    io::{self, Write},
};

use crate::{
    EncodeOptions, Error, ErrorKind, LoopCount, Result,
    format::write::{BUFFER_BYTES, Writer},
    lzw::encode::{Compressor, WORKING_BYTES},
    quantize::Palette,
};

// The palette is built before compression. The histogram used for median
// cut has already been released when the dictionary and error rows are live.
const IMAGE_BYTES: usize = size_of::<Palette>() + WORKING_BYTES + BUFFER_BYTES;

pub(crate) fn validate_still(
    width: u16,
    height: u16,
    len: usize,
    options: EncodeOptions,
) -> Result<()> {
    options.limits.validate()?;
    options.limits.check_rgba(width, height, len)?;
    options.limits.check_working(IMAGE_BYTES)
}

/// Encode one tightly packed, straight-alpha RGBA8 image as GIF89a.
///
/// Opaque images can use all 256 palette entries. Pixels with alpha at or
/// below the threshold share one transparent entry when present.
pub fn encode_still(
    width: u16,
    height: u16,
    rgba: &[u8],
    options: EncodeOptions,
) -> Result<Vec<u8>> {
    validate_still(width, height, rgba.len(), options)?;
    let mut writer = Output::writer(width, height, options);
    write_image(&mut writer, rgba, options, None)?;
    Ok(writer.finish()?.into_vec())
}

/// A streaming GIF89a encoder. Frames cover the whole canvas and reserve
/// transparent index 0 to allow moving subjects to clear the previous frame.
///
/// Call [`finish`](Self::finish) to write the trailer and flush the writer.
/// Dropping the encoder leaves an incomplete file.
pub struct Encoder<W> {
    writer: Writer<W>,
    options: EncodeOptions,
    frames: u32,
    committed: u32,
    failed: bool,
}

impl<W> fmt::Debug for Encoder<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Encoder")
            .field("width", &self.writer.width)
            .field("height", &self.writer.height)
            .field("frames", &self.frames)
            .field("output_bytes", &self.committed)
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

impl<W: Write> Encoder<W> {
    /// Write the logical screen and optional loop extension to `writer`.
    pub fn new(
        writer: W,
        width: u16,
        height: u16,
        loop_count: LoopCount,
        options: EncodeOptions,
    ) -> Result<Self> {
        Self::start(
            Writer::new(
                writer,
                width,
                height,
                options.limits.max_output_bytes,
                Error::from,
            ),
            loop_count,
            options,
        )
    }

    fn start(mut writer: Writer<W>, loop_count: LoopCount, options: EncodeOptions) -> Result<Self> {
        let limits = options.limits;
        limits.validate()?;
        let pixels = limits.check_pixels(writer.width, writer.height)?;
        if pixels > isize::MAX as usize / 4 {
            return Err(Error::new(ErrorKind::LimitExceeded));
        }
        limits.check_working(IMAGE_BYTES)?;
        // The global background index matches transparent index 0 in each
        // local palette. GIF requires at least two entries in a color table.
        writer.header(&[[0; 3]; 2], loop_count.to_raw())?;
        Ok(Self {
            committed: writer.count(),
            writer,
            options,
            frames: 0,
            failed: false,
        })
    }

    pub(crate) fn validate_frame(&self, len: usize) -> Result<()> {
        if self.failed {
            return Err(Error::new(ErrorKind::InvalidState));
        }
        let limits = self.options.limits;
        let next = self
            .frames
            .checked_add(1)
            .ok_or_else(|| Error::new(ErrorKind::LimitExceeded))?;
        limits.check_frames(next)?;
        limits.check_rgba(self.writer.width, self.writer.height, len)
    }

    /// Encode a full canvas with a delay in hundredths of a second.
    ///
    /// The input can be reused immediately on return. An error invalidates
    /// the encoder, since partial frame data may have reached the writer.
    pub fn write_frame(&mut self, rgba: &[u8], delay_cs: u16) -> Result<()> {
        let valid = self.validate_frame(rgba.len());
        self.failed = true;
        valid?;
        write_image(&mut self.writer, rgba, self.options, Some(delay_cs))?;
        self.committed = self.writer.count();
        self.frames += 1;
        self.failed = false;
        Ok(())
    }

    /// GIF bytes through the last completed frame or header. This excludes
    /// the trailer and any partial bytes left by a failed operation.
    pub fn output_bytes(&self) -> u32 {
        self.committed
    }

    /// Write the trailer, flush, and return the underlying writer.
    /// At least one frame must have completed, with no errors.
    pub fn finish(self) -> Result<W> {
        if self.failed || self.frames == 0 {
            return Err(Error::new(ErrorKind::InvalidState));
        }
        self.writer.finish()
    }
}

fn write_image<W: Write>(
    writer: &mut Writer<W>,
    rgba: &[u8],
    options: EncodeOptions,
    frame_delay: Option<u16>,
) -> Result<()> {
    let width = writer.width;
    let palette = Palette::build(rgba, options, frame_delay.is_some())?;
    options
        .limits
        .check_working(IMAGE_BYTES + palette.mapping_bytes(width, options.dither))?;
    let colors = palette.table();
    if frame_delay.is_none() {
        writer.header(colors, None)?;
    }
    let minimum = (colors.len().ilog2() as u8).max(2);
    let mut blocks = writer.image(
        frame_delay.unwrap_or(0),
        palette.transparent(),
        frame_delay.map(|_| colors),
        minimum,
    )?;
    let mut compressor = Compressor::new(minimum, |byte| blocks.push(byte))?;
    palette.map(rgba, width, options, |index| compressor.push(index))?;
    compressor.finish()?;
    blocks.finish()
}

/// Codec-owned destination. External writers have their own allocation policy.
#[derive(Default)]
pub(crate) struct Output(Vec<u8>);

impl Output {
    fn writer(width: u16, height: u16, options: EncodeOptions) -> Writer<Self> {
        Writer::new(
            Self::default(),
            width,
            height,
            options.limits.max_output_bytes,
            |e| match e.kind() {
                io::ErrorKind::OutOfMemory => Error::new(ErrorKind::AllocationFailed),
                io::ErrorKind::FileTooLarge => Error::new(ErrorKind::LimitExceeded),
                _ => e.into(),
            },
        )
    }

    pub(crate) fn into_vec(self) -> Vec<u8> {
        self.0
    }

    fn grow(&mut self, additional: usize, max_len: usize) -> io::Result<()> {
        let len = self.0.len();
        if additional > max_len - len {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let capacity = self.0.capacity();
        if capacity > max_len / 2 {
            // Doubling would exceed isize::MAX, e.g. at 1 GiB on wasm32.
            // Halve the remaining gap to avoid reallocating for every block.
            let target = capacity + (max_len - capacity).div_ceil(2);
            self.0.try_reserve_exact(additional.max(target - len))
        } else {
            self.0.try_reserve(additional)
        }
        .map_err(|_| io::ErrorKind::OutOfMemory.into())
    }
}

impl Write for Output {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > self.0.capacity() - self.0.len() {
            self.grow(buf.len(), isize::MAX as usize)?;
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown", feature = "wasm-api"))]
impl Encoder<Output> {
    pub(crate) fn buffered(
        width: u16,
        height: u16,
        loop_count: LoopCount,
        options: EncodeOptions,
    ) -> Result<Self> {
        Self::start(Output::writer(width, height, options), loop_count, options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_growth_near_the_vector_limit() {
        // Model a signed 8-bit size limit without allocating a huge Vec.
        let mut out = Output(vec![0; 64]);
        out.grow(1, 127).unwrap();
        assert_eq!(out.0.capacity(), 96);
        out.grow(63, 127).unwrap();
        assert_eq!(out.0.capacity(), 127);
        assert_eq!(
            out.grow(64, 127).unwrap_err().kind(),
            io::ErrorKind::FileTooLarge
        );
    }
}
