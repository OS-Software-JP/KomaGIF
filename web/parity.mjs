// Binary stdin/stdout runner for tests/web_parity.rs.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { buffer } from "node:stream/consumers";
import { createKomaGif } from "../target/web/index.js";

const width = Number(process.argv[2]);
const height = Number(process.argv[3]);
const dither = process.argv[4];
const pixels = await buffer(process.stdin);
const size = width * height * 4;
assert.equal(pixels.length, 2 * size);
const codec = await createKomaGif(await readFile(new URL("../target/web/komagif.wasm", import.meta.url)));
const encoder = codec.encoder(width, height, { dither, loopCount: 0 });
encoder.writeFrame(pixels.subarray(0, size), 0);
encoder.writeFrame(pixels.subarray(size), 120);
const file = encoder.finish();

const decoder = codec.decoder(file);
assert.deepEqual(decoder.info, {
  width, height, frameCount: 2, durationMs: 120, zeroDelayFrames: 1, loopCount: 0,
});
for (const delay of [0, 120]) {
  const frame = decoder.nextFrame();
  assert.equal(frame.delayMs, delay);
  process.stdout.write(new Uint8Array(frame.rgba.buffer, frame.rgba.byteOffset, size));
}
assert.equal(decoder.nextFrame(), null);
decoder.close();
process.stdout.write(file);
