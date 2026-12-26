//! An exact palette for small color sets, otherwise weighted median cut.

mod search;

use self::search::Search;
use crate::{Dither, EncodeOptions, Result, dither::Diffusion, limits::filled};

type Rgb = [u8; 3];
const BINS: usize = 1 << 15;
const SPARSE_LIMIT: usize = 8 * 256;
const EMPTY: u16 = u16::MAX;
const EXACT_SLOTS: usize = 512;

fn hash([r, g, b]: Rgb, slots: usize) -> usize {
    let h = u32::from_le_bytes([r, g, b, 0]).wrapping_mul(0x9e37_79b1);
    let h = (h ^ (h >> 16)).wrapping_mul(0x85eb_ca6b);
    (h >> (32 - slots.ilog2())) as usize
}

fn dense_key([r, g, b]: Rgb) -> usize {
    (usize::from(r) << 10) | (usize::from(g) << 5) | usize::from(b)
}

fn distance(a: Rgb, b: Rgb) -> u32 {
    let dr = i32::from(a[0]) - i32::from(b[0]);
    let dg = i32::from(a[1]) - i32::from(b[1]);
    let db = i32::from(a[2]) - i32::from(b[2]);
    (dr * dr + dg * dg + db * db) as u32
}

#[derive(Clone, Copy, Default)]
struct Bin {
    color: Rgb,
    count: u32,
    sum: [u64; 3],
}

impl Bin {
    fn add(&mut self, pixel: &[u8]) {
        self.count += 1;
        for (total, &component) in self.sum.iter_mut().zip(pixel) {
            *total += u64::from(component);
        }
    }

    fn mean(&self) -> Rgb {
        let count = u64::from(self.count);
        self.sum.map(|s| ((s + count / 2) / count) as u8)
    }
}

// Index a sparse 24-bit RGB cube with a 16/4/4-bit radix table. Each new
// bin needs at most one page per level. Page zero always stays empty, so
// even missing colors take just three indexed reads with no probe chains.
const ROWS: usize = 1 << 16;
const PAGE_SIZE: usize = 16;
const LEVEL_SIZE: usize = (SPARSE_LIMIT + 1) * PAGE_SIZE;

struct SparseMap {
    rows: Vec<u16>,
    pages: Vec<u16>,
    entries: Vec<u16>,
}

impl SparseMap {
    const BYTES: usize = (ROWS + 2 * LEVEL_SIZE) * size_of::<u16>();

    fn new() -> Result<Self> {
        Ok(Self {
            rows: filled(ROWS, 0)?,
            pages: filled(LEVEL_SIZE, 0)?,
            entries: filled(LEVEL_SIZE, EMPTY)?,
        })
    }

    fn parts([r, g, b]: Rgb) -> (usize, usize, usize) {
        (
            usize::from(u16::from_le_bytes([g, b])),
            usize::from(r) / PAGE_SIZE,
            usize::from(r) % PAGE_SIZE,
        )
    }

    fn slot(&self, color: Rgb) -> usize {
        let (row, high, low) = Self::parts(color);
        let page = self.pages[usize::from(self.rows[row]) * PAGE_SIZE + high];
        usize::from(page) * PAGE_SIZE + low
    }

    fn insert(&mut self, color: Rgb, bin: u16) {
        // A new page takes its first bin's unique number, offset by one.
        let (row, high, low) = Self::parts(color);
        if self.rows[row] == 0 {
            self.rows[row] = bin + 1;
        }
        let page = &mut self.pages[usize::from(self.rows[row]) * PAGE_SIZE + high];
        if *page == 0 {
            *page = bin + 1;
        }
        self.entries[usize::from(*page) * PAGE_SIZE + low] = bin;
    }

    // Initially entries hold bin numbers. After median cut those same
    // slots hold final palette indices, never overwritten by diffusion.
    fn collect(&mut self, rgba: &[u8], alpha: u8, shift: u8, bins: &mut [Bin]) -> Option<usize> {
        let mut used = 0;
        for p in rgba.as_chunks::<4>().0 {
            if p[3] <= alpha {
                continue;
            }
            let color = [p[0] >> shift, p[1] >> shift, p[2] >> shift];
            let mut k = self.entries[self.slot(color)];
            if k == EMPTY {
                if used == bins.len() {
                    return None;
                }
                k = used as u16;
                self.insert(color, k);
                bins[used].color = color;
                used += 1;
            }
            bins[usize::from(k)].add(p);
        }
        Some(used)
    }
}

