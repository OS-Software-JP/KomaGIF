//! GIF LZW, emitting bytes least significant bit first.

use super::{MAX_BITS, MAX_CODES};
use crate::{Result, limits::filled};

// A 20-bit (prefix, suffix) key and its nonzero 12-bit code fit in one word.
// Keep the hash table below half full so a miss always finds an empty slot.
const SLOTS: usize = MAX_CODES * 2;
pub(crate) const WORKING_BYTES: usize = SLOTS * size_of::<u32>();

pub(crate) struct Compressor<F> {
    emit: F,
    table: Vec<u32>,
    clear: u16,
    next: u16,
    width: u8,
    prefix: Option<u16>,
    bits: u32,
    pending: u8,
}

impl<F: FnMut(u8) -> Result<()>> Compressor<F> {
    pub(crate) fn new(minimum: u8, emit: F) -> Result<Self> {
        let clear = 1 << minimum;
        let mut compressor = Self {
            emit,
            table: filled(SLOTS, 0)?,
            clear,
            next: clear + 2,
            width: minimum + 1,
            prefix: None,
            bits: 0,
            pending: 0,
        };
        compressor.code(clear)?;
        Ok(compressor)
    }

    fn code(&mut self, code: u16) -> Result<()> {
        self.bits |= u32::from(code) << self.pending;
        self.pending += self.width;
        while self.pending >= 8 {
            (self.emit)(self.bits as u8)?;
            self.bits >>= 8;
            self.pending -= 8;
        }
        Ok(())
    }

    // The decoder learns a phrase one code later than the encoder. Advance
    // after emitting a prefix, including the final prefix before the end code.
    fn emit_prefix(&mut self, prefix: u16) -> Result<()> {
        self.code(prefix)?;
        if self.width < MAX_BITS && self.next == 1 << self.width {
            self.width += 1;
        }
        Ok(())
    }

    pub(crate) fn push(&mut self, index: u8) -> Result<()> {
        let Some(prefix) = self.prefix else {
            self.prefix = Some(u16::from(index));
            return Ok(());
        };

        let key = (u32::from(prefix) << 8) | u32::from(index);
        let hash = key.wrapping_mul(0x9e37_79b1);
        let mut slot = (hash >> (32 - SLOTS.ilog2())) as usize;
        loop {
            let entry = self.table[slot];
            if entry == 0 {
                break;
            }
            if entry >> MAX_BITS == key {
                self.prefix = Some((entry as usize & (MAX_CODES - 1)) as u16);
                return Ok(());
            }
            slot = (slot + 1) & (SLOTS - 1);
        }

        self.emit_prefix(prefix)?;
        if usize::from(self.next) < MAX_CODES {
            self.table[slot] = (key << MAX_BITS) | u32::from(self.next);
            self.next += 1;
        } else {
            self.code(self.clear)?;
            self.table.fill(0);
            self.next = self.clear + 2;
            self.width = self.clear.ilog2() as u8 + 1;
        }
        self.prefix = Some(u16::from(index));
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<()> {
        if let Some(prefix) = self.prefix {
            self.emit_prefix(prefix)?;
        }
        self.code(self.clear + 1)?;
        if self.pending != 0 {
            (self.emit)(self.bits as u8)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(minimum: u8, indices: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut compressor = Compressor::new(minimum, |byte| {
            bytes.push(byte);
            Ok(())
        })
        .unwrap();
        for &index in indices {
            compressor.push(index).unwrap();
        }
        compressor.finish().unwrap();
        bytes
    }

    #[test]
    fn end_code_uses_the_decoders_width() {
        // Clear 4, 0, 1, 2 (3 bits each), end 5 (4 bits), LSB first.
        assert_eq!(packed(2, &[0, 1, 2]), [0x44, 0x54]);
        // The next prefix, 3, must also use 4 bits here.
        assert_eq!(packed(2, &[0, 1, 2, 3]), [0x44, 0x34, 0x05]);
    }

    #[test]
    fn zero_key_is_not_the_empty_slot() {
        // Clear 4, 0, dictionary entry 6 (00), end 5.
        assert_eq!(packed(2, &[0, 0, 0]), [0x84, 0x0b]);
    }

    #[test]
    fn last_dictionary_code_is_emitted_before_clear() {
        // Every adjacent pair is unique, so each literal adds one entry.
        // The first 00 fills slot 4095 and the overlapping 00 uses it (KwKwK).
        const PAIRS: usize = 4095 - 258;
        let indices: Vec<u8> = (1..=8)
            .flat_map(|lo| (16..=255).flat_map(move |hi| [lo, hi]))
            .take(PAIRS)
            .chain([0, 0, 0, 1, 16, 1, 16])
            .collect();
        let bytes = packed(8, &indices);
        let mut bit = 0usize;
        let mut read = |width: usize| {
            let mut code = 0u16;
            for shift in 0..width {
                code |= u16::from((bytes[bit / 8] >> (bit % 8)) & 1) << shift;
                bit += 1;
            }
            code
        };

        assert_eq!(read(9), 256);
        for (i, &literal) in indices[..=PAIRS].iter().enumerate() {
            // The decoder consumes 255 literals at 9 bits, then 512 at
            // 10 bits and 1024 at 11 bits before reaching 12 bits.
            let width = match i {
                0..255 => 9,
                255..767 => 10,
                767..1791 => 11,
                _ => 12,
            };
            assert_eq!(read(width), u16::from(literal), "literal {i}");
        }
        assert_eq!(read(12), 4095);
        assert_eq!(read(12), 256);
        // The former first pair must be learned again after the clear.
        assert_eq!([read(9), read(9), read(9), read(9)], [1, 16, 258, 257]);
        assert_eq!(bit.div_ceil(8), bytes.len());
    }
}
