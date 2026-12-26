# KomaGIF

[日本語](https://github.com/OS-Software-JP/KomaGIF/blob/main/README.ja.md)

KomaGIF is a zero-dependency GIF encoder and decoder for Rust and WebAssembly. It reads GIF87a and GIF89a files and writes GIF89a. Native apps and JavaScript share the same Rust codec.

- Open a still image for editing without accidentally discarding an animation.
- Decode partial updates into full RGBA frames, one at a time.
- Encode transparent animations with per-frame delays, loop settings and configurable memory limits.

## Install

| Environment | Run in your project | Package and API |
| --- | --- | --- |
| Rust 1.88 or later | `cargo add komagif` | [crates.io](https://crates.io/crates/komagif) · [docs.rs](https://docs.rs/komagif/latest/komagif/) |
| JavaScript / TypeScript | `npm install komagif` | [npm](https://www.npmjs.com/package/komagif) · [TypeScript declarations](https://github.com/OS-Software-JP/KomaGIF/blob/main/docs/komagif.d.ts) |

The npm package includes the ES module, TypeScript declarations and a prebuilt WebAssembly binary. You can use it without installing Rust.

## Rust

Save either example as `src/main.rs` in a binary crate, then run `cargo run`.

### Still image

Encode a red pixel next to a transparent one, then check both after decoding.

```rust
use komagif::{EncodeOptions, Limits, decode_still, encode_still};

fn main() -> komagif::Result<()> {
    let pixels = [255, 0, 0, 255, 0, 0, 0, 0];
    let gif = encode_still(2, 1, &pixels, EncodeOptions::default())?;
    let image = decode_still(&gif, Limits::default())?;
    assert_eq!(&image.rgba[..4], &pixels[..4]);
    assert_eq!(image.rgba[7], 0);
    Ok(())
}
```

`decode_still` returns `AnimatedInput` if it detects a second image. Use `Decoder::next_frame` to extract the first frame or process an animation.

### Animation

Move the red pixel from left to right, then repeat. Rust delays are in hundredths of a second, so the first frame lasts 80 ms and the second lasts 120 ms.

```rust
use komagif::{Decoder, EncodeOptions, Encoder, Limits, LoopCount};

fn main() -> komagif::Result<()> {
    let mut writer = Encoder::new(Vec::new(), 2, 1, LoopCount::Infinite, EncodeOptions::default())?;
    writer.write_frame(&[255, 0, 0, 255, 0, 0, 0, 0], 8)?;
    writer.write_frame(&[0, 0, 0, 0, 255, 0, 0, 255], 12)?;
    let gif = writer.finish()?;

    let mut reader = Decoder::new(&gif, Limits::default())?;
    assert_eq!(reader.info().duration_cs, 20);
    while let Some(frame) = reader.next_frame()? {
        println!("{} ms", u32::from(frame.delay_cs) * 10);
    }
    Ok(())
}
```

Replace `Vec::new()` with a file or another `std::io::Write` target to stream compressed bytes directly. Always call `finish()` to write the trailer and flush the output.

## JavaScript and TypeScript

Initialize the codec once with the bundled `komagif.wasm` and reuse it for multiple images. Browser apps need no Node.js runtime or third-party packages.

### Node.js

Save this as `example.mjs` and run `node example.mjs` with Node.js 24. The package exports the binary at `komagif/komagif.wasm`.

```js
import { readFile } from "node:fs/promises";
import { createKomaGif } from "komagif";

const url = new URL(import.meta.resolve("komagif/komagif.wasm"));
const codec = await createKomaGif(await readFile(url));
const pixels = new Uint8Array([255, 0, 0, 255, 0, 0, 0, 0]);
const gif = codec.encodeStill(2, 1, pixels);
const image = codec.decodeStill(gif);
console.log(image.width, image.height, image.rgba[7]); // 2 1 0
```

To encode the same two-frame animation as the Rust example, append this code. JavaScript uses milliseconds. A loop count of `0` means infinite playback.

```js
const encoder = codec.encoder(2, 1, { loopCount: 0 });
try {
  encoder.writeFrame(pixels, 80);
  encoder.writeFrame(new Uint8Array([0, 0, 0, 0, 255, 0, 0, 255]), 120);
  const animation = encoder.finish(); // Uint8Array
  console.log(animation.byteLength);
} finally {
  encoder.close();
}
```

### Browser worker

Copy `index.js` and `komagif.wasm` from `node_modules/komagif/` and serve them alongside this module worker, `worker.js`. The worker registers its message handler immediately. It initializes WebAssembly on the first request and shares the result. If loading fails, the next request retries.

```js
import { createKomaGif } from "./index.js";

let codecPromise;

async function loadCodec() {
  const response = await fetch(new URL("./komagif.wasm", import.meta.url));
  if (!response.ok) throw new Error(`WASM fetch failed (HTTP ${response.status})`);
  return createKomaGif(await response.arrayBuffer());
}

function getCodec() {
  codecPromise ??= loadCodec().catch((error) => {
    codecPromise = undefined;
    throw error;
  });
  return codecPromise;
}

self.onmessage = async ({ data: bytes }) => {
  try {
    const codec = await getCodec();
    const decoder = codec.decoder(bytes);
    try {
      self.postMessage({ info: decoder.info });
      for (;;) {
        const frame = decoder.nextFrame();
        if (frame === null) break;
        self.postMessage({ frame }, [frame.rgba.buffer]);
      }
      self.postMessage({ done: true });
    } finally {
      decoder.close();
    }
  } catch (error) {
    self.postMessage({ error: String(error) });
  }
};
```

Run this in a page module next to `worker.js`, with `sample.gif` next to the page. The worker accepts a `Uint8Array` and sends image metadata (`data.info`), each frame (`data.frame.rgba` and `data.frame.delayMs`), then a completion message (`data.done`). This page stops the worker after one request. For large animations, process frames inside the worker to avoid queuing full canvases on the main thread.

```js
const response = await fetch("./sample.gif");
if (!response.ok) throw new Error(`GIF fetch failed (HTTP ${response.status})`);
const bytes = new Uint8Array(await response.arrayBuffer());
const worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
worker.onmessage = ({ data }) => {
  console.log(data);
  if (data.done || data.error) worker.terminate();
};
worker.postMessage(bytes, [bytes.buffer]);
```

## Pixels, timing and memory

- Pixels are tightly packed RGBA8 with straight alpha, in rows starting at the top left. Each decoded animation frame is a complete composited canvas. Rust lends a slice and JavaScript returns a transferable copy.
- Rust measures delays in units of 10 ms. JavaScript uses milliseconds. Both preserve zero delays so your player can choose how to handle them.
- Supply the complete compressed GIF. The decoder expands one frame at a time. The WebAssembly encoder retains compressed output until `finish()`, then copies it to JavaScript.
- In JavaScript, call `close()` in a `finally` block for every decoder and encoder you open. Dropping the JavaScript reference alone can leave buffers allocated inside WebAssembly, especially when you stop after the first frame.
- Encoding can run out of memory even below `maxOutputBytes` (256 MiB by default). Monitor `outputBytes` on large jobs. See [Web output and memory](https://github.com/OS-Software-JP/KomaGIF/blob/main/docs/api.md#web-版の出力とメモリ).
- The initial canvas is transparent. Disposal method 2 clears the previous frame's rectangle to transparent. The animation encoder writes full canvases and reserves one palette entry for transparency, leaving up to 255 opaque colors per frame. Opaque still images can use all 256 colors.

## Development

To build the web package from source, use Rust 1.88 or later and Node.js 24. Run these commands in the KomaGIF repository root. You only need to add the Rust target once.

```sh
rustup target add wasm32-unknown-unknown
node web/build.mjs
```

The build enables the `wasm-api` feature and writes `index.js`, `index.d.ts`, `komagif.wasm` and `package.json` to `target/web/`. Some Node.js versions print an experimental warning for the built-in `stripTypeScriptTypes` function.

To try local changes in a project next to the KomaGIF checkout, run `cargo add --path ../KomaGIF` for Rust or `npm install ../KomaGIF/target/web` for JavaScript.

### Tests

After building the web package, run these checks from the KomaGIF repository root.

```sh
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo clippy --locked --target wasm32-unknown-unknown --features wasm-api -- -D warnings
node --test web/index.test.mjs
```

The web tests check the exports with and without `wasm-api`. They also compare native and WebAssembly output byte for byte, including encoded GIFs and decoded RGBA with dithering on and off. This comparison needs Node.js and a web build, so `cargo test` skips it by default.

- **Type checking** — Run `tsc -p web/tsconfig.json` with TypeScript 5.7 or later to check the implementation and declarations with `strict` and `exactOptionalPropertyTypes`. The regular build only strips type annotations.
- **Benchmark** — Run `node web/bench-quantize.mjs` after building. It measures dithered `encodeStill` on 1280 × 720 images with 2,040 colors spread over different RGB ranges. Each result is the median of five timed runs in milliseconds after warmup. Pass a second `.wasm` file with the same internal interface to verify identical GIF bytes and time both builds.

## Documentation in Japanese

- [Package checks and releases](https://github.com/OS-Software-JP/KomaGIF/blob/main/docs/release.md) explains how to inspect and test both packages locally.
- [Specification](https://github.com/OS-Software-JP/KomaGIF/blob/main/docs/spec.md) covers input compatibility, frame composition and test cases.
- [Public API](https://github.com/OS-Software-JP/KomaGIF/blob/main/docs/api.md) includes Rust and TypeScript examples, errors and resource limits.
- [Architecture](https://github.com/OS-Software-JP/KomaGIF/blob/main/docs/architecture.md) covers data flow, memory management and test coverage.
- [ZeroBG case study](https://github.com/OS-Software-JP/KomaGIF/blob/main/integration/zerobg/README.md) compares GIF output and peak memory for two decoding strategies in Chrome, including [background removal with InSPyReNet](https://github.com/OS-Software-JP/KomaGIF/blob/main/integration/zerobg/README.md#実モデルでの変換). Reproducing the measurements requires a separate ZeroBG development build and test assets.

## License

[MIT](https://github.com/OS-Software-JP/KomaGIF/blob/main/LICENSE)
