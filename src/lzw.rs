//! GIF LZW operates on palette indices, independent of the color tables.

pub(crate) mod decode;
pub(crate) mod encode;

pub(crate) const MAX_BITS: u8 = 12;
pub(crate) const MAX_CODES: usize = 1 << MAX_BITS;
