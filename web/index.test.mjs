// Run node web/build.mjs first. Test the exact files used by a consumer.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import { createKomaGif, KomaGifError } from "../target/web/index.js";

const root = new URL("../", import.meta.url);
const wasm = await readFile(new URL("target/web/komagif.wasm", root));
const module = await WebAssembly.compile(wasm);
const fixture = (name) =>
  readFile(new URL("../tests/fixtures/" + name + ".gif", import.meta.url));
const red = [255, 0, 0, 255];
const green = [0, 255, 0, 255];
const clear = [0, 0, 0, 0];

function hasCode(code) {
  return (error) => error instanceof KomaGifError && error.code === code;
}

test("only wasm-api exposes the JS entry points, with no host imports", async () => {
  const target = "wasm32-unknown-unknown";
  // Keep the no-feature build separate from the distributable artifact.
  execFileSync("cargo", [
    "rustc", "--locked", "--lib", "--release", "--no-default-features",
    "--target", target, "--target-dir", "target/no-api", "--crate-type", "cdylib",
  ], { cwd: root });
  const path = new URL(`target/no-api/${target}/release/komagif.wasm`, root);
  const plain = await WebAssembly.compile(await readFile(path));
  const entries = (mod) => WebAssembly.Module.exports(mod)
    .map(({ name }) => name).filter((name) => name.startsWith("kg_")).sort();
  assert.deepEqual(WebAssembly.Module.imports(plain), []);
  assert.deepEqual(WebAssembly.Module.imports(module), []);
  assert.deepEqual(entries(plain), []);
  assert.deepEqual(entries(module), [
    "kg_abi", "kg_close", "kg_decode", "kg_encoder", "kg_finish",
    "kg_frame", "kg_input", "kg_next", "kg_write",
  ]);
});

test("native and Web encoders and decoders agree with and without dithering", () => {
  execFileSync("cargo", [
    "test", "--locked", "--test", "web_parity", "--", "--ignored",
  ], { cwd: root, stdio: "inherit" });
});

test("module, byte view and ArrayBuffer initialization validate inputs", async () => {
  const buffer = new Uint8Array(wasm.byteLength + 11);
  buffer.set(wasm, 5);
  const view = buffer.subarray(5, 5 + wasm.byteLength);
  const shared = new Uint8Array(new SharedArrayBuffer(wasm.byteLength));
  shared.set(wasm);
  for (const input of [module, view, view.slice().buffer, shared]) {
    const codec = await createKomaGif(input);
    const image = codec.decodeStill(await fixture("transparency"));
    assert.deepEqual([image.width, image.height], [2, 1]);
    assert.deepEqual([...image.rgba], [...red, ...clear]);
  }
  await assert.rejects(createKomaGif("not wasm"), hasCode("invalid_argument"));
  await assert.rejects(createKomaGif(new Uint8Array(5)), WebAssembly.CompileError);
});

test("WASM, GIF and RGBA inputs from another realm retain their types and offsets", async () => {
  // A separate context has its own constructors, just like a same-origin iframe.
  const foreign = runInNewContext(`({
    module: new WebAssembly.Module(wasm),
    buffer: Uint8Array.from(wasm).buffer,
    bytes: new Uint8Array([0, ...wasm, 0]).subarray(1, -1),
    gif: new Uint8Array([0, ...gif, 0]).subarray(1, -1),
    rgba: new Uint8ClampedArray([0, ...red, 0]).subarray(1, -1),
    wrong: Object.defineProperty(new Uint16Array(2), Symbol.toStringTag, { value: "Uint8Array" }),
  })`, { wasm, gif: await fixture("transparency"), red });
  for (const input of [foreign.module, foreign.buffer, foreign.bytes]) {
    const codec = await createKomaGif(input);
    assert.deepEqual([...codec.decodeStill(foreign.gif).rgba], [...red, ...clear]);
    const file = codec.encodeStill(1, 1, foreign.rgba);
    assert.deepEqual([...codec.decodeStill(file).rgba], red);
    assert.throws(() => codec.encodeStill(1, 1, foreign.wrong), hasCode("invalid_argument"));
  }
  await assert.rejects(createKomaGif(foreign.wrong), hasCode("invalid_argument"));
});

