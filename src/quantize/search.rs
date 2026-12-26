//! Exact nearest-color lookup for the colors introduced by error diffusion.

use super::{Rgb, distance, hash};
use crate::{Result, limits::filled};

pub(super) fn closest(colors: &[Rgb; 256], first: usize, rgb: Rgb) -> u8 {
    let mut index = first;
    let mut best = distance(rgb, colors[first]);
    for (i, &color) in colors.iter().enumerate().skip(first + 1) {
        let d = distance(rgb, color);
        if d < best {
            best = d;
            index = i;
        }
    }
    index as u8
}

#[derive(Clone, Copy)]
struct CacheEntry {
    rgb: Rgb,
    index: u8,
}

// One bit per palette entry in each cube. Small cubes help separate
// neighbors even when most colors occupy a narrow range of RGB space.
type Candidates = [u64; 4];
const CUBE_SIDE: u8 = 16;
const CUBES_PER_AXIS: usize = 256 / CUBE_SIDE as usize;
const CUBES: usize = CUBES_PER_AXIS.pow(3);
const CACHE_LEN: usize = 1 << 15;

pub(super) struct Search<'a> {
    colors: &'a [Rgb; 256],
    first: usize,
    cubes: Vec<Candidates>,
    cache: Vec<CacheEntry>,
}

impl<'a> Search<'a> {
    pub(super) const BYTES: usize =
        CUBES * size_of::<Candidates>() + CACHE_LEN * size_of::<CacheEntry>();

    pub(super) fn new(colors: &'a [Rgb; 256], first: usize, accelerate: bool) -> Result<Self> {
        // The first opaque palette entry is always its own closest match.
        let seed = CacheEntry {
            rgb: colors[first],
            index: first as u8,
        };
        Ok(Self {
            colors,
            first,
            cubes: filled(if accelerate { CUBES } else { 0 }, [0; 4])?,
            cache: filled(if accelerate { CACHE_LEN } else { 0 }, seed)?,
        })
    }

    pub(super) fn find(&mut self, rgb: Rgb) -> u8 {
        if self.cache.is_empty() {
            return closest(self.colors, self.first, rgb);
        }
        let entry = &mut self.cache[hash(rgb, CACHE_LEN)];
        if entry.rgb == rgb {
            return entry.index;
        }
        let [r, g, b] = rgb.map(|c| usize::from(c / CUBE_SIDE));
        let mask = &mut self.cubes[(r * CUBES_PER_AXIS + g) * CUBES_PER_AXIS + b];
        if *mask == [0; 4] {
            *mask = candidates(self.colors, self.first, rgb);
        }
        let mut best = u32::MAX;
        // Scan set bits in palette order to preserve the low-index tie break.
        for (block, &word) in mask.iter().enumerate() {
            let mut bits = word;
            while bits != 0 {
                let i = block * 64 + bits.trailing_zeros() as usize;
                let d = distance(rgb, self.colors[i]);
                if d < best {
                    best = d;
                    entry.index = i as u8;
                }
                bits &= bits - 1;
            }
        }
        entry.rgb = rgb;
        entry.index
    }
}

fn candidates(colors: &[Rgb; 256], first: usize, rgb: Rgb) -> Candidates {
    let low = rgb.map(|v| v - v % CUBE_SIDE);
    let mid = low.map(|v| v + CUBE_SIDE / 2);
    let reference = colors[closest(colors, first, mid) as usize];
    let mut mask = [0; 4];
    for (i, &color) in colors.iter().enumerate().skip(first) {
        // The difference of squared distances is affine in RGB. If a color
        // loses to the reference even at its most favorable corner, it cannot
        // be nearest anywhere in the cube. Keep ties, including the reference.
        let corner = std::array::from_fn(|c| {
            if color[c] > reference[c] {
                low[c] + (CUBE_SIDE - 1)
            } else {
                low[c]
            }
        });
        if distance(color, corner) <= distance(reference, corner) {
            mask[i / 64] |= 1 << (i % 64);
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pruned_search_matches_a_full_scan_in_every_cube() {
        let colors = std::array::from_fn(|i| {
            let [_, r, g, b] = (i as u32).wrapping_mul(0x9e37_79b1).to_le_bytes();
            [r, g, b]
        });
        for first in [0, 1] {
            let mut search = Search::new(&colors, first, true).unwrap();
            for cube in 0..CUBES {
                let low = [CUBES_PER_AXIS.pow(2), CUBES_PER_AXIS, 1]
                    .map(|stride| ((cube / stride) % CUBES_PER_AXIS) as u8 * CUBE_SIDE);
                for corner in 0..8 {
                    let rgb =
                        std::array::from_fn(|i| low[i] + ((corner >> i) & 1) * (CUBE_SIDE - 1));
                    assert_eq!(search.find(rgb), closest(&colors, first, rgb), "{rgb:?}");
                }
            }
        }
    }

    #[test]
    fn clustered_palette_matches_a_full_scan() {
        // Pack an 8 x 8 x 4 palette into a 32-level range, then check
        // every color in that range, including ties and cache collisions.
        let colors = std::array::from_fn(|i| {
            let i = i as u8;
            [96 + (i & 7) * 4, 96 + ((i >> 3) & 7) * 4, 96 + (i >> 6) * 8]
        });
        let mut search = Search::new(&colors, 1, true).unwrap();
        for r in 96..128 {
            for g in 96..128 {
                for b in 96..128 {
                    let rgb = [r, g, b];
                    assert_eq!(search.find(rgb), closest(&colors, 1, rgb), "{rgb:?}");
                }
            }
        }
    }

    #[test]
    fn search_buffers_match_the_working_budget() {
        let colors = [[0; 3]; 256];
        for accelerate in [false, true] {
            let search = Search::new(&colors, 0, accelerate).unwrap();
            let bytes = size_of_val(search.cubes.as_slice()) + size_of_val(search.cache.as_slice());
            assert_eq!(bytes, if accelerate { Search::BYTES } else { 0 });
        }
    }

    #[test]
    fn first_cache_hit_skips_the_transparent_index() {
        let mut colors = [[0; 3]; 256];
        colors[1] = [42, 7, 154];
        let mut search = Search::new(&colors, 1, true).unwrap();
        // A fresh cache is seeded with the first opaque color.
        assert_eq!(search.find(colors[1]), 1);
    }

    #[test]
    fn tie_at_cube_boundary_keeps_the_lower_palette_index() {
        let mut colors = [[255; 3]; 256];
        colors[0] = [31, 16, 16]; // Transparent.
        colors[63] = [32, 16, 16];
        colors[64] = [30, 16, 16];
        // Index 64 wins at the cube center. Index 63 can only tie it
        // at the high red boundary, so pruning must keep that tie.
        let mut search = Search::new(&colors, 1, true).unwrap();
        assert_eq!(search.find([31, 16, 16]), 63);
    }

    #[test]
    fn ties_and_cache_collisions_preserve_the_first_opaque_match() {
        let mut colors = [[255; 3]; 256];
        colors[0] = [1; 3]; // Transparent, even though its RGB is an exact match.
        colors[63] = [0; 3];
        colors[64] = [2; 3];
        let mut search = Search::new(&colors, 1, true).unwrap();
        let low = [1; 3];
        let high = (128..=255u8)
            .flat_map(|r| (0..=255u8).map(move |g| [r, g, 255]))
            .find(|&rgb| hash(rgb, CACHE_LEN) == hash(low, CACHE_LEN))
            .unwrap();
        for _ in 0..2 {
            assert_eq!(search.find(low), 63);
            assert_eq!(search.find(high), 1);
        }
    }
}