enum Mapping {
    Exact,
    Sparse { shift: u8, table: SparseMap },
    Dense(Vec<u16>),
}

impl Mapping {
    fn nearest(&mut self, rgb: Rgb, search: &mut Search<'_>) -> u8 {
        // Only diffusion can reach a bin missing from the input. Memoize
        // its center without ever evicting an observed bin's mean.
        match self {
            Self::Dense(indices) => {
                let slot = &mut indices[dense_key(rgb.map(|v| v >> 3))];
                if *slot == EMPTY {
                    *slot = u16::from(search.find(center(rgb, 3)));
                }
                *slot as u8
            }
            Self::Sparse { shift, table } => {
                let color = rgb.map(|v| v >> *shift);
                let index = table.entries[table.slot(color)];
                if index != EMPTY {
                    return index as u8;
                }
                search.find(center(rgb, *shift))
            }
            Self::Exact => unreachable!("exact palettes bypass reduction"),
        }
    }
}

fn center(rgb: Rgb, shift: u8) -> Rgb {
    let color = rgb.map(|v| v >> shift);
    if color == [0; 3] {
        [0; 3]
    } else if color == [255 >> shift; 3] {
        [255; 3]
    } else {
        color.map(|v| (v << shift) | ((1 << shift) / 2))
    }
}

#[derive(Clone, Copy, Default)]
struct ColorBox {
    start: usize,
    end: usize,
    weight: u64,
    score: u64,
    axis: usize,
}

impl ColorBox {
    fn new(keys: &[u16], histogram: &[Bin], start: usize, end: usize) -> Self {
        let mut weight = 0;
        let mut lo = [255; 3];
        let mut hi = [0; 3];
        for &k in &keys[start..end] {
            let bin = &histogram[k as usize];
            weight += u64::from(bin.count);
            for (axis, c) in bin.color.into_iter().enumerate() {
                lo[axis] = lo[axis].min(c);
                hi[axis] = hi[axis].max(c);
            }
        }
        // Strict comparison resolves ties in R, G, B order.
        let mut result = Self {
            start,
            end,
            weight,
            ..Self::default()
        };
        for axis in 0..3 {
            let score = weight * u64::from(hi[axis] - lo[axis]);
            if score > result.score {
                result.score = score;
                result.axis = axis;
            }
        }
        result
    }

    fn split(self, keys: &mut [u16], histogram: &[Bin]) -> (Self, Self) {
        keys[self.start..self.end].sort_unstable_by_key(|&k| {
            let color = histogram[k as usize].color;
            (color[self.axis], color)
        });
        // Stop short of the last bin even if that bin holds most of the mass.
        let mut mid = self.start;
        let mut weight = 0;
        while mid < self.end - 1 && weight * 2 < self.weight {
            weight += u64::from(histogram[keys[mid] as usize].count);
            mid += 1;
        }
        (
            Self::new(keys, histogram, self.start, mid),
            Self::new(keys, histogram, mid, self.end),
        )
    }

    fn mean(self, keys: &[u16], histogram: &[Bin]) -> Rgb {
        let mut sum = [0; 3];
        for &k in &keys[self.start..self.end] {
            let bin = histogram[k as usize];
            for (total, value) in sum.iter_mut().zip(bin.sum) {
                *total += value;
            }
        }
        sum.map(|v| ((v + self.weight / 2) / self.weight) as u8)
    }
}

pub(crate) struct Palette {
    colors: [Rgb; 256],
    len: usize,
    transparent: bool,
    exact: [u16; EXACT_SLOTS],
    mapping: Mapping,
}

impl Palette {
    pub(crate) fn build(rgba: &[u8], options: EncodeOptions, reserve: bool) -> Result<Self> {
        let alpha = options.alpha_threshold;
        let (pixels, _) = rgba.as_chunks::<4>();
        let transparent = reserve || pixels.iter().any(|p| p[3] <= alpha);
        let mut map = Self {
            colors: [[0; 3]; 256],
            len: usize::from(transparent),
            transparent,
            exact: [EMPTY; EXACT_SLOTS],
            mapping: Mapping::Exact,
        };
        for p in pixels {
            if p[3] <= alpha {
                continue;
            }
            let color = [p[0], p[1], p[2]];
            let slot = map.slot(color);
            if map.exact[slot] != EMPTY {
                continue;
            }
            if map.len == 256 {
                map.reduce(rgba, options)?;
                break;
            }
            map.exact[slot] = map.len as u16;
            map.colors[map.len] = color;
            map.len += 1;
        }
        Ok(map)
    }

