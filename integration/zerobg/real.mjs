import assert from "node:assert/strict";
import { readFile, writeFile, stat } from "node:fs/promises";
import { join, resolve } from "node:path";
import { activeRenderer, freshRenderer, outputBytes, peakMiB, rendererTimes, sampleConversion } from "./memory.mjs";

const modelId = "OS-Software/InSPyReNet-SwinB-Plus-Ultra-ONNX";

function timeline(codec, bytes, transparent = false) {
  const decoder = codec.decoder(bytes);
  try {
    const { width, height, loopCount } = decoder.info;
    const delays = [];
    let clear = 0;
    for (let frame; (frame = decoder.nextFrame()); ) {
      delays.push(frame.delayMs);
      if (transparent) {
        for (let i = 3; i < frame.rgba.length; i += 4) if (!frame.rgba[i]) clear++;
      }
    }
    return { width, height, loopCount, delays, clear };
  } finally {
    decoder.close();
  }
}

export async function prepareRealModel(options, dir) {
  const device = options.device ?? "webgpu";
  const trials = Number(options.trials ?? 1);
  const repeat = Number(options.repeat ?? 1);
  assert(["wasm", "webgpu"].includes(device), "Choose webgpu or wasm");
  assert(Number.isSafeInteger(trials) && trials > 0, "Invalid trial count");
  assert(Number.isSafeInteger(repeat) && repeat > 0, "Invalid repeat count");
  const files = new Map();
  for (const name of ["config.json", "preprocessor_config.json", "onnx/model.onnx"]) {
    const path = resolve(options["model-dir"], name);
    assert((await stat(path)).isFile(), path);
    files.set(`/ZeroBG/models/${modelId}/${name}`, path);
  }
  const { createKomaGif } = await import("../../target/web/index.js");
  const codec = await createKomaGif(await readFile(new URL("../../target/web/komagif.wasm", import.meta.url)));
  const bytes = await readFile(options.input);
  const source = timeline(codec, bytes);
  const count = source.delays.length;
  const expanded = source.width * source.height * 4 * count * repeat;
  assert(expanded <= 512 * 1024 * 1024, "Repeated input exceeds the bulk frame limit");
  assert(count * repeat <= 10000, "Repeated input exceeds the frame count limit");
  files.set("/ZeroBG/input.gif", join(dir, "input.gif"));
  await writeFile(join(dir, "input.gif"), bytes);
  if (repeat > 1) {
    // Preserve the header and NETSCAPE loop block. Only repeat complete image
    // sequences in a GIF with a trailer and a full first frame.
    const table = bytes[10] & 128 ? 3 << ((bytes[10] & 7) + 1) : 0;
    const start = 13 + table + 19;
    assert(bytes.length > start + 17 &&
      bytes.toString("ascii", start - 16, start - 5) === "NETSCAPE2.0" &&
      bytes[start] === 0x21 && bytes[start + 1] === 0xf9 && bytes[start + 8] === 0x2c &&
      bytes.readUInt32LE(start + 9) === 0 && bytes.readUInt32LE(start + 13) === bytes.readUInt32LE(6) &&
      bytes.at(-1) === 0x3b, "Unsupported layout for --repeat");
    assert(bytes.length * repeat <= 128 * 1024 * 1024, "Input too large");
    const long = Buffer.concat([bytes.subarray(0, start),
      ...Array(repeat).fill(bytes.subarray(start, -1)), bytes.subarray(-1)]);
    files.set("/ZeroBG/repeated.gif", join(dir, "repeated.gif"));
    await writeFile(join(dir, "repeated.gif"), long);
  }
  console.log("Real model", modelId, device, { width: source.width, height: source.height, count, repeat, trials });
  return { files, device, trials, count, repeat, source, codec };
}

export async function runRealModel(browser, url, mode, config, controls) {
  const session = await browser.newBrowserCDPSession();
  const stream = mode === "stream";
  const { device, trials, count, repeat, source, codec } = config;
  const rows = [];
  try {
    for (let trial = 1; trial <= trials; trial++) {
      const page = await browser.newPage({ serviceWorkers: "block" });
      try {
        page.on("pageerror", error => console.error(error));
        page.on("console", msg => { if (msg.type() === "error") console.error(msg.text().slice(0, 300)); });
        await page.goto(url);
        const before = await rendererTimes(session);
        const warm = await page.evaluate(args => window.prepareRealTest(args), { device, stream, count, repeat });
        const ready = await rendererTimes(session);
        const pid = freshRenderer(before, ready);
        const warmMiB = peakMiB(pid);
        console.log("Warmup", mode, trial, warm.runtime, "load ms", Math.round(warm.setupMs));
        const row = await sampleConversion(pid, () => page.evaluate(() => window.convert()));
        assert.equal(activeRenderer(ready, await rendererTimes(session)), pid, "Renderer changed");
        const lifetimeMiB = peakMiB(pid);
        const bytes = await outputBytes(page);
        if (!controls.has("real")) {
          const { clear, ...actual } = timeline(codec, bytes, true);
          assert.deepEqual(actual, {
            width: source.width, height: source.height, loopCount: source.loopCount ?? 0,
            delays: Array(repeat).fill(source.delays.map(ms => ms || 100)).flat(),
          });
          const pixels = row.frames * source.width * source.height;
          assert(clear > 0 && clear < pixels, "Expected a nontrivial foreground mask");
          console.log("Transparent pixels", clear, "of", pixels);
          controls.set("real", bytes);
        }
        assert(bytes.equals(controls.get("real")), `Output mismatch: ${mode} trial ${trial}`);
        const { runtime, ...measured } = row;
        assert.equal(runtime, warm.runtime);
        const metrics = { mode, trial, ...measured, warmMiB, lifetimeMiB };
        for (const key of Object.keys(metrics)) {
          if (typeof metrics[key] === "number") metrics[key] = +metrics[key].toFixed(1);
        }
        console.log(metrics);
        rows.push(metrics);
      } finally {
        await page.close();
      }
    }
    return rows;
  } finally {
    await session.detach();
  }
}