test("still images support offset and shared views, returning independent bytes", async () => {
  const codec = await createKomaGif(module);
  const input = new Uint8ClampedArray(new SharedArrayBuffer(10));
  input.set([9, 7, 6, 127, 5, 2, 1, 128], 1);
  const file = codec.encodeStill(2, 1, input.subarray(1, 9));
  input.fill(0);
  assert.equal(file.at(-1), 0x3b);
  const image = codec.decodeStill(file);
  assert.ok(image.rgba instanceof Uint8ClampedArray);
  assert.deepEqual([...image.rgba], [...clear, 5, 2, 1, 255]);
  const opaque = codec.encodeStill(1, 1, new Uint8Array([7, 6, 5, 1]), {
    alphaThreshold: 0,
    dither: "none",
  });
  assert.deepEqual([...codec.decodeStill(opaque).rgba], [7, 6, 5, 255]);
  const copy = structuredClone(file, { transfer: [file.buffer] });
  assert.equal(file.byteLength, 0);
  assert.deepEqual(codec.decodeStill(copy).rgba, image.rgba);
});

test("concurrent handles survive transfer, close, and linear memory growth", async () => {
  const codec = await createKomaGif(module);
  const bytes = await fixture("rectangle");
  const source = codec.decoder(bytes);
  bytes.fill(0);
  const info = source.info;
  assert.deepEqual(info, {
    width: 3, height: 1, frameCount: 3, durationMs: 300,
    zeroDelayFrames: 0, loopCount: null,
  });
  assert.ok(Object.isFrozen(info));
  const destination = codec.encoder(3, 1, { loopCount: 0 });
  let previous = destination.outputBytes;
  const first = source.nextFrame();
  const moved = structuredClone(first.rgba, { transfer: [first.rgba.buffer] });
  assert.equal(first.rgba.byteLength, 0);
  destination.writeFrame(moved, 0);
  assert.ok(destination.outputBytes > previous);
  const second = source.nextFrame();
  assert.deepEqual([...second.rgba], [...green, 0, 0, 255, 255, ...green]);
  // The growing instance must not invalidate a previously returned view.
  const large = codec.encodeStill(1024, 1024, new Uint8Array(4 * 1024 * 1024));
  assert.equal(codec.decodeStill(large).rgba.length, 4 * 1024 * 1024);
  const last = source.nextFrame();
  assert.deepEqual([...last.rgba], [0, 0, 255, 255, ...clear, ...green]);
  assert.equal(source.nextFrame(), null);
  assert.equal(source.nextFrame(), null);
  source.close();
  source.close();
  assert.strictEqual(source.info, info);
  assert.throws(() => source.nextFrame(), hasCode("invalid_state"));
  destination.writeFrame(second.rgba, 1);
  destination.writeFrame(last.rgba, 15);
  previous = destination.outputBytes;
  const result = destination.finish();
  destination.close();
  destination.close();
  assert.equal(destination.outputBytes, previous + 1);
  assert.equal(destination.outputBytes, result.length);
  assert.throws(() => destination.finish(), hasCode("invalid_state"));
  assert.throws(() => destination.writeFrame(null, -1), hasCode("invalid_state"));
  const replay = codec.decoder(result);
  assert.equal(replay.info.durationMs, 30);
  assert.equal(replay.info.zeroDelayFrames, 1);
  assert.equal(replay.info.loopCount, 0);
  for (const [delayMs, data] of [[0, moved], [10, second.rgba], [20, last.rgba]]) {
    const frame = replay.nextFrame();
    assert.equal(frame.delayMs, delayMs);
    assert.deepEqual(frame.rgba, data);
  }
  assert.equal(replay.nextFrame(), null);
  replay.close();
});