    fn slot(&self, rgb: Rgb) -> usize {
        let mut i = hash(rgb, EXACT_SLOTS);
        while self.exact[i] != EMPTY && self.colors[self.exact[i] as usize] != rgb {
            i = (i + 1) & (EXACT_SLOTS - 1);
        }
        i
    }

    fn reduce(&mut self, rgba: &[u8], options: EncodeOptions) -> Result<()> {
        // Reducing precision one bit per component merges at most eight
        // bins, leaving enough for 256 colors after a sparse pass overflows.
        options
            .limits
            .check_working(Self::cut_bytes(SPARSE_LIMIT) + SparseMap::BYTES)?;
        for shift in 0..3 {
            let mut table = SparseMap::new()?;
            let mut bins = filled(SPARSE_LIMIT, Bin::default())?;
            let Some(used) = table.collect(rgba, options.alpha_threshold, shift, &mut bins) else {
                continue;
            };
            let mut keys = filled(used, 0u16)?;
            for (k, key) in keys.iter_mut().enumerate() {
                *key = k as u16;
            }
            self.cut(&mut keys, &bins)?;
            for bin in &bins[..used] {
                let slot = table.slot(bin.color);
                table.entries[slot] = u16::from(self.closest_index(bin.mean()));
            }
            self.mapping = Mapping::Sparse { shift, table };
            return Ok(());
        }

        // At five bits every possible bin has its own slot. Reuse the
        // median-cut scratch space as the final lookup table.
        options.limits.check_working(Self::cut_bytes(BINS))?;
        let mut bins = filled(BINS, Bin::default())?;
        let mut keys = filled(BINS, 0u16)?;
        let mut used = 0;
        for p in rgba.as_chunks::<4>().0 {
            if p[3] <= options.alpha_threshold {
                continue;
            }
            let color = [p[0] >> 3, p[1] >> 3, p[2] >> 3];
            let k = dense_key(color);
            let bin = &mut bins[k];
            if bin.count == 0 {
                keys[used] = k as u16;
                used += 1;
                bin.color = color;
            }
            bin.add(p);
        }
        self.cut(&mut keys[..used], &bins)?;
        for (slot, bin) in keys.iter_mut().zip(&bins) {
            *slot = if bin.count == 0 {
                EMPTY
            } else {
                u16::from(self.closest_index(bin.mean()))
            };
        }
        self.mapping = Mapping::Dense(keys);
        Ok(())
    }

    const fn cut_bytes(capacity: usize) -> usize {
        size_of::<Self>()
            + capacity * (size_of::<Bin>() + size_of::<u16>())
            + 256 * size_of::<ColorBox>()
    }

    fn cut(&mut self, keys: &mut [u16], bins: &[Bin]) -> Result<()> {
        let first = usize::from(self.transparent);
        self.colors.fill([0; 3]);
        self.len = 256;

        let mut boxes = filled(256, ColorBox::default())?;
        boxes[0] = ColorBox::new(keys, bins, 0, keys.len());
        let mut count = 1;
        while count < 256 - first {
            let mut selected = 0;
            for i in 1..count {
                if boxes[i].score > boxes[selected].score {
                    selected = i;
                }
            }
            // More populated bins than boxes guarantees a non-singleton box.
            let (left, right) = boxes[selected].split(keys, bins);
            boxes[selected] = left;
            boxes[count] = right;
            count += 1;
        }
        for (out, group) in self.colors[first..].iter_mut().zip(&boxes[..count]) {
            *out = group.mean(keys, bins);
        }
        Ok(())
    }

    pub(crate) fn table(&self) -> &[Rgb] {
        &self.colors[..self.len.max(2).next_power_of_two()]
    }

    pub(crate) fn transparent(&self) -> bool {
        self.transparent
    }

    pub(crate) fn mapping_bytes(&self, width: u16, dither: Dither) -> usize {
        let table = match &self.mapping {
            Mapping::Exact => return 0,
            Mapping::Sparse { .. } => SparseMap::BYTES,
            Mapping::Dense(_) => BINS * size_of::<u16>(),
        };
        let rows = if dither == Dither::FloydSteinberg {
            Diffusion::working_bytes(width)
        } else {
            0
        };
        let search = if self.needs_search_cache(dither) {
            Search::BYTES
        } else {
            0
        };
        table + search + rows
    }

    fn needs_search_cache(&self, dither: Dither) -> bool {
        matches!(self.mapping, Mapping::Sparse { .. }) && dither == Dither::FloydSteinberg
    }

