//! Color quality regressions seen when exact GIF palette capacity is exceeded.

use komagif::{Dither, EncodeOptions, Encoder, Limits, LoopCount, decode_still, encode_still};

fn pixels(rgba: &[u8]) -> std::slice::Iter<'_, [u8; 4]> {
    let (pixels, rest) = rgba.as_chunks::<4>();
    assert!(rest.is_empty());
    pixels.iter()
}

fn gradient(rows: u16) -> Vec<u8> {
    (0..rows)
        .flat_map(|_| (0..=255).flat_map(|v| [v, v, v, 255]))
        .collect()
}

fn roundtrip(width: u16, image: &[u8], animation: bool, dither: Dither) -> Vec<u8> {
    let height = u16::try_from(image.len() / (usize::from(width) * 4)).unwrap();
    let options = EncodeOptions {
        dither,
        ..EncodeOptions::default()
    };
    let file = if animation {
        let mut writer =
            Encoder::new(Vec::new(), width, height, LoopCount::Infinite, options).unwrap();
        writer.write_frame(image, 8).unwrap();
        writer.finish().unwrap()
    } else {
        encode_still(width, height, image, options).unwrap()
    };
    decode_still(&file, Limits::default()).unwrap().rgba
}

#[test]
fn single_color_overflow_preserves_gray_ramp() {
    for animation in [true, false] {
        let mut image = gradient(8);
        if !animation {
            // Black is still used by seven other rows.
            image[3] = 0;
        }
        for dither in [Dither::None, Dither::FloydSteinberg] {
            let out = roundtrip(256, &image, animation, dither);
            let mut used = [false; 256];
            let mut max_error = 0;
            for (original, pixel) in pixels(&image).zip(pixels(&out)) {
                assert_eq!(pixel[3], original[3]);
                if original[3] != 0 {
                    assert_eq!(pixel[0], pixel[1]);
                    assert_eq!(pixel[0], pixel[2]);
                    used[usize::from(pixel[0])] = true;
                    max_error = max_error.max(original[0].abs_diff(pixel[0]));
                }
            }
            assert_eq!(used.into_iter().filter(|&v| v).count(), 255);
            assert!(max_error <= 1, "maximum error: {max_error}");
        }
    }
}

#[test]
fn adding_one_accent_to_a_ramp_does_not_destroy_the_ramp() {
    let mut image = gradient(1);
    image.extend_from_slice(&[255, 0, 0, 255]);
    let output = roundtrip(257, &image, false, Dither::None);
    assert_eq!(&output[1024..], &[255, 0, 0, 255]);
    let total_error: u32 = pixels(&output[..1024])
        .enumerate()
        .map(|(i, p)| u32::from(p[0].abs_diff(i as u8)))
        .sum();
    assert_eq!(total_error, 1);
}

#[test]
fn no_dither_mapping_is_independent_of_the_first_row() {
    let mut image = gradient(8);
    let original = roundtrip(256, &image, true, Dither::None);
    for (x, pixel) in image[..1024].as_chunks_mut::<4>().0.iter_mut().enumerate() {
        pixel[..3].fill(255 - x as u8);
    }
    let flipped = roundtrip(256, &image, true, Dither::None);
    let changed = pixels(&original[1024..])
        .zip(pixels(&flipped[1024..]))
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(changed, 0, "unchanged rows must not flicker");
}

#[test]
fn dense_gradients_keep_the_palette_when_precision_changes() {
    // Each group has eight colors. At the next finer precision they would
    // occupy 2,056 bins, just over the sparse histogram's limit.
    for step in [2, 4, 8] {
        let mut image = Vec::new();
        for group in 0..257 {
            let base = [group % 16, group / 16 % 16, group / 256].map(|v| v as u8 * step);
            for n in 0..8 {
                for (axis, component) in base.iter().enumerate() {
                    image.push(component + ((n >> axis) & 1) * (step - 1));
                }
                image.push(255);
            }
        }
        let out = roundtrip(257, &image, false, Dither::None);
        let colors: std::collections::BTreeSet<_> = pixels(&out).collect();
        assert_eq!(colors.len(), 256, "step {step}");
        let reversed: Vec<u8> = pixels(&image).rev().flatten().copied().collect();
        let other = roundtrip(257, &reversed, false, Dither::None);
        assert!(pixels(&out).eq(pixels(&other).rev()), "step {step}");
    }
}

// This grid occupies 2,048 bins one level finer and 256 at the requested
// step. A few extra colors push only the finer level over budget.
fn add_precision_grid(image: &mut Vec<u8>, step: u8) {
    let half = step / 2;
    for r in 0..16 {
        for g in 0..16 {
            for b in 0..8 {
                image.extend([64 + r * half, 64 + g * half, 96 + b * half, 255]);
            }
        }
    }
}

