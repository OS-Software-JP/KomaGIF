//! Decoder conformance cases that don't rely on KomaGIF's encoder.

use komagif::{Decoder, ErrorKind, Limits, LoopCount, decode_still};
use std::num::NonZeroU16;

const STILL: &[u8] = include_bytes!("fixtures/partial.gif");
const RESTORE: &[u8] = include_bytes!("fixtures/restore.gif");
const RECTANGLE: &[u8] = include_bytes!("fixtures/rectangle.gif");
const DIFFERENT_INDICES: &[u8] = include_bytes!("fixtures/transparency.gif");

const CLEAR: [u8; 4] = [0; 4];
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn frame(decoder: &mut Decoder<'_>, pixels: &[[u8; 4]], delay: u16) {
    let frame = decoder.next_frame().unwrap().unwrap();
    assert_eq!(frame.delay_cs, delay);
    assert_eq!(frame.rgba, pixels.as_flattened());
}

#[test]
fn transparent_initial_canvas_and_disposal_2_only_affect_the_image_rectangle() {
    let limits = Limits::default();
    let partial = decode_still(STILL, limits).unwrap();
    assert_eq!(partial.rgba, [GREEN, CLEAR].concat());
    let different = decode_still(DIFFERENT_INDICES, limits).unwrap();
    assert_eq!(different.rgba, [RED, CLEAR].concat());

    let mut decoder = Decoder::new(RESTORE, limits).unwrap();
    frame(&mut decoder, &[GREEN, GREEN], 10);
    frame(&mut decoder, &[BLUE, CLEAR], 10);
    let mut decoder = Decoder::new(RECTANGLE, limits).unwrap();
    frame(&mut decoder, &[GREEN, GREEN, GREEN], 10);
    frame(&mut decoder, &[GREEN, BLUE, GREEN], 10);
    frame(&mut decoder, &[BLUE, CLEAR, GREEN], 10);
}

#[test]
fn restore_previous_and_reserved_disposal() {
    let second_control = RECTANGLE
        .windows(4)
        .position(|b| b == [0x21, 0xf9, 4, 8])
        .unwrap();
    for method in [0, 1, 3, 4, 5, 6, 7] {
        let mut data = RECTANGLE.to_vec();
        data[second_control + 3] = method << 2;
        let mut decoder = Decoder::new(&data, Limits::default()).unwrap();
        frame(&mut decoder, &[GREEN, GREEN, GREEN], 10);
        frame(&mut decoder, &[GREEN, BLUE, GREEN], 10);
        let middle = if method == 3 { GREEN } else { BLUE };
        frame(&mut decoder, &[BLUE, middle, GREEN], 10);
    }
}

#[test]
fn still_detection_takes_priority_at_the_second_complete_descriptor() {
    let limits = Limits {
        max_frames: 1,
        ..Limits::default()
    };
    let second = RESTORE.iter().rposition(|&b| b == 0x2c).unwrap();
    for len in [
        second + 10,
        RESTORE.len() - 2,
        RESTORE.len() - 1,
        RESTORE.len(),
    ] {
        let err = decode_still(&RESTORE[..len], limits).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AnimatedInput);
        assert_eq!(err.offset(), Some(second));
    }
    let err = decode_still(&RESTORE[..second + 9], limits).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
    assert_eq!(err.offset(), Some(second + 9));
    assert_eq!(
        Decoder::new(RESTORE, limits).unwrap_err().kind(),
        ErrorKind::LimitExceeded
    );
}

#[test]
fn trailer_is_optional_but_data_block_terminator_is_required() {
    let limits = Limits::default();
    let len = RESTORE.len();
    let mut decoder = Decoder::new(&RESTORE[..len - 1], limits).unwrap();
    assert_eq!(decoder.info().duration_cs, 20);
    frame(&mut decoder, &[GREEN, GREEN], 10);
    frame(&mut decoder, &[BLUE, CLEAR], 10);
    assert!(decoder.next_frame().unwrap().is_none());
    assert!(decoder.next_frame().unwrap().is_none());
    for cut in 2..=5 {
        let err = Decoder::new(&RESTORE[..len - cut], limits).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
        assert_eq!(err.offset(), Some(len - cut));
    }
}

