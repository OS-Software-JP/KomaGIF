//! End-to-end invariants across GIF blocks, the LZW dictionary and compositing.

use std::num::NonZeroU16;

use komagif::{
    Decoder, Dither, EncodeOptions, Encoder, ErrorKind, Limits, LoopCount, decode_still,
    encode_still,
};

fn same_pixels(actual: &[u8], expected: &[u8]) {
    assert_eq!(actual.len(), expected.len());
    let pairs = std::iter::zip(actual.as_chunks::<4>().0, expected.as_chunks::<4>().0);
    for (i, (a, b)) in pairs.enumerate() {
        if b[3] == 0 {
            assert_eq!(a[3], 0, "pixel {i} should be transparent");
        } else {
            assert_eq!(a, b, "pixel {i}");
        }
    }
}

#[test]
fn full_palette_and_dictionary_resets() {
    // High entropy forces dictionary clears and many 255-byte sub-blocks.
    let (w, h) = (317, 233);
    let mut seed = 123u32;
    let mut rgba = Vec::new();
    for i in 0..u32::from(w) * u32::from(h) {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let x = if i < 256 { i as u8 } else { (seed >> 24) as u8 };
        rgba.extend_from_slice(&[x, x, x, 255]);
    }
    let bytes = encode_still(w, h, &rgba, EncodeOptions::default()).unwrap();
    let decoded = decode_still(&bytes, Limits::default()).unwrap();
    assert_eq!((decoded.width, decoded.height), (w, h));
    same_pixels(&decoded.rgba, &rgba);
}

#[test]
fn moving_subject_and_variable_frame_delays() {
    let frames = [
        [255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0],
        [0, 0, 0, 0, 0, 255, 0, 255, 0, 0, 0, 0],
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255],
        [0; 12],
    ];
    let delays = [0, 8, 12, u16::MAX];
    for loops in [
        LoopCount::Unspecified,
        LoopCount::Infinite,
        LoopCount::Finite(NonZeroU16::new(1).unwrap()),
        LoopCount::Finite(NonZeroU16::MAX),
    ] {
        let mut writer = Encoder::new(Vec::new(), 3, 1, loops, EncodeOptions::default()).unwrap();
        let mut size = writer.output_bytes();
        for (frame, delay) in frames.iter().zip(delays) {
            writer.write_frame(frame, delay).unwrap();
            assert!(writer.output_bytes() > size);
            size = writer.output_bytes();
        }
        let file = writer.finish().unwrap();
        assert_eq!(file.len(), size as usize + 1);
        let one = Limits {
            max_frames: 1,
            ..Limits::default()
        };
        assert_eq!(
            decode_still(&file, one).unwrap_err().kind(),
            ErrorKind::AnimatedInput
        );
        assert_eq!(
            Decoder::new(&file, one).err().unwrap().kind(),
            ErrorKind::LimitExceeded
        );
        let mut reader = Decoder::new(&file, Limits::default()).unwrap();
        let info = reader.info();
        assert_eq!(info.loop_count, loops);
        assert_eq!(info.frame_count, 4);
        assert_eq!(info.duration_cs, 65555);
        assert_eq!(info.zero_delay_frames, 1);
        for (expected, delay) in frames.iter().zip(delays) {
            let frame = reader.next_frame().unwrap().unwrap();
            assert_eq!(frame.delay_cs, delay);
            same_pixels(frame.rgba, expected);
        }
        assert!(reader.next_frame().unwrap().is_none());
        assert!(reader.next_frame().unwrap().is_none());
        assert_eq!(reader.info(), info);
    }
}

#[test]
fn color_reduction_is_repeatable_and_respects_transparency() {
    let mut image = Vec::new();
    for y in 0u8..37 {
        for x in 0u8..63 {
            image.extend_from_slice(&[x * 4, y * 7, x ^ y, if x == y { 127 } else { 128 }]);
        }
    }
    for dither in [Dither::None, Dither::FloydSteinberg] {
        let options = EncodeOptions {
            dither,
            ..EncodeOptions::default()
        };
        let first = encode_still(63, 37, &image, options).unwrap();
        assert_eq!(first, encode_still(63, 37, &image, options).unwrap());
        let decoded = decode_still(&first, Limits::default()).unwrap();
        let mut error = 0u64;
        for (a, b) in std::iter::zip(decoded.rgba.as_chunks::<4>().0, image.as_chunks::<4>().0) {
            if b[3] == 127 {
                assert_eq!(a[3], 0);
            } else {
                assert_eq!(a[3], 255);
                for i in 0..3 {
                    error += u64::from(a[i].abs_diff(b[i]));
                }
            }
        }
        // A loose bound catches broken mappings without freezing a palette.
        assert!(error < 63 * 37 * 3 * 16, "total absolute error {error}");
    }
}

#[test]
fn malformed_prefixes_and_mutations_terminate_within_limits() {
    let limits = Limits {
        max_pixels: 128,
        max_frames: 8,
        max_working_bytes: 1 << 20,
        ..Limits::default()
    };
    let try_input = |input: &[u8]| {
        let _ = decode_still(input, limits);
        let Ok(mut reader) = Decoder::new(input, limits) else {
            return;
        };
        let info = reader.info();
        assert!(info.frame_count <= limits.max_frames);
        for _ in 0..info.frame_count {
            match reader.next_frame() {
                Ok(Some(frame)) => assert_eq!(
                    frame.rgba.len(),
                    usize::from(info.width) * usize::from(info.height) * 4
                ),
                Ok(None) => panic!("premature frame boundary"),
                Err(_) => {
                    assert_eq!(
                        reader.next_frame().unwrap_err().kind(),
                        ErrorKind::InvalidState
                    );
                    return;
                }
            }
        }
        assert!(reader.next_frame().unwrap().is_none());
    };
    let gif = include_bytes!("fixtures/rectangle.gif");
    for i in 0..gif.len() {
        try_input(&gif[..i]);
        for bit in 0..8 {
            let mut altered = *gif;
            altered[i] ^= 1 << bit;
            try_input(&altered);
        }
    }
}