#[test]
fn coarse_bins_preserve_flat_colors_across_the_rgb_range() {
    const WIDTH: u16 = 128;
    for step in [2, 4, 8] {
        let half = step / 2;
        let high = 255 - (half - 1);
        // For each eight-row stripe, put one row in a neighboring bin.
        // The neighbor can be closer to the stripe's bin center than the
        // stripe itself, even though both colors are in the palette.
        let stripes = [
            ([0, 0, 255], [step, half, high]),
            ([0, 0, 200], [step, half, 200 + half]),
            ([128, 160, 64], [128 + step, 160 + half, 64 + half]),
            ([0; 3], [step, half, half]),
            ([255; 3], [255 - step, high, high]),
        ];
        let mut image = Vec::new();
        for ([r, g, b], _) in stripes {
            image.extend([r, g, b, 255].repeat(8 * usize::from(WIDTH)));
        }
        for (_, [r, g, b]) in stripes {
            image.extend([r, g, b, 255].repeat(usize::from(WIDTH)));
        }
        let flat_bytes = image.len();

        add_precision_grid(&mut image, step);
        for animation in [false, true] {
            for dither in [Dither::None, Dither::FloydSteinberg] {
                let out = roundtrip(WIDTH, &image, animation, dither);
                let changed = pixels(&out[..flat_bytes])
                    .zip(pixels(&image[..flat_bytes]))
                    .filter(|(a, b)| a != b)
                    .count();
                assert_eq!(changed, 0, "step {step}, animation={animation}, {dither:?}");
            }
        }
    }
}

// The first pixel shares a bin with 254 copies of its upper corner.
// Its negative error pushes the next pixel into a bin absent from the input.
fn diffusion_pair(step: u8, second: [u8; 4], neighbor: [u8; 4]) -> Vec<u8> {
    let high = 16 + step - 1;
    let mut image = vec![16, 16, 16, 255];
    image.extend(second);
    image.extend([high, high, high, 255].repeat(254));
    image.extend(second.repeat(256));
    image.extend(neighbor.repeat(256));
    add_precision_grid(&mut image, step);
    image
}

#[test]
fn sparse_dither_uses_the_nearest_color_for_an_unobserved_bin() {
    // Rounding 16 to 19 diffuses -1. The adjusted [79, 0, 0] falls in a
    // six-bit bin centered at [78, 2, 2], closer to [75, 2, 2] than [80, 0, 0].
    let image = diffusion_pair(4, [80, 0, 0, 255], [75, 2, 2, 255]);
    let out = roundtrip(128, &image, false, Dither::FloydSteinberg);
    assert_eq!(&out[..8], &[19, 19, 19, 255, 75, 2, 2, 255]);
}

#[test]
fn unobserved_endpoint_bins_use_pure_black_and_white() {
    // At both six and five bits, black favors the second pixel's color,
    // while the geometric bin center would favor its neighbor. Mirror for white.
    for step in [4, 8] {
        let v = step / 2 - 1;
        let mut image = diffusion_pair(step, [0, 0, step, 255], [step, v, v, 255]);
        for invert in [false, true] {
            if invert {
                for pixel in image.as_chunks_mut::<4>().0 {
                    for c in &mut pixel[..3] {
                        *c = 255 - *c;
                    }
                }
            }
            let out = roundtrip(128, &image, false, Dither::FloydSteinberg);
            assert_eq!(&out[..4], &image[8..12], "step {step}, invert={invert}");
            assert_eq!(&out[4..8], &image[4..8], "step {step}, invert={invert}");
        }
    }
}

#[test]
fn colliding_bins_keep_their_own_nearest_palette_color() {
    // Scatter 2,000 colors across RGB space, just below the point where
    // the histogram starts combining colors. Each bin has one exact RGB.
    let image: Vec<_> = (0..2000u32)
        .flat_map(|i| {
            let [_, r, g, b] = i.wrapping_mul(0x9e37_79b1).to_le_bytes();
            [r, g, b, 255]
        })
        .collect();
    let options = EncodeOptions {
        dither: Dither::None,
        ..EncodeOptions::default()
    };
    let gif = encode_still(100, 20, &image, options).unwrap();
    let out = decode_still(&gif, Limits::default()).unwrap().rgba;
    // Compare to every entry, including colors that a broken cache skips.
    let palette = &gif[13..13 + (6 << (gif[10] & 7))];
    for (original, mapped) in pixels(&image).zip(pixels(&out)) {
        let distance = |rgb: &[u8]| {
            (0..3)
                .map(|c| u32::from(original[c].abs_diff(rgb[c])).pow(2))
                .sum::<u32>()
        };
        let error = distance(mapped);
        assert!(
            palette
                .as_chunks::<3>()
                .0
                .iter()
                .all(|rgb| distance(rgb) >= error),
            "{original:?} mapped to {mapped:?}"
        );
    }
    let reversed: Vec<_> = pixels(&image).rev().flatten().copied().collect();
    let other = roundtrip(100, &reversed, false, Dither::None);
    assert!(pixels(&out).eq(pixels(&other).rev()));
}

#[test]
fn diffusion_near_a_bin_edge_cannot_displace_black_or_white() {
    for invert in [false, true] {
        let mut image = Vec::new();
        for i in 0..2000 {
            let mut rgb = match i {
                0 => [18; 3],
                1 => [9; 3],
                2..100 => [23; 3],
                100..200 => [10; 3],
                200..1600 => [0; 3],
                _ => [
                    120 + (i % 8) as u8,
                    112 + ((i >> 3) % 8) as u8,
                    128 + ((i >> 6) % 8) as u8,
                ],
            };
            if invert {
                rgb = rgb.map(|v| 255 - v);
            }
            image.extend_from_slice(&rgb);
            image.push(255);
        }
        let out = roundtrip(100, &image, false, Dither::FloydSteinberg);
        let changed = pixels(&out[800..6400])
            .zip(pixels(&image[800..6400]))
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(changed, 0, "black/white region changed, inverted={invert}");
    }
}
