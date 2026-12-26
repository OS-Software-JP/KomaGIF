use crate::{Result, limits::filled};

type ErrorPixel = [i32; 3];

/// Two scanlines of signed errors in sixteenths. Padding on each side
/// absorbs diffusion past the edge without wrapping it to the next row.
pub(crate) struct Diffusion {
    row: Vec<ErrorPixel>,
    next: Vec<ErrorPixel>,
}

impl Diffusion {
    pub(crate) fn working_bytes(width: u16) -> usize {
        (usize::from(width) + 2) * 2 * size_of::<ErrorPixel>()
    }

    pub(crate) fn new(width: u16) -> Result<Self> {
        let len = usize::from(width) + 2;
        Ok(Self {
            row: filled(len, [0; 3])?,
            next: filled(len, [0; 3])?,
        })
    }

    pub(crate) fn adjust(&self, x: usize, rgb: [u8; 3]) -> [u8; 3] {
        std::array::from_fn(|c| (i32::from(rgb[c]) + self.row[x + 1][c] / 16).clamp(0, 255) as u8)
    }

    pub(crate) fn spread(&mut self, x: usize, rgb: [u8; 3], mapped: [u8; 3]) {
        for c in 0..3 {
            let error = i32::from(rgb[c]) - i32::from(mapped[c]);
            self.row[x + 2][c] += error * 7;
            self.next[x][c] += error * 3;
            self.next[x + 1][c] += error * 5;
            self.next[x + 2][c] += error;
        }
    }

    pub(crate) fn end_row(&mut self) {
        std::mem::swap(&mut self.row, &mut self.next);
        self.next.fill([0; 3]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_errors_round_toward_zero() {
        let mut rows = Diffusion::new(2).unwrap();
        rows.spread(0, [0, 0, 3], [1, 3, 0]);
        // The next pixel receives [-7, -21, 21] sixteenths.
        assert_eq!(rows.adjust(1, [10; 3]), [10, 9, 11]);
    }

    #[test]
    fn signed_diffusion_and_transparent_gap() {
        let mut rows = Diffusion::new(3).unwrap();
        rows.spread(0, [16, 0, 0], [0, 16, 0]);
        assert_eq!(rows.adjust(1, [0, 20, 0]), [7, 13, 0]);
        // A transparent pixel skips spread(), absorbing any incoming error.
        assert_eq!(rows.adjust(2, [0; 3]), [0; 3]);
        rows.end_row();
        assert_eq!(rows.adjust(0, [0, 20, 0]), [5, 15, 0]);
        assert_eq!(rows.adjust(1, [0, 20, 0]), [1, 19, 0]);
        rows.end_row();
        assert_eq!(rows.adjust(1, [0; 3]), [0; 3]);
    }
}