test("limit and error priority, offsets and recovery after failed operations", async () => {
  const codec = await createKomaGif(module);
  const bytes = await fixture("restore");
  assert.throws(() => codec.decodeStill(bytes, { maxFrames: 1 }), hasCode("animated_input"));
  assert.throws(() => codec.decoder(bytes, { maxFrames: 1 }), hasCode("limit_exceeded"));
  assert.throws(() => codec.decoder(bytes, { maxInputBytes: bytes.length - 1 }), hasCode("limit_exceeded"));
  assert.throws(() => codec.decoder(bytes, { maxWorkingBytes: 4 }), hasCode("limit_exceeded"));
  assert.throws(() => codec.decoder(bytes.subarray(0, -2)), (e) =>
    hasCode("unexpected_eof")(e) && e.offset === bytes.length - 2);
  const other = codec.decoder(bytes.subarray(0, -1));
  const input = new Uint8Array(red);
  const tiny = codec.encoder(1, 1, { limits: { maxFrames: 1 } });
  tiny.writeFrame(input, 655350);
  const before = tiny.outputBytes;
  assert.throws(() => tiny.writeFrame(input, 0), hasCode("limit_exceeded"));
  assert.equal(tiny.outputBytes, before);
  assert.throws(() => tiny.finish(), hasCode("invalid_state"));
  tiny.close();
  const bad = codec.encoder(1, 1);
  assert.throws(() => bad.writeFrame(input, NaN), hasCode("invalid_argument"));
  assert.throws(() => bad.writeFrame(input, 10), hasCode("invalid_state"));
  assert.throws(() => codec.encoder(1, 1).finish(), hasCode("invalid_state"));
  assert.equal(other.nextFrame().delayMs, 100);
  other.close();
});

test("size checks, integer ranges and output budget including trailer", async () => {
  const codec = await createKomaGif(module);
  const empty = new Uint8Array(0);
  const input = new Uint8Array(red);
  assert.throws(() => codec.encodeStill(65535, 65535, empty), hasCode("limit_exceeded"));
  assert.throws(() => codec.encodeStill(1, 1, empty), hasCode("invalid_argument"));
  for (const n of [0, -1, NaN, Infinity, 1.25, 65536]) {
    assert.throws(() => codec.encoder(n, 1), hasCode("invalid_argument"));
  }
  for (const options of [
    { loopCount: 65536 }, { loopCount: -1 }, { alphaThreshold: 256 }, { dither: "bogus" },
    { limits: { maxPixels: 0 } }, { limits: { maxInputBytes: 2 ** 32 } },
  ]) {
    assert.throws(() => codec.encoder(1, 1, options), hasCode("invalid_argument"));
  }
  const file = codec.encodeStill(1, 1, input);
  const bounded = (maxOutputBytes) => codec.encodeStill(1, 1, input, { limits: { maxOutputBytes } });
  assert.deepEqual(bounded(file.length), file);
  assert.throws(() => bounded(file.length - 1), hasCode("limit_exceeded"));
  for (const loopCount of [null, 0, 1, 65535]) {
    const encoder = codec.encoder(1, 1, { loopCount });
    encoder.writeFrame(input, 655350);
    const replay = codec.decoder(encoder.finish());
    assert.equal(replay.info.loopCount, loopCount);
    assert.equal(replay.nextFrame().delayMs, 655350);
    replay.close();
  }
});

test("a transferred input is rejected before copying or decoding", async () => {
  const codec = await createKomaGif(module);
  const input = new Uint8Array(red);
  structuredClone(input, { transfer: [input.buffer] });
  await assert.rejects(createKomaGif(input), hasCode("invalid_argument"));
  assert.throws(() => codec.decoder(input), hasCode("invalid_argument"));
  assert.throws(() => codec.decodeStill(new Uint8Array()), hasCode("unexpected_eof"));
  const encoder = codec.encoder(1, 1);
  assert.throws(() => encoder.writeFrame(input, 10), hasCode("invalid_argument"));
  assert.throws(() => encoder.writeFrame(new Uint8Array(red), 10), hasCode("invalid_state"));
});