#[test]
fn pending_controls_and_loop_extensions_are_scoped_and_counted_once() {
    // Replace the first GCE, then insert comment and unknown extension blocks.
    let mut data = Vec::from(&RESTORE[..33]);
    data.extend_from_slice(b"\x21\xf9\x04\x04\x08\x00\x00\x00");
    data.extend_from_slice(b"\x21\xfe\x03\x2c\x00\x3b\x00\x21\x88\x01\x00\x00");
    data.extend_from_slice(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\x00\x00\x00");
    let second = RESTORE.iter().rposition(|&b| b == 0x2c).unwrap();
    data.extend_from_slice(&RESTORE[33..second]);
    // Plain text consumes the second GCE.
    data.extend_from_slice(b"\x21\x01\x0c");
    data.extend_from_slice(&[0; 12]);
    data.extend_from_slice(b"\x02Hi\x00");
    data.extend_from_slice(&RESTORE[second..RESTORE.len() - 1]);
    // A late, split loop extension wins. A dangling GCE adds no duration.
    data.extend_from_slice(b"\x21\xff\x0bANIMEXTS1.0\x01\x01\x02\x34\x12\x00");
    data.extend_from_slice(b"\x21\xf9\x04\x00\xff\xff\x00\x00\x3b");
    let mut decoder = Decoder::new(&data, Limits::default()).unwrap();
    let info = decoder.info();
    assert_eq!(info.frame_count, 2);
    assert_eq!(info.duration_cs, 8);
    assert_eq!(info.zero_delay_frames, 1);
    assert_eq!(
        info.loop_count,
        LoopCount::Finite(NonZeroU16::new(0x1234).unwrap())
    );
    frame(&mut decoder, &[GREEN, GREEN], 8);
    frame(&mut decoder, &[BLUE, GREEN], 0);
    assert!(decoder.next_frame().unwrap().is_none());
    assert_eq!(decoder.info(), info);
}

#[test]
fn extended_control_preserves_fields_and_requires_the_terminator() {
    let mut data = RESTORE.to_vec();
    let size = data.windows(2).position(|b| b == [0x21, 0xf9]).unwrap() + 2;
    data[size] = 5;
    let terminator = size + 6;
    data.insert(terminator - 1, 0x3b);
    let mut d = Decoder::new(&data, Limits::default()).unwrap();
    assert_eq!(d.info().duration_cs, 20);
    frame(&mut d, &[GREEN, GREEN], 10);
    frame(&mut d, &[BLUE, CLEAR], 10);

    for end in [terminator - 1, terminator] {
        let err = Decoder::new(&data[..end], Limits::default()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
        assert_eq!(err.offset(), Some(end));
    }
    data[terminator] = 1;
    let err = Decoder::new(&data, Limits::default()).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    assert_eq!(err.offset(), Some(terminator));
    data[size] = 3;
    let err = Decoder::new(&data, Limits::default()).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    assert_eq!(err.offset(), Some(size));
}

#[test]
fn fixed_extension_headers_are_distinct_from_data_terminators() {
    let prefix = &STILL[..STILL.len() - 1];
    for (label, len) in [(0xff, 11u8), (0x01, 12)] {
        for wrong in [0, len - 1, len + 1] {
            let data = [prefix, &[0x21, label, wrong]].concat();
            let err = Decoder::new(&data, Limits::default()).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert_eq!(err.offset(), Some(prefix.len() + 2));
        }
        // Truncate a correctly sized header, its payload or its terminator.
        let mut data = [prefix, &[0x21, label, len]].concat();
        let start = data.len();
        data.resize(start + usize::from(len), 0);
        // A loop-shaped record in an unknown application has no effect.
        data.extend_from_slice(&[3, 1, 0, 0x3b, 0]);
        for end in start - 1..data.len() {
            let err = Decoder::new(&data[..end], Limits::default()).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
            assert_eq!(err.offset(), Some(end));
        }
        let d = Decoder::new(&data, Limits::default()).unwrap();
        assert_eq!(d.info().frame_count, 1);
        assert_eq!(d.info().loop_count, LoopCount::Unspecified);
    }

    // An empty plain-text header must not silently consume transparency.
    let image = DIFFERENT_INDICES.iter().position(|&b| b == 0x2c).unwrap();
    let mut data = DIFFERENT_INDICES.to_vec();
    data.splice(image..image, [0x21, 0x01, 0]);
    let err = decode_still(&data, Limits::default()).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    assert_eq!(err.offset(), Some(image + 2));
}

#[test]
fn loop_records_respect_sub_block_boundaries_and_split_compatibility() {
    let expected = LoopCount::Finite(NonZeroU16::new(3).unwrap());
    for name in [b"NETSCAPE2.0", b"ANIMEXTS1.0"] {
        for (blocks, count) in [
            // Buffering information precedes a loop record.
            (&[5, 2, 0, 16, 0, 0, 3, 1, 3, 0][..], expected),
            // Last valid record wins, including when followed by a malformed one.
            (&[3, 1, 0, 0, 3, 1, 3, 0, 4, 1, 42, 0, 0], expected),
            (&[3, 1, 3, 0, 3, 1, 0, 0], LoopCount::Infinite),
            (&[1, 1, 1, 3, 1, 0], expected),
            (&[2, 1, 3, 1, 0], expected),
            (&[5, 1, 2, 0, 255, 255], LoopCount::Unspecified),
            (&[1, 1, 2, 3, 0, 1, 42], LoopCount::Unspecified),
            (&[2, 1, 3], LoopCount::Unspecified),
        ] {
            let mut data = STILL[..STILL.len() - 1].to_vec();
            data.extend_from_slice(b"\x21\xff\x0b");
            data.extend_from_slice(name);
            data.extend_from_slice(blocks);
            data.extend_from_slice(&[0, 0x3b]);
            let d = Decoder::new(&data, Limits::default()).unwrap();
            assert_eq!(d.info().loop_count, count, "{blocks:?}");
        }
    }
}

#[test]
fn interlaced_local_palette_gif87a_clips_after_row_reordering() {
    let mut data = b"GIF87a\x01\0\x09\0\x80\0\0".to_vec();
    data.extend_from_slice(&[255; 6]); // global table overridden by local colors
    data.extend_from_slice(b"\x2c\0\0\x01\0\x01\0\x08\0\xc2");
    for red in 0..8 {
        data.extend_from_slice(&[red, 0, 0]);
    }
    // Four-bit codes with a clear before each literal. Rows 0,4,2,6,1,3,5,7.
    data.extend_from_slice(&[
        3, 3, 0x08, 0x48, 0x28, 6, 0x68, 0x18, 0x38, 0x58, 0x78, 9, 0, 0x3b,
    ]);
    for height in [9, 5, 1] {
        data[8] = height;
        let image = decode_still(&data, Limits::default()).unwrap();
        let mut expected = CLEAR.to_vec();
        for red in 0..height - 1 {
            expected.extend_from_slice(&[red, 0, 0, 255]);
        }
        assert_eq!(image.rgba, expected);
    }
}

#[test]
fn off_screen_images_keep_timing_and_use_unclipped_pixel_limits() {
    let mut input = RESTORE.to_vec();
    let first = input.iter().position(|&b| b == 0x2c).unwrap();
    input[6] = 1; // screen narrower than first image
    input[first + 1..first + 3].copy_from_slice(&u16::MAX.to_le_bytes());
    let mut decoder = Decoder::new(&input, Limits::default()).unwrap();
    frame(&mut decoder, &[CLEAR], 10);
    frame(&mut decoder, &[BLUE], 10);
    let limits = Limits {
        max_pixels: 1,
        ..Limits::default()
    };
    let err = Decoder::new(&input, limits).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::LimitExceeded);
    assert_eq!(err.offset(), Some(first + 5));
}

#[test]
fn transparent_color_needs_no_palette_and_missing_opaque_reference_fails_lazily() {
    let mut data = b"GIF89a\x01\0\x01\0\0\0\0".to_vec();
    data.extend_from_slice(b"\x21\xf9\x04\x01\0\0\x03\0");
    data.extend_from_slice(b"\x2c\0\0\0\0\x01\0\x01\0\0");
    // No end code, just a clear and index 3.
    data.extend_from_slice(&[2, 1, 0x1c, 0, 0x3b]);
    let image = decode_still(&data, Limits::default()).unwrap();
    assert_eq!(image.rgba, CLEAR);
    data[16] = 0;
    let mut decoder = Decoder::new(&data, Limits::default()).unwrap();
    assert_eq!(
        decoder.next_frame().unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(
        decoder.next_frame().unwrap_err().kind(),
        ErrorKind::InvalidState
    );
}

#[test]
fn invalid_dictionary_reference_and_early_end_fail_only_on_the_bad_frame() {
    let mut data = RESTORE.to_vec();
    let offset = data.len() - 4;
    for corrupt in [0x3c, 0x34, 0x2c] {
        // clear followed by 7, 6, or early end
        data[offset] = corrupt;
        let mut decoder = Decoder::new(&data, Limits::default()).unwrap();
        frame(&mut decoder, &[GREEN, GREEN], 10);
        let err = decoder.next_frame().unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert_eq!(err.offset(), Some(offset));
        assert_eq!(
            decoder.next_frame().unwrap_err().kind(),
            ErrorKind::InvalidState
        );
        assert_eq!(decoder.info().frame_count, 2);
    }
}

#[test]
fn excess_pixels_and_unread_sub_blocks_do_not_desynchronize_the_next_image() {
    let mut input = RESTORE.to_vec();
    let first = input.iter().position(|&b| b == 0x2c).unwrap();
    input[first + 5] = 1;
    let terminator = first + 14;
    assert_eq!(input[terminator], 0);
    input.splice(terminator..terminator, [3, 0, 0x2c, 0x3b]);
    let mut decoder = Decoder::new(&input, Limits::default()).unwrap();
    frame(&mut decoder, &[GREEN, CLEAR], 10);
    frame(&mut decoder, &[BLUE, CLEAR], 10);
}

#[test]
fn reads_of_complete_and_malformed_empty_streams_are_distinct() {
    for (bytes, kind) in [
        (&b"GIF89a\x01\0\x01\0\0\0\0\x3b"[..], ErrorKind::InvalidData),
        (b"GIF89a\x01\0\x01\0\0\0\0", ErrorKind::UnexpectedEof),
        (b"GIF89a\0\0\x01\0\0\0\0\x3b", ErrorKind::InvalidData),
        (
            b"GIF89a\x01\0\x01\0\0\0\0\x21\xf9\x03",
            ErrorKind::InvalidData,
        ),
    ] {
        assert_eq!(
            Decoder::new(bytes, Limits::default()).unwrap_err().kind(),
            kind
        );
    }
}
