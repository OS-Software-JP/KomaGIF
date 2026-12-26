// The runner copies this browser entry into the isolated ZeroBG tests/ directory.
import { decodeGifAsync, EncoderWorker } from "../src/lib/media/workerClient";
import { ProcessingClient } from "../src/lib/processingClient";
import { INSPYRENET_MODEL_ID } from "../src/config/models";
import { createGifPlaybackContext } from "../src/components/MediaBunnyPlayer/gifSupport";
import { GifEncoder } from "./reference/encoder";
import { decodeGif } from "./reference/decoder";

function check(value, message) {
  if (!value) throw new Error(message);
}

function equal(actual, expected, label) {
  check(JSON.stringify(actual) === JSON.stringify(expected),
    `${label}: ${JSON.stringify(actual)} != ${JSON.stringify(expected)}`);
}

async function processFile(client, file, videoFormat = "gif", cancelAfter) {
  const progress = [];
  const abort = new AbortController();
  const result = await client.process({
    file, modelId: INSPYRENET_MODEL_ID, mattingModelId: "None", depthModelId: "None",
    device: "wasm", precision: "fp32",
    options: { videoFormat, alphaThreshold: 127, alphaStrength: 0, invertGrayscale: false, erosion: 0, dilation: 0 },
  }, AbortSignal.any([abort.signal, AbortSignal.timeout(60000)]), event => {
    if (event.type === "progress") {
      progress.push([event.current, event.total]);
      if (event.current === cancelAfter) abort.abort();
    }
  });
  URL.revokeObjectURL(result.transparentDataUrl);
  equal(progress, Array.from({ length: result.frameCount }, (_, i) => [i + 1, result.frameCount]), "progress");
  return result;
}

function samePixels(actual, expected, label) {
  equal(actual.length, expected.length, label);
  for (let i = 0; i < actual.length; i += 4) {
    if (actual[i + 3] !== expected[i + 3] ||
        (actual[i + 3] && (actual[i] !== expected[i] || actual[i + 1] !== expected[i + 1] ||
                          actual[i + 2] !== expected[i + 2]))) {
      equal([...actual.slice(i, i + 4)], [...expected.slice(i, i + 4)], `${label}, pixel ${i / 4}`);
    }
  }
}

// Chrome's native GIF decoder is independent of both implementations.
async function nativeFrames(bytes) {
  const decoder = new ImageDecoder({ data: bytes, type: "image/gif" });
  try {
    await decoder.tracks.ready;
    const frames = [];
    for (let frameIndex = 0; frameIndex < decoder.tracks.selectedTrack.frameCount; frameIndex++) {
      const { image } = await decoder.decode({ frameIndex });
      try {
        const { displayWidth: w, displayHeight: h } = image;
        const ctx = new OffscreenCanvas(w, h).getContext("2d");
        ctx.drawImage(image, 0, 0);
        frames.push(ctx.getImageData(0, 0, w, h).data);
      } finally {
        image.close();
      }
    }
    return frames;
  } finally {
    decoder.close();
  }
}

async function playback(bytes, frames) {
  const { width, height, sink, totalDuration } = await createGifPlaybackContext(bytes.slice().buffer);
  equal([width, height, Math.round(totalDuration * 1000)], [32, 32, 300], "playback");
  const timeline = [];
  for await (const { canvas, timestamp, duration } of sink.canvases()) {
    const pixels = canvas.getContext("2d").getImageData(0, 0, width, height).data;
    samePixels(pixels, frames[timeline.length], "preview");
    timeline.push([Math.round(timestamp * 1000), Math.round(duration * 1000)]);
  }
  equal(timeline, [[0, 100], [100, 80], [180, 120]], "timeline");
  const seek = await sink.canvases(0.15).next();
  equal(seek.value.timestamp, 0.1, "seek into second frame");
  const pixels = seek.value.canvas.getContext("2d").getImageData(0, 0, width, height).data;
  samePixels(pixels, frames[1], "seek RGBA");
}