test("oversized RGBA views cannot wrap to a valid wasm32 length", async () => {
  const codec = await createKomaGif(module);
  const pixel = new Uint8Array(red);
  // Report both 4 GiB and 4 GiB + one pixel without allocating that memory.
  for (const byteLength of [2 ** 32, 2 ** 32 + 4]) {
    const oversized = Object.defineProperty(pixel.slice(), "byteLength", { value: byteLength });
    assert.throws(() => codec.decoder(oversized), hasCode("limit_exceeded"));
    assert.throws(() => codec.encodeStill(65535, 65535, oversized), hasCode("limit_exceeded"));
    assert.throws(() => codec.encodeStill(1, 1, oversized), hasCode("invalid_argument"));
    for (const maxFrames of [1, 2]) {
      const encoder = codec.encoder(1, 1, { limits: { maxFrames } });
      encoder.writeFrame(pixel, 0);
      assert.throws(() => encoder.writeFrame(oversized, 0),
        hasCode(maxFrames === 1 ? "limit_exceeded" : "invalid_argument"));
      assert.throws(() => encoder.finish(), hasCode("invalid_state"));
    }
  }
});

test("explicit undefined options use the same defaults as omitted options", async () => {
  const codec = await createKomaGif(module);
  const pixel = new Uint8Array(red);
  const limits = { maxInputBytes: undefined, maxOutputBytes: undefined };
  const options = { alphaThreshold: undefined, dither: undefined, limits };
  const file = codec.encodeStill(1, 1, pixel, options);
  assert.deepEqual(file, codec.encodeStill(1, 1, pixel));
  assert.deepEqual(codec.decodeStill(file, limits), codec.decodeStill(file));
  const encoder = codec.encoder(1, 1, { ...options, loopCount: undefined });
  encoder.writeFrame(pixel, 10);
  const decoder = codec.decoder(encoder.finish(), limits);
  assert.equal(decoder.info.loopCount, null);
  decoder.close();
});

test("preflight rejects over-budget inputs without growing linear memory", async (t) => {
  const instance = await WebAssembly.instantiate(module);
  t.mock.method(WebAssembly, "instantiate", async () => instance);
  const codec = await createKomaGif(module);
  const memory = instance.exports.memory;
  const original = memory.buffer;
  const oversized = new Uint8Array(8 * 1024 * 1024);
  assert.throws(() => codec.decoder(oversized, { maxInputBytes: 8 }), hasCode("limit_exceeded"));
  assert.throws(() => codec.encodeStill(1, 1, oversized), hasCode("invalid_argument"));
  assert.throws(() => codec.encodeStill(2048, 1024, oversized, {
    limits: { maxWorkingBytes: 1 },
  }), hasCode("limit_exceeded"));
  assert.strictEqual(memory.buffer, original);
});

test("unexpected traps invalidate sibling handles without masking the original error", async (t) => {
  const instance = await WebAssembly.instantiate(module);
  const trap = new WebAssembly.RuntimeError("simulated trap");
  const close = t.mock.fn();
  t.mock.method(WebAssembly, "instantiate", async () => ({
    exports: {
      ...instance.exports,
      kg_next() { throw trap; },
      kg_close: close,
    },
  }), { times: 1 });
  const codec = await createKomaGif(module);
  const gif = await fixture("partial");
  const reader = codec.decoder(gif);
  const writer = codec.encoder(1, 1);
  assert.throws(() => reader.nextFrame(), (error) => error === trap);
  assert.throws(() => writer.writeFrame(new Uint8Array(red), 1), hasCode("invalid_state"));
  assert.throws(() => codec.decoder(gif), hasCode("invalid_state"));
  reader.close();
  writer.close();
  assert.equal(close.mock.callCount(), 0);
  const fresh = await createKomaGif(module);
  assert.equal(fresh.decodeStill(gif).width, 2);
});
