//! GIF block framing. Both decoding passes use the same cursor and bounds checks.

use crate::{Error, ErrorKind, Result};

#[derive(Clone, Copy, Default)]
pub(crate) struct Control {
    pub(crate) delay: u16,
    pub(crate) disposal: u8,
    pub(crate) transparent: Option<u8>,
}

pub(crate) struct Image {
    pub(crate) offset: usize,
    pub(crate) left: u16,
    pub(crate) top: u16,
    pub(crate) width: u16,
    pub(crate) height: u16,
    pub(crate) control: Control,
    flags: u8,
}

impl Image {
    pub(crate) fn interlaced(&self) -> bool {
        self.flags & 0x40 != 0
    }
}

pub(crate) struct Reader<'src> {
    input: &'src [u8],
    pub(crate) pos: usize,
    pub(crate) loop_count: Option<u16>,
}

fn le(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

impl<'src> Reader<'src> {
    pub(crate) fn new(input: &'src [u8], pos: usize) -> Self {
        Self {
            input,
            pos,
            loop_count: None,
        }
    }

    fn take(&mut self, len: usize) -> Result<&'src [u8]> {
        let bytes = self.input[self.pos..]
            .get(..len)
            .ok_or_else(|| Error::at(ErrorKind::UnexpectedEof, self.input.len()))?;
        self.pos += len;
        Ok(bytes)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub(crate) fn header(&mut self) -> Result<(u16, u16, u8)> {
        let magic = self.take(6)?;
        if magic != b"GIF87a" && magic != b"GIF89a" {
            return Err(Error::at(ErrorKind::InvalidData, 0));
        }
        let screen = self.take(7)?;
        Ok((le(screen), le(&screen[2..]), screen[4]))
    }

    pub(crate) fn palette(&mut self, flags: u8) -> Result<&'src [u8]> {
        if flags & 0x80 == 0 {
            return Ok(&[]);
        }
        self.take(6 << (flags & 7))
    }

    fn block(&mut self) -> Result<&'src [u8]> {
        let size = self.byte()?;
        self.take(usize::from(size))
    }

    pub(crate) fn skip_blocks(&mut self) -> Result<()> {
        while !self.block()?.is_empty() {}
        Ok(())
    }

    fn extension_header(&mut self, expected: u8) -> Result<&'src [u8]> {
        let offset = self.pos;
        if self.byte()? != expected {
            return Err(Error::at(ErrorKind::InvalidData, offset));
        }
        self.take(usize::from(expected))
    }

    fn control(&mut self) -> Result<Control> {
        let offset = self.pos;
        let size = self.byte()?;
        if size < 4 {
            return Err(Error::at(ErrorKind::InvalidData, offset));
        }
        // ZeroBG accepts extra fields before the required terminator.
        let fields = self.take(usize::from(size))?;
        if self.byte()? != 0 {
            return Err(Error::at(ErrorKind::InvalidData, self.pos - 1));
        }
        Ok(Control {
            delay: le(&fields[1..]),
            disposal: (fields[0] >> 2) & 7,
            transparent: (fields[0] & 1 != 0).then_some(fields[3]),
        })
    }

    fn application(&mut self) -> Result<()> {
        let name = self.extension_header(11)?;
        if name != b"NETSCAPE2.0" && name != b"ANIMEXTS1.0" {
            return self.skip_blocks();
        }

        // A split loop record is also accepted if it is the entire payload.
        let mut split = [0; 3];
        let mut total = 0;
        loop {
            let block = self.block()?;
            if block.is_empty() {
                break;
            }
            let end = total + block.len();
            if let [1, lo, hi] = block {
                self.loop_count = Some(u16::from_le_bytes([*lo, *hi]));
            } else if end <= split.len() {
                split[total..end].copy_from_slice(block);
            }
            total = end;
        }
        if total == split.len() && split[0] == 1 {
            self.loop_count = Some(le(&split[1..]));
        }
        Ok(())
    }

    /// Stop at the end of the descriptor so still-image detection can precede
    /// frame limits, reads of a local palette and validation of the image data.
    pub(crate) fn next_image(&mut self, allow_eof: bool) -> Result<Option<Image>> {
        let mut control = Control::default();
        while self.pos < self.input.len() {
            let offset = self.pos;
            match self.byte()? {
                0x3b => return Ok(None),
                0x21 => match self.byte()? {
                    0xf9 => control = self.control()?,
                    0xff => self.application()?,
                    0x01 => {
                        // Plain text is a rendering block, so it consumes a GCE.
                        self.extension_header(12)?;
                        self.skip_blocks()?;
                        control = Control::default();
                    }
                    _ => self.skip_blocks()?,
                },
                0x2c => {
                    let data = self.take(9)?;
                    return Ok(Some(Image {
                        offset,
                        left: le(data),
                        top: le(&data[2..]),
                        width: le(&data[4..]),
                        height: le(&data[6..]),
                        flags: data[8],
                        control,
                    }));
                }
                _ => return Err(Error::at(ErrorKind::InvalidData, offset)),
            }
        }
        // EOF at a block boundary is accepted if at least one image was read.
        if allow_eof {
            Ok(None)
        } else {
            Err(Error::at(ErrorKind::UnexpectedEof, self.pos))
        }
    }

    pub(crate) fn image_data(
        &mut self,
        image: &Image,
        global: &'src [u8],
    ) -> Result<(&'src [u8], u8)> {
        let local = self.palette(image.flags)?;
        let minimum = self.byte()?;
        if !(2..=8).contains(&minimum) {
            return Err(Error::at(ErrorKind::InvalidData, self.pos - 1));
        }
        Ok((if local.is_empty() { global } else { local }, minimum))
    }

    /// The cursor advances a block at a time. After the last requested pixel,
    /// `skip_blocks` can skip straight to the terminator, even mid-payload.
    pub(crate) fn compressed_bytes(&mut self) -> impl FnMut() -> Result<(u8, usize)> + '_ {
        let mut remaining: &[u8] = &[];
        move || {
            if remaining.is_empty() {
                remaining = self.block()?;
                if remaining.is_empty() {
                    return Err(Error::at(ErrorKind::InvalidData, self.pos - 1));
                }
            }
            let position = self.pos - remaining.len();
            let byte = remaining[0];
            remaining = &remaining[1..];
            Ok((byte, position))
        }
    }
}