// Supply the same legacy GIF to both builds. The old encoder always emits
// NETSCAPE2.0 and a positive delay, so patch those two fields for the test.
function movingStripe(loopCount, width = 32, height = 32) {
  const encoder = new GifEncoder(width, height, { loopCount: loopCount ?? 0 });
  const before = [], after = [];
  for (const [i, delay] of [10, 80, 120].entries()) {
    const input = new Uint8ClampedArray(width * height * 4);
    const output = input.slice();
    for (let p = 0; p < width * height; p++) {
      const subject = Math.floor((p % width) / (width / 4)) === i;
      if (subject) output.set([255, 0, 0, 255], p * 4);
      input.set(subject ? [255, 0, 0, 255] : [0, 255, 0, 255], p * 4);
    }
    encoder.addFrame(input, delay);
    before.push(input);
    after.push(output);
  }
  let bytes = encoder.finish();
  equal([...bytes.slice(38, 41)], [0x21, 0xf9, 4], "legacy GCE offset");
  bytes[42] = 0;
  if (loopCount === null) bytes = new Uint8Array([...bytes.slice(0, 19), ...bytes.slice(38)]);
  return { bytes, before, after };
}

function asGif(bytes) {
  return new File([bytes], "input.gif", { type: "image/gif" });
}

function repeatFrames(bytes, count) {
  // Repeat the three compressed images, retaining one header/loop and trailer.
  check(count % 3 === 0, "stripe sequence should repeat exactly");
  return new Blob([bytes.slice(0, 38), ...Array(count / 3).fill(bytes.slice(38, -1)), bytes.slice(-1)]);
}

// Generate the compressed three-frame sequence outside the measured renderer.
window.stripeInput = (width, height) => [...movingStripe(3, width, height).bytes];

// Each measurement uses a fresh page and the same warmed processing worker
// for both the short warmup and the longer conversion.
window.prepareMemoryTest = async (input, count, stream) => {
  const client = new ProcessingClient();
  const bytes = new Uint8Array(input);
  const file = asGif(repeatFrames(bytes, count));
  const warm = await processFile(client, asGif(bytes));
  checkQueue(warm, 3, stream);
  window.convert = async () => {
    const result = await processFile(client, file);
    checkQueue(result, count, stream);
    window.output = result.blob;
    return { pending: result.queue.maxPending, ms: result.benchmark.totalMs };
  };
};

function checkQueue(result, count, stream) {
  const { decoded, acknowledged, maxPending } = result.queue;
  equal([result.frameCount, decoded, acknowledged], [count, count, count], "frame counts");
  if (stream) check(maxPending >= 1 && maxPending <= 2, "decoder ran ahead of pipeline");
  else equal(maxPending, count, "all frames arrived at once");
}

async function animationTest(client, loopCount, stream) {
  const { bytes, before, after } = movingStripe(loopCount);
  const buffer = bytes.slice().buffer;
  const input = await decodeGifAsync(buffer);
  equal(buffer.byteLength, 0, "transferred input");
  equal(input.loopCount, loopCount, "raw loop count");
  equal(input.frames.map(f => f.delay), [0, 80, 120], "raw delays");
  input.frames.forEach((f, i) => samePixels(f.data, before[i], "raw RGBA"));
  await playback(bytes, before);

  const result = await processFile(client, asGif(bytes));
  checkQueue(result, 3, stream);
  equal([result.type, result.blob.type, result.width, result.height, result.frameCount],
    ["gif", "image/gif", 32, 32, 3], "processed media");
  const encoded = new Uint8Array(await result.blob.arrayBuffer());
  const legacy = decodeGif(encoded);
  equal(legacy.loopCount, loopCount ?? 0, "output loop count");
  const delays = legacy.frames.map(f => f.delay);
  equal(delays, [100, 80, 120], "output delays");
  const native = await nativeFrames(encoded);
  equal(native.length, after.length, "native frame count");
  after.forEach((expected, i) => {
    samePixels(legacy.frames[i].data, expected, "ZeroBG output");
    samePixels(native[i], expected, "Chrome output");
  });
  await playback(encoded, after);
  return { metadata: [legacy.loopCount, ...delays], encoded: [...encoded] };
}