    fn closest_index(&self, rgb: Rgb) -> u8 {
        search::closest(&self.colors, usize::from(self.transparent), rgb)
    }

    pub(crate) fn map(
        mut self,
        rgba: &[u8],
        width: u16,
        options: EncodeOptions,
        mut emit: impl FnMut(u8) -> Result<()>,
    ) -> Result<()> {
        let (pixels, _) = rgba.as_chunks::<4>();
        if matches!(self.mapping, Mapping::Exact) {
            for p in pixels {
                let index = if p[3] <= options.alpha_threshold {
                    0
                } else {
                    self.exact[self.slot([p[0], p[1], p[2]])] as u8
                };
                emit(index)?;
            }
            return Ok(());
        }

        let first = usize::from(self.transparent);
        let mut search = Search::new(&self.colors, first, self.needs_search_cache(options.dither))?;
        let mut diffusion = match options.dither {
            Dither::None => None,
            Dither::FloydSteinberg => Some(Diffusion::new(width)?),
        };
        for row in pixels.chunks_exact(usize::from(width)) {
            for (x, pixel) in row.iter().enumerate() {
                if pixel[3] <= options.alpha_threshold {
                    emit(0)?;
                    continue;
                }
                let rgb = [pixel[0], pixel[1], pixel[2]];
                let index = if let Some(rows) = &mut diffusion {
                    let adjusted = rows.adjust(x, rgb);
                    let index = self.mapping.nearest(adjusted, &mut search);
                    rows.spread(x, adjusted, self.colors[index as usize]);
                    index
                } else {
                    self.mapping.nearest(rgb, &mut search)
                };
                emit(index)?;
            }
            if let Some(rows) = &mut diffusion {
                rows.end_row();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorKind;

    #[test]
    fn sparse_table_handles_the_last_page_and_absent_keys() {
        // Same offset on 2,048 distinct pages, ending at RGB white.
        let mut pixels: Vec<u8> = (ROWS - SPARSE_LIMIT..ROWS)
            .flat_map(|row| {
                let [g, b] = (row as u16).to_le_bytes();
                [255, g, b, 255]
            })
            .collect();
        let options = EncodeOptions::default();
        let palette = Palette::build(&pixels, options, false).unwrap();
        let Mapping::Sparse { shift: 0, table } = &palette.mapping else {
            panic!("the sparse limit is inclusive");
        };
        assert_eq!(table.slot([255; 3]), LEVEL_SIZE - 1);
        assert_eq!(table.entries[table.slot([254, 255, 255])], EMPTY);
        assert_eq!(table.entries[table.slot([0, 255, 255])], EMPTY);
        assert_eq!(table.entries[table.slot([0; 3])], EMPTY);
        for pixel in pixels.as_chunks::<4>().0 {
            let color = [pixel[0], pixel[1], pixel[2]];
            let index = table.entries[table.slot(color)];
            assert_eq!(index, u16::from(palette.closest_index(color)));
        }
        pixels.extend_from_slice(&[0, 0, 0, 255]);
        let next = Palette::build(&pixels, options, false).unwrap();
        assert!(matches!(next.mapping, Mapping::Sparse { shift: 1, .. }));
    }

    #[test]
    fn working_limits_include_live_tables_in_each_phase() {
        let mut pixels = Vec::new();
        for i in 0..=SPARSE_LIMIT {
            pixels.extend_from_slice(&[
                (i & 31) as u8 * 8,
                ((i >> 5) & 31) as u8 * 8,
                (i >> 10) as u8 * 8,
                255,
            ]);
        }
        for (input, cut, table, extra) in [
            (
                &pixels[..SPARSE_LIMIT * 4],
                Palette::cut_bytes(SPARSE_LIMIT) + SparseMap::BYTES,
                SparseMap::BYTES,
                Search::BYTES,
            ),
            (
                &pixels[..],
                Palette::cut_bytes(BINS),
                BINS * size_of::<u16>(),
                0,
            ),
        ] {
            let mut options = EncodeOptions::default();
            options.limits.max_working_bytes = cut as u32 - 1;
            assert!(
                matches!(Palette::build(input, options, false), Err(e) if e.kind() == ErrorKind::LimitExceeded)
            );
            options.limits.max_working_bytes += 1;
            let palette = Palette::build(input, options, false).unwrap();
            assert_eq!(palette.mapping_bytes(512, Dither::None), table);
            assert_eq!(
                palette.mapping_bytes(512, Dither::FloydSteinberg),
                table + extra + Diffusion::working_bytes(512)
            );
        }
    }
}
