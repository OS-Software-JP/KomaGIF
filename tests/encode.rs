use std::{
    error::Error as _,
    io::{self, Write},
};

use komagif::{
    Dither, EncodeOptions, Encoder, ErrorKind, Limits, LoopCount, decode_still, encode_still,
};

const PIXEL: [u8; 4] = [255, 0, 0, 255];

fn options(limits: Limits) -> EncodeOptions {
    EncodeOptions {
        limits,
        ..EncodeOptions::default()
    }
}

fn animation<W: Write>(writer: W, limits: Limits) -> Encoder<W> {
    Encoder::new(writer, 1, 1, LoopCount::Unspecified, options(limits)).unwrap()
}

#[test]
fn inclusive_output_limit_reserves_the_trailer() {
    let mut reference = animation(Vec::new(), Limits::default());
    reference.write_frame(&PIXEL, 4).unwrap();
    let file = reference.finish().unwrap();
    let mut limits = Limits {
        max_output_bytes: file.len() as u32,
        ..Limits::default()
    };
    let mut exact = animation(Vec::new(), limits);
    exact.write_frame(&PIXEL, 4).unwrap();
    assert_eq!(exact.output_bytes(), limits.max_output_bytes - 1);
    assert_eq!(exact.finish().unwrap(), file);

    limits.max_output_bytes -= 1;
    let mut too_small = animation(Vec::new(), limits);
    let header_len = too_small.output_bytes();
    assert_eq!(
        too_small.write_frame(&PIXEL, 4).unwrap_err().kind(),
        ErrorKind::LimitExceeded
    );
    assert_eq!(too_small.output_bytes(), header_len);
    assert_eq!(
        too_small.finish().unwrap_err().kind(),
        ErrorKind::InvalidState
    );
    limits.max_output_bytes = header_len;
    assert_eq!(
        Encoder::new(Vec::new(), 1, 1, LoopCount::Unspecified, options(limits))
            .unwrap_err()
            .kind(),
        ErrorKind::LimitExceeded
    );

    let still = encode_still(1, 1, &PIXEL, EncodeOptions::default()).unwrap();
    limits.max_output_bytes = still.len() as u32;
    assert_eq!(encode_still(1, 1, &PIXEL, options(limits)).unwrap(), still);
    limits.max_output_bytes -= 1;
    assert_eq!(
        encode_still(1, 1, &PIXEL, options(limits))
            .unwrap_err()
            .kind(),
        ErrorKind::LimitExceeded
    );
}

#[test]
fn validation_order_and_poisoning() {
    for (w, h, expected) in [
        (0, 1, ErrorKind::InvalidArgument),
        (u16::MAX, u16::MAX, ErrorKind::LimitExceeded),
        (1, 1, ErrorKind::InvalidArgument),
    ] {
        assert_eq!(
            encode_still(w, h, &[], EncodeOptions::default())
                .unwrap_err()
                .kind(),
            expected
        );
    }
    let mut enc = animation(Vec::new(), Limits::default());
    assert_eq!(
        enc.write_frame(&[], 0).unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        enc.write_frame(&PIXEL, 0).unwrap_err().kind(),
        ErrorKind::InvalidState
    );
    assert_eq!(enc.finish().unwrap_err().kind(), ErrorKind::InvalidState);

    let mut enc = animation(
        Vec::new(),
        Limits {
            max_frames: 1,
            ..Limits::default()
        },
    );
    enc.write_frame(&PIXEL, 0).unwrap();
    let bytes = enc.output_bytes();
    assert_eq!(
        enc.write_frame(&[], 0).unwrap_err().kind(),
        ErrorKind::LimitExceeded
    );
    assert_eq!(enc.output_bytes(), bytes);
    assert_eq!(
        enc.write_frame(&[], 0).unwrap_err().kind(),
        ErrorKind::InvalidState
    );
}

#[test]
fn working_budget_depends_on_palette_and_dither() {
    let pixels = (0..=u8::MAX)
        .flat_map(|c| [c, 0, 0, 255])
        .chain([0, 1, 0, 255])
        .collect::<Vec<_>>();
    let mut opts = options(Limits {
        max_working_bytes: 64 * 1024,
        ..Limits::default()
    });
    // One more color triggers the histogram. The exact path only needs the
    // small palette and LZW dictionary, even with dithering enabled.
    encode_still(256, 1, &pixels[..256 * 4], opts).unwrap();
    assert_eq!(
        encode_still(257, 1, &pixels, opts).unwrap_err().kind(),
        ErrorKind::LimitExceeded
    );

    let line: Vec<_> = pixels
        .iter()
        .copied()
        .cycle()
        .take(4 * u16::MAX as usize)
        .collect();
    opts.limits.max_working_bytes = 1_200_000;
    assert_eq!(
        encode_still(u16::MAX, 1, &line, opts).unwrap_err().kind(),
        ErrorKind::LimitExceeded
    );
    opts.dither = Dither::None;
    encode_still(u16::MAX, 1, &line, opts).unwrap();
}

