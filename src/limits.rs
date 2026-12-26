use crate::{Error, ErrorKind, Result};

/// Inclusive, nonzero limits per decoder or encoder.
///
/// Working memory is accounted separately from compressed input and output,
/// caller-owned data, and buffers used to transfer pixels to or from JavaScript.
/// These limits do not bound an entire process or WebAssembly instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Maximum length of a compressed input file. Defaults to 128 MiB.
    pub max_input_bytes: u32,
    /// Maximum pixels in the screen and each image before clipping.
    pub max_pixels: u32,
    /// Maximum images per file, independent of looping.
    pub max_frames: u32,
    /// Maximum total bytes in codec working buffers. Defaults to 512 MiB.
    pub max_working_bytes: u32,
    /// Maximum GIF length, including header and trailer. Defaults to 256 MiB.
    pub max_output_bytes: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: 128 << 20,
            max_pixels: 40_000_000,
            max_frames: 10_000,
            max_working_bytes: 512 << 20,
            max_output_bytes: 256 << 20,
        }
    }
}

impl Limits {
    pub(crate) fn validate(self) -> Result<()> {
        if self.max_input_bytes == 0
            || self.max_pixels == 0
            || self.max_frames == 0
            || self.max_working_bytes == 0
            || self.max_output_bytes == 0
        {
            return Err(Error::new(ErrorKind::InvalidArgument));
        }
        Ok(())
    }

    pub(crate) fn check_input(self, len: usize) -> Result<()> {
        if len > self.max_input_bytes as usize || len > isize::MAX as usize {
            return Err(Error::new(ErrorKind::LimitExceeded));
        }
        Ok(())
    }

    pub(crate) fn check_pixels(self, width: u16, height: u16) -> Result<usize> {
        if width == 0 || height == 0 {
            return Err(Error::new(ErrorKind::InvalidArgument));
        }
        // A pair of u16 dimensions can be multiplied exactly in u32.
        let pixels = u32::from(width) * u32::from(height);
        if pixels > self.max_pixels {
            return Err(Error::new(ErrorKind::LimitExceeded));
        }
        Ok(pixels as usize)
    }

    pub(crate) fn check_rgba(self, width: u16, height: u16, len: usize) -> Result<()> {
        let pixels = self.check_pixels(width, height)?;
        if pixels > isize::MAX as usize / 4 {
            return Err(Error::new(ErrorKind::LimitExceeded));
        }
        if len != pixels * 4 {
            return Err(Error::new(ErrorKind::InvalidArgument));
        }
        Ok(())
    }

    pub(crate) fn check_working(self, bytes: usize) -> Result<()> {
        if bytes > self.max_working_bytes as usize {
            return Err(Error::new(ErrorKind::LimitExceeded));
        }
        Ok(())
    }

    pub(crate) fn check_frames(self, count: u32) -> Result<()> {
        if count > self.max_frames {
            return Err(Error::new(ErrorKind::LimitExceeded));
        }
        Ok(())
    }
}

/// Allocate a checked, initialized buffer without infallible capacity growth.
pub(crate) fn filled<T: Copy>(len: usize, value: T) -> Result<Vec<T>> {
    if len
        .checked_mul(size_of::<T>())
        .is_none_or(|n| n > isize::MAX as usize)
    {
        return Err(Error::new(ErrorKind::LimitExceeded));
    }
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(len)
        .map_err(|_| Error::new(ErrorKind::AllocationFailed))?;
    buffer.resize(len, value);
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inclusive_limits_and_validation_order() {
        let limits = Limits {
            max_input_bytes: 5,
            max_pixels: 6,
            max_frames: 7,
            max_working_bytes: 8,
            max_output_bytes: 9,
        };
        limits.validate().unwrap();
        limits.check_input(5).unwrap();
        limits.check_rgba(2, 3, 24).unwrap();
        limits.check_frames(7).unwrap();
        limits.check_working(8).unwrap();
        for result in [
            limits.check_input(6),
            limits.check_rgba(2, 4, 0),
            limits.check_rgba(u16::MAX, u16::MAX, 0),
            limits.check_frames(8),
            limits.check_working(9),
        ] {
            assert_eq!(result.unwrap_err().kind(), ErrorKind::LimitExceeded);
        }
        for result in [
            Limits {
                max_frames: 0,
                ..limits
            }
            .validate(),
            limits.check_rgba(0, 1, 0),
            limits.check_rgba(2, 3, 23),
        ] {
            assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidArgument);
        }
    }

    #[test]
    fn unrepresentable_buffers_are_rejected_before_allocation() {
        assert_eq!(
            filled(usize::MAX, 0u16).unwrap_err().kind(),
            ErrorKind::LimitExceeded
        );
        assert_eq!(filled(3, 8u8).unwrap(), [8, 8, 8]);
    }
}