async function backgrounds(fixtures, candidate) {
  for (const [name, base64] of Object.entries(fixtures)) {
    const bytes = Uint8Array.from(atob(base64), c => c.charCodeAt(0));
    const legacy = decodeGif(bytes);
    const actual = await decodeGifAsync(bytes.slice().buffer);
    const native = await nativeFrames(bytes);
    equal([actual.frames.length, native.length], [legacy.frames.length, legacy.frames.length], name);
    for (const [i, frame] of actual.frames.entries()) {
      const expected = legacy.frames[i].data;
      if (i === actual.frames.length - 1) {
        equal([...expected.slice(4, 8)], [255, 0, 0, 255], name + " legacy background");
        equal(native[i][7], 0, name + " Chrome background");
      }
      samePixels(frame.data, candidate ? native[i] : expected, name);
    }
  }
  // Switch the middle patch from disposal 2 to 3. The green pixel under
  // that patch must reappear when the third image is drawn.
  const previous = Uint8Array.from(atob(fixtures.rectangle), c => c.charCodeAt(0));
  equal([...previous.slice(49, 53)], [0x21, 0xf9, 4, 8], "rectangle GCE");
  previous[52] = 3 << 2;
  const restored = await decodeGifAsync(previous.buffer);
  equal([...restored.frames[2].data.slice(4, 8)], [0, 255, 0, 255], "restore previous");
}

async function videoTest(client) {
  const webm = await processFile(client, asGif(movingStripe(3).bytes), "webm");
  equal([webm.type, webm.frameCount], ["video", 3], "GIF to WebM");
  const gif = await processFile(client, new File([webm.blob], "video.webm", { type: "video/webm" }));
  const output = decodeGif(await gif.blob.arrayBuffer());
  equal([output.width, output.height, output.loopCount, output.frames.length], [32, 32, 0, 3], "WebM to GIF");
  equal(output.frames.map(f => f.delay), [100, 100, 100], "video frame duration");
  for (const [i, frame] of output.frames.entries()) {
    for (let col = 0; col < 3; col++) {
      equal(frame.data[4 * (col * 8 + 4) + 3], i === col ? 255 : 0, "video alpha");
    }
  }
}

async function encoderTest() {
  const worker = await EncoderWorker.open({
    format: "gif", width: 2, height: 1, fps: 30, frameCount: 2, alphaThreshold: 90,
  });
  try {
    const rgba = Uint8Array.of(255, 0, 0, 90, 0, 255, 0, 91);
    const padded = new Uint8Array(10);
    padded.set(rgba, 1);
    const pending = worker.addFrame(rgba, 0, 0);
    equal(rgba.byteLength, 0, "full frame transfer");
    await pending;
    await worker.addFrame(padded.subarray(1, 9), 0.01, 1 / 30);
    equal(padded.byteLength, 10, "partial frame copy");
    const blob = await worker.finish();
    const result = decodeGif(await blob.arrayBuffer());
    equal(result.frames.map(f => f.delay), [10, 30], "minimum and fractional delay");
    for (const frame of result.frames) {
      samePixels(frame.data, [0, 0, 0, 0, 0, 255, 0, 255], "alpha threshold");
    }
  } finally {
    worker.terminate();
  }
}

async function rejects(promise, match) {
  try {
    await promise;
  } catch (error) {
    check(match.test(String(error)), `Unexpected error: ${error}`);
    return;
  }
  throw new Error(`Expected rejection matching ${match}`);
}

async function failureTest(client, candidate, partial, stream) {
  const { bytes } = movingStripe(3);
  const abort = new AbortController();
  const pending = decodeGifAsync(bytes.slice().buffer, abort.signal);
  abort.abort();
  await rejects(pending, /AbortError/);
  await rejects(processFile(client, asGif(bytes.slice(0, -2))), /unexpected (end of GIF data|eof)/i);
  if (stream) {
    await rejects(processFile(client, asGif(repeatFrames(bytes, 30)), "gif", 2), /AbortError/);
    // Valid block structure and metadata, but the last frame's first LZW code
    // is invalid. Exercise cleanup after decoding has already started.
    const corrupt = bytes.slice();
    const last = corrupt.findLastIndex((b, i) =>
      b === 0xf9 && corrupt[i - 1] === 0x21 && corrupt[i + 1] === 4
    );
    equal([...corrupt.slice(last - 1, last + 2)], [0x21, 0xf9, 4], "last GCE");
    const image = last + 7;
    const table = 3 << ((corrupt[image + 9] & 7) + 1);
    corrupt[image + 10 + table + 2] = 0xff;
    await rejects(processFile(client, asGif(corrupt)), /invalid data/i);
  }
  const recovered = await processFile(client, asGif(bytes.slice(0, -1)));
  equal(recovered.frameCount, 3, "restart after failure, missing trailer");
  if (candidate) {
    // 513 one-pixel patches on a 512 × 512 canvas would retain 513 MiB.
    const gif = Uint8Array.from(atob(partial), c => c.charCodeAt(0));
    const header = gif.slice(0, 25);
    header.set([0, 2, 0, 2], 6);
    const frames = Array(513).fill(gif.slice(25, -1));
    const tooBig = await new Blob([header, ...frames, Uint8Array.of(0x3b)]).arrayBuffer();
    if (stream) {
      const result = await processFile(client, asGif(tooBig));
      checkQueue(result, 513, true);
    } else {
      await rejects(processFile(client, asGif(tooBig)), /in-memory frame limit/);
    }
    await rejects(decodeGifAsync(tooBig), /in-memory frame limit/);
  }
}

