//! Cross-decoder checks using a fixture produced without KomaGIF.

use std::num::NonZeroU16;

use komagif::{Decoder, Limits, LoopCount};

#[test]
fn overlapping_previous_frames_restore_the_canvas_before_the_next_save() {
    // Encoded with gif 0.14.2. The two Previous rectangles are 3x2 at (1,1)
    // and 2x3 at (2,0). Only the first uses a local palette (yellow, cyan,
    // magenta). The fourth frame clears its entire rectangle, even where the
    // image itself was transparent. Check the results seen in Chrome and FFmpeg.
    let input = include_bytes!("fixtures/layers.gif");
    let mut decoder = Decoder::new(input, Limits::default()).unwrap();
    let info = decoder.info();
    assert_eq!((info.width, info.height, info.frame_count), (5, 4, 5));
    assert_eq!(info.duration_cs, 52);
    assert_eq!(
        info.loop_count,
        LoopCount::Finite(NonZeroU16::new(3).unwrap())
    );

    for (delay, rows) in [
        (8, [b"RGBRG", b"GBRGB", b"BRGBR", b"RGBRG"]),
        (12, [b"RGBRG", b"GCRMB", b"BYCBR", b"RGBRG"]),
        (5, [b"RGRRG", b"GBBRB", b"BRGGR", b"RGBRG"]),
        (7, [b"RGBRG", b"GRBGB", b"BGGRR", b"RGBRG"]),
        (20, [b"RGBRG", b"G.B.B", b"B...R", b"RGBRG"]),
    ] {
        let frame = decoder.next_frame().unwrap().unwrap();
        assert_eq!(frame.delay_cs, delay);
        let (pixels, rest) = frame.rgba.as_chunks::<4>();
        assert!(rest.is_empty());
        assert_eq!(pixels.len(), 5 * 4);
        for (i, (&color, pixel)) in rows.into_iter().flatten().zip(pixels).enumerate() {
            let expected = match color {
                b'R' => [255, 0, 0, 255],
                b'G' => [0, 255, 0, 255],
                b'B' => [0, 0, 255, 255],
                b'C' => [0, 255, 255, 255],
                b'M' => [255, 0, 255, 255],
                b'Y' => [255, 255, 0, 255],
                b'.' => {
                    assert_eq!(pixel[3], 0, "pixel {i} should be transparent");
                    continue;
                }
                _ => unreachable!(),
            };
            assert_eq!(*pixel, expected, "delay {delay}, pixel {i}");
        }
    }
    assert!(decoder.next_frame().unwrap().is_none());
}
