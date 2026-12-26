//! Cross-check the actual Web package without requiring Node for native tests.

use std::io::Write;
use std::process::{Command, Stdio};

use komagif::{Decoder, Dither, EncodeOptions, Encoder, Limits, LoopCount};

#[test]
#[ignore = "requires Node.js and the package built by node web/build.mjs"]
fn web_and_native_produce_identical_gif_and_rgba() {
    let (width, height) = (256u16, 32u16);
    let mut gray = Vec::new();
    let mut color = Vec::new();
    for y in 0..height as u8 {
        for x in 0..=255u8 {
            gray.extend_from_slice(&[x, x, x, 255]);
            color.extend_from_slice(&[
                x,
                y * 8,
                x.wrapping_mul(37) ^ y,
                if x == y { 127 } else { 128 },
            ]);
        }
    }
    for (dither, name) in [
        (Dither::None, "none"),
        (Dither::FloydSteinberg, "floyd-steinberg"),
    ] {
        let options = EncodeOptions {
            dither,
            ..EncodeOptions::default()
        };
        let mut encoder =
            Encoder::new(Vec::new(), width, height, LoopCount::Infinite, options).unwrap();
        encoder.write_frame(&gray, 0).unwrap();
        encoder.write_frame(&color, 12).unwrap();
        let file = encoder.finish().unwrap();

        let mut child = Command::new("node")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .arg("web/parity.mjs")
            .arg(width.to_string())
            .arg(height.to_string())
            .arg(name)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(&gray).unwrap();
        input.write_all(&color).unwrap();
        drop(input);
        let web = child.wait_with_output().unwrap();
        assert!(web.status.success(), "Web runner failed: {name}");

        // The runner returns two full canvases followed by the encoded GIF.
        let mut decoder = Decoder::new(&file, Limits::default()).unwrap();
        let mut bytes = web.stdout.as_slice();
        while let Some(frame) = decoder.next_frame().unwrap() {
            let (rgba, rest) = bytes.split_at(frame.rgba.len());
            assert!(rgba == frame.rgba, "decoded pixels differ: {name}");
            bytes = rest;
        }
        assert!(bytes == file, "encoded GIF differs: {name}");
    }
}