#[test]
fn all_minimum_code_sizes_and_close_rgb_values() {
    for bits in 2..=8 {
        let mut seed = 91u32;
        let mut image = Vec::new();
        let mask = (1 << bits) - 1;
        for i in 0..64 * 511 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let v = if i <= mask {
                i as u8
            } else {
                (seed >> 24) as u8 & mask as u8
            };
            image.extend_from_slice(&[v, v, v, 255]);
        }
        let bytes = encode_still(511, 64, &image, EncodeOptions::default()).unwrap();
        assert_eq!(bytes[10] & 7, bits - 1);
        let image_start = 13 + (3 << bits);
        assert_eq!(bytes[image_start + 8 + 10], bits);
        let restored = decode_still(&bytes, Limits::default()).unwrap();
        assert_eq!(restored.rgba, image);
    }
}

#[derive(Debug)]
struct ShortWriter {
    bytes: Vec<u8>,
    stop: usize,
    interrupted: bool,
    flushes: usize,
    fail_flush: bool,
}

impl ShortWriter {
    fn new(stop: usize) -> Self {
        Self {
            bytes: Vec::new(),
            stop,
            interrupted: false,
            flushes: 0,
            fail_flush: false,
        }
    }
}

impl Write for ShortWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !self.interrupted {
            self.interrupted = true;
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = (self.stop - self.bytes.len()).min(2).min(bytes.len());
        self.bytes.extend_from_slice(&bytes[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flushes += 1;
        if self.fail_flush {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(())
    }
}

fn io_kind(error: &komagif::Error) -> io::ErrorKind {
    assert_eq!(error.kind(), ErrorKind::Io);
    error
        .source()
        .unwrap()
        .downcast_ref::<io::Error>()
        .unwrap()
        .kind()
}

#[test]
fn short_writes_retries_and_flush() {
    let mut writer = ShortWriter::new(usize::MAX);
    writer.bytes.extend_from_slice(b"prefix");
    let mut enc = animation(writer, Limits::default());
    enc.write_frame(&PIXEL, 3).unwrap();
    let bytes = enc.output_bytes();
    let writer = enc.finish().unwrap();
    assert_eq!(writer.flushes, 1);
    assert_eq!(writer.bytes.len(), 6 + bytes as usize + 1);
    assert!(writer.bytes.starts_with(b"prefixGIF89a"));
    assert_eq!(writer.bytes.last(), Some(&0x3b));

    let mut writer = ShortWriter::new(usize::MAX);
    writer.fail_flush = true;
    let mut enc = animation(&mut writer, Limits::default());
    enc.write_frame(&PIXEL, 3).unwrap();
    assert_eq!(
        io_kind(&enc.finish().unwrap_err()),
        io::ErrorKind::BrokenPipe
    );
    assert_eq!(writer.flushes, 1);
}

#[test]
fn failed_trailer_never_flushes_or_panics() {
    #[derive(Debug)]
    struct TrailerWriter(usize);

    impl Write for TrailerWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Ok(if bytes == [0x3b] { self.0 } else { bytes.len() })
        }

        fn flush(&mut self) -> io::Result<()> {
            panic!("must not flush an incomplete GIF")
        }
    }

    // Even a broken writer that over-reports progress must produce an I/O error.
    for (reported, kind) in [
        (0, io::ErrorKind::WriteZero),
        (2, io::ErrorKind::InvalidData),
    ] {
        let mut enc = animation(TrailerWriter(reported), Limits::default());
        enc.write_frame(&PIXEL, 3).unwrap();
        assert_eq!(io_kind(&enc.finish().unwrap_err()), kind);
    }
}

#[test]
fn partial_frame_keeps_last_committed_size_and_aborts() {
    let mut reference = animation(Vec::new(), Limits::default());
    reference.write_frame(&PIXEL, 0).unwrap();
    let committed = reference.output_bytes();
    let mut writer = ShortWriter::new(committed as usize + 3);
    let mut enc = animation(&mut writer, Limits::default());
    enc.write_frame(&PIXEL, 0).unwrap();
    let error = enc.write_frame(&PIXEL, 0).unwrap_err();
    assert_eq!(io_kind(&error), io::ErrorKind::WriteZero);
    assert_eq!(enc.output_bytes(), committed);
    assert_eq!(
        enc.write_frame(&PIXEL, 0).unwrap_err().kind(),
        ErrorKind::InvalidState
    );
    assert_eq!(enc.finish().unwrap_err().kind(), ErrorKind::InvalidState);
    assert_eq!(writer.bytes.len(), committed as usize + 3);
    assert_eq!(writer.flushes, 0);
}

#[test]
fn drop_or_empty_finish_does_not_write_a_trailer() {
    let mut writer = ShortWriter::new(usize::MAX);
    let empty = animation(&mut writer, Limits::default());
    let header = empty.output_bytes() as usize;
    assert_eq!(empty.finish().unwrap_err().kind(), ErrorKind::InvalidState);
    assert_eq!(writer.bytes.len(), header);
    let written = {
        let mut enc = animation(&mut writer, Limits::default());
        enc.write_frame(&PIXEL, 0).unwrap();
        enc.output_bytes() as usize
    };
    assert_eq!(writer.bytes.len(), header + written);
    assert_eq!(writer.flushes, 0);
}
