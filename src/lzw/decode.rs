//! GIF LZW with a reusable dictionary and a bounded reverse expansion stack.

use super::{MAX_BITS, MAX_CODES};
use crate::{Error, ErrorKind, Result, limits::filled};

#[derive(Clone, Copy, Default)]
struct Entry {
    prefix: u16,
    suffix: u8,
}

pub(crate) const WORKING_BYTES: usize = MAX_CODES * (size_of::<Entry>() + size_of::<u8>());

pub(crate) struct Dictionary {
    entries: Vec<Entry>,
    stack: Vec<u8>,
}

impl Dictionary {
    pub(crate) fn new() -> Result<Self> {
        Ok(Self {
            entries: filled(MAX_CODES, Entry::default())?,
            stack: filled(MAX_CODES, 0)?,
        })
    }

    pub(crate) fn expand(
        &mut self,
        minimum: u8,
        mut remaining: usize,
        mut read: impl FnMut() -> Result<(u8, usize)>,
        mut emit: impl FnMut(u8, usize) -> Result<()>,
    ) -> Result<()> {
        let clear = 1usize << minimum;
        let end = clear + 1;
        let mut next = end + 1;
        let mut width = minimum + 1;
        let mut previous = None;
        let mut head = 0;

        let mut bits = 0u32;
        let mut available = 0;
        let mut last_byte = 0;
        while remaining != 0 {
            let mut start = last_byte;
            while available < width {
                let (byte, position) = read()?;
                if available == 0 {
                    start = position;
                }
                last_byte = position;
                bits |= u32::from(byte) << available;
                available += 8;
            }
            let code = (bits as usize) & ((1 << width) - 1);
            bits >>= width;
            available -= width;

            if code == clear {
                // All old entries become inaccessible without zeroing the table.
                next = end + 1;
                width = minimum + 1;
                previous = None;
                continue;
            }
            if code == end || code > next {
                return Err(Error::at(ErrorKind::InvalidData, start));
            }

            // Prefixes precede their entries, so even the longest expansion,
            // including the special previous + first(previous) case, fits.
            let mut index = code;
            let mut used = 0;
            if code == next {
                index = previous.ok_or_else(|| Error::at(ErrorKind::InvalidData, start))?;
                self.stack[used] = head;
                used += 1;
            }
            while index >= clear {
                let entry = self.entries[index];
                self.stack[used] = entry.suffix;
                used += 1;
                index = usize::from(entry.prefix);
            }
            head = index as u8;
            self.stack[used] = head;
            for &color in self.stack[..=used].iter().rev() {
                emit(color, start)?;
                remaining -= 1;
                if remaining == 0 {
                    // A decoder only needs the declared image rectangle.
                    return Ok(());
                }
            }

            // GIF allows a full 12-bit table to remain in use indefinitely.
            if let Some(prefix) = previous
                && next < MAX_CODES
            {
                self.entries[next] = Entry {
                    prefix: prefix as u16,
                    suffix: head,
                };
                next += 1;
                if next == 1 << width && width < MAX_BITS {
                    width += 1;
                }
            }
            previous = Some(code);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Pack predetermined widths so decoder tests don't depend on the encoder's
    // dictionary or code-width logic.
    fn decode(minimum: u8, codes: &[(u16, u8)], count: usize) -> Result<Vec<u8>> {
        let mut packed = Vec::new();
        let (mut pending, mut bits) = (0u32, 0);
        for &(code, width) in codes {
            pending |= u32::from(code) << bits;
            bits += width;
            while bits >= 8 {
                packed.push(pending as u8);
                pending >>= 8;
                bits -= 8;
            }
        }
        if bits != 0 {
            packed.push(pending as u8);
        }
        let mut source = packed.into_iter().enumerate();
        let mut output = Vec::new();
        Dictionary::new()?.expand(
            minimum,
            count,
            || {
                let (pos, byte) = source.next().expect("unexpected read");
                Ok((byte, pos))
            },
            |byte, _| {
                output.push(byte);
                Ok(())
            },
        )?;
        Ok(output)
    }

    #[test]
    fn deferred_clear_preserves_entry_4095_and_resets_to_three_bits() {
        let mut codes = vec![(4, 3)];
        codes.extend([(1, 3); 3]);
        for width in 4..=12 {
            codes.extend(std::iter::repeat_n((1, width), 1 << (width - 1)));
        }
        // 4091 literals populate entries 6..4095, each representing [1, 1].
        // Keep reading the last dictionary entry, then clear and change width.
        codes.extend([(4095, 12); 64]);
        codes.extend([(4, 12), (3, 3), (0, 3), (5, 3)]);
        let mut expected = vec![1; 4091 + 128];
        expected.extend([3, 0]);
        assert_eq!(decode(2, &codes, expected.len()).unwrap(), expected);
    }

    #[test]
    fn next_free_code_expands_to_previous_string_plus_its_first_byte() {
        // 6 = AB, 8 = ABA. The last symbol is discarded for a shorter rectangle.
        let codes = [(4, 3), (0, 3), (1, 3), (6, 3), (8, 4), (5, 4)];
        assert_eq!(decode(2, &codes, 7).unwrap(), [0, 1, 0, 1, 0, 1, 0]);
        assert_eq!(decode(2, &codes, 6).unwrap(), [0, 1, 0, 1, 0, 1]);
    }

    #[test]
    fn all_minimum_sizes_widen_before_the_first_clear_and_restart() {
        for minimum in 2..=8 {
            let clear = 1u16 << minimum;
            let width = minimum + 1;
            let mut codes = vec![(clear, width)];
            let mut expected = Vec::new();
            // After clear - 1 literals the first width is exhausted.
            for color in 1..clear {
                codes.push((color, width));
                expected.push(color as u8);
            }
            codes.extend([(clear, width + 1), (1, width), (clear + 1, width)]);
            expected.push(1);
            assert_eq!(decode(minimum, &codes, expected.len()).unwrap(), expected);
        }
    }
}