// Make sure both directions actually use the packaged WASM and forward
// loader failures instead of hanging or silently falling back to JS.
window.failLoad = async () => {
  await rejects(decodeGifAsync(movingStripe(3).bytes.buffer), /KomaGIF WASM: HTTP 503/);
  await rejects(EncoderWorker.open({
    format: "gif", width: 2, height: 1, fps: 10, frameCount: 1, alphaThreshold: 127,
  }), /KomaGIF WASM: HTTP 503/);
};

// Wall time with a fresh media worker for every job, as in the app. Both
// decoders get the same GIF, and both encoders get the same unquantized RGBA.
async function benchmark(width, height) {
  const rgba = new Uint8ClampedArray(width * height * 4);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const p = (y * width + x) * 4;
      rgba[p] = 255 * x / width;
      rgba[p + 1] = 255 * y / height;
      rgba[p + 2] = 255 * (x + y) / (width + height);
      rgba[p + 3] = x < width / 4 ? 0 : 255;
    }
  }
  const legacy = new GifEncoder(width, height);
  legacy.addFrame(rgba, 100);
  const input = legacy.finish();
  const decode = [], init = [], encode = [];
  let blob;
  for (let trial = 0; trial <= 5; trial++) {
    const copy = input.slice().buffer;
    const frame = rgba.slice();
    const start = performance.now();
    const decoded = await decodeGifAsync(copy);
    const opened = performance.now();
    const worker = await EncoderWorker.open({
      format: "gif", width, height, fps: 10, frameCount: 1, alphaThreshold: 127,
    });
    const ready = performance.now();
    try {
      await worker.addFrame(frame, 0, 0.1);
      blob = await worker.finish();
      const end = performance.now();
      if (trial > 0) {
        decode.push(opened - start);
        init.push(ready - opened);
        encode.push(end - opened);
      } else {
        samePixels(decoded.frames[0].data, decodeGif(input).frames[0].data, "gradient decode");
      }
    } finally {
      worker.terminate();
    }
  }
  const output = decodeGif(await blob.arrayBuffer()).frames[0].data;
  let error = 0, count = 0;
  for (let p = 0; p < rgba.length; p += 4) {
    check(output[p + 3] === rgba[p + 3], "gradient alpha");
    if (!rgba[p + 3]) continue;
    for (let i = p; i < p + 3; i++) error += Math.abs(output[i] - rgba[i]);
    count += 3;
  }
  const median = values => Number(values.sort((a, b) => a - b)[2].toFixed(2));
  return { width, height, decodeMs: median(decode), initMs: median(init),
    encodeMs: median(encode), bytes: blob.size, rgbMae: Number((error / count).toFixed(2)) };
}

window.probe = async ({ candidate, fixtures, mode, bench }) => {
  const client = new ProcessingClient();
  try {
    check(crossOriginIsolated, "expected COOP/COEP");
    const animation = [];
    const stream = mode === "stream";
    for (const loop of [null, 0, 3]) animation.push(await animationTest(client, loop, stream));
    await backgrounds(fixtures, candidate);
    await videoTest(client);
    await encoderTest();
    await failureTest(client, candidate, fixtures.partial, stream);
    const timings = bench ? [await benchmark(32, 32), await benchmark(1920, 1080)] : [];
    return { animation: animation.map(a => a.metadata), encoded: animation.map(a => a.encoded), timings };
  } finally {
    client.dispose();
  }
};
