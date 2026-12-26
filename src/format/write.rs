//! GIF89a framing and bounded output to an arbitrary Rust writer.

use std::io::{self, Write};

use crate::{Error, ErrorKind, Result};

pub(crate) struct Writer<W> {
    inner: W,
    map_error: fn(io::Error) -> Error,
    bytes: u32,
    limit: u32,
    pub(crate) width: u16,
    pub(crate) height: u16,
}

fn table_flags(colors: &[[u8; 3]]) -> u8 {
    debug_assert!(colors.len().is_power_of_two() && (2..=256).contains(&colors.len()));
    0x80 | (colors.len().ilog2() as u8 - 1)
}

impl<W: Write> Writer<W> {
    pub(crate) fn new(
        inner: W,
        width: u16,
        height: u16,
        limit: u32,
        map_error: fn(io::Error) -> Error,
    ) -> Self {
        Self {
            inner,
            map_error,
            width,
            height,
            limit,
            bytes: 0,
        }
    }

    pub(crate) fn count(&self) -> u32 {
        self.bytes
    }

    fn write(&mut self, data: &[u8]) -> Result<()> {
        // Always leave room for the trailer. The counter also includes any
        // partial writes since the last complete frame.
        if data.len() >= (self.limit - self.bytes) as usize {
            return Err(Error::new(ErrorKind::LimitExceeded));
        }
        self.write_counted(data)
    }

    fn write_counted(&mut self, mut data: &[u8]) -> Result<()> {
        while !data.is_empty() {
            match self.inner.write(data) {
                Ok(0) => return Err((self.map_error)(io::ErrorKind::WriteZero.into())),
                Ok(n) if n <= data.len() => {
                    self.bytes += n as u32;
                    data = &data[n..];
                }
                Ok(_) => return Err((self.map_error)(io::ErrorKind::InvalidData.into())),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err((self.map_error)(e)),
            }
        }
        Ok(())
    }

    pub(crate) fn header(&mut self, colors: &[[u8; 3]], repeats: Option<u16>) -> Result<()> {
        let [w0, w1] = self.width.to_le_bytes();
        let [h0, h1] = self.height.to_le_bytes();
        self.write(b"GIF89a")?;
        // Global palette, 8-bit source color resolution, background index 0.
        self.write(&[w0, w1, h0, h1, 0x70 | table_flags(colors), 0, 0])?;
        self.write(colors.as_flattened())?;
        if let Some(count) = repeats {
            self.write(b"\x21\xff\x0bNETSCAPE2.0\x03\x01")?;
            let [lo, hi] = count.to_le_bytes();
            self.write(&[lo, hi, 0])?;
        }
        Ok(())
    }

    pub(crate) fn image(
        &mut self,
        delay_cs: u16,
        transparent: bool,
        local: Option<&[[u8; 3]]>,
        minimum: u8,
    ) -> Result<Subblocks<'_, W>> {
        let [lo, hi] = delay_cs.to_le_bytes();
        // Animated frames use local palettes, transparent index 0 and disposal 2.
        let disposal = if local.is_some() { 2 } else { 0 };
        let flags = (disposal << 2) | u8::from(transparent);
        self.write(&[0x21, 0xf9, 4, flags, lo, hi, 0, 0])?;
        let [w0, w1] = self.width.to_le_bytes();
        let [h0, h1] = self.height.to_le_bytes();
        self.write(&[
            0x2c,
            0,
            0,
            0,
            0,
            w0,
            w1,
            h0,
            h1,
            local.map_or(0, table_flags),
        ])?;
        if let Some(colors) = local {
            self.write(colors.as_flattened())?;
        }
        self.write(&[minimum])?;
        Ok(Subblocks {
            writer: self,
            buffer: [0; BUFFER_BYTES],
            len: 0,
        })
    }

    pub(crate) fn finish(mut self) -> Result<W> {
        // Consume the byte reserved by write(), checking the writer's progress
        // just as we do for the header and images.
        self.write_counted(&[0x3b])?;
        self.inner.flush().map_err(self.map_error)?;
        Ok(self.inner)
    }
}

// Length byte followed by at most 255 bytes of compressed image data.
pub(crate) const BUFFER_BYTES: usize = 256;

pub(crate) struct Subblocks<'a, W> {
    writer: &'a mut Writer<W>,
    buffer: [u8; BUFFER_BYTES],
    len: usize,
}

impl<W: Write> Subblocks<'_, W> {
    pub(crate) fn push(&mut self, byte: u8) -> Result<()> {
        self.len += 1;
        self.buffer[self.len] = byte;
        if self.len == 255 {
            self.drain()?;
        }
        Ok(())
    }

    fn drain(&mut self) -> Result<()> {
        self.buffer[0] = self.len as u8;
        self.writer.write(&self.buffer[..=self.len])?;
        self.len = 0;
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<()> {
        if self.len != 0 {
            self.drain()?;
        }
        self.writer.write(&[0])
    }
}
