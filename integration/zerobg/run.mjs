// Run with Node 24+, ZeroBG's existing dependencies and an external Playwright driver.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { once } from "node:events";
import { createReadStream, existsSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { cp, mkdir, mkdtemp, readFile, readdir, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { dirname, extname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { measureMemory } from "./memory.mjs";
import { prepareRealModel, runRealModel } from "./real.mjs";

const { values: options, positionals } = parseArgs({ allowPositionals: true, options: {
  memory: { type: "boolean" }, bench: { type: "boolean" },
  "model-dir": { type: "string" }, input: { type: "string" }, device: { type: "string" },
  repeat: { type: "string" }, trials: { type: "string" }, "adapter-luid": { type: "string" },
} });
if (positionals.length !== 1) throw new Error("Usage: node integration/zerobg/run.mjs <ZeroBG directory> [--bench] [--memory] or [--model-dir DIR --input GIF]");
const memory = options.memory;
const real = !!options["model-dir"];
const adapter = options["adapter-luid"];
if (real ? !options.input || memory || options.bench : options.input || options.device || options.repeat || options.trials || adapter) {
  throw new Error("Run --model-dir DIR --input GIF separately from --memory and --bench");
}
if (adapter && (!/^-?\d+,\d+$/.test(adapter) || options.device === "wasm")) throw new Error("Expected --adapter-luid high,low with WebGPU");
if ((memory || real) && process.platform !== "win32") throw new Error("Memory measurements require Windows");
const controls = new Map();
const source = await realpath(resolve(positionals[0]));
const migrated = existsSync(join(source, "src/lib/media/gifStream.ts"));
const { chromium } = createRequire(import.meta.url)("playwright-core");
const here = import.meta.dirname;
const root = resolve(here, "../..");
// Invoke the local build with its own argv, independent of the integration flags.
execFileSync(process.execPath, ["web/build.mjs"], { cwd: root, stdio: "inherit" });
const target = await realpath(join(root, "target"));
const dir = await mkdtemp(join(target, "zerobg-"));
const local = (...parts) => join(dir, ...parts);
const run = (cmd, ...args) => execFileSync(cmd, args, { cwd: dir, stdio: "inherit" });
const build = () => run(process.execPath, "node_modules/vite/bin/vite.js", "build", "--logLevel", "warn");

async function snapshot() {
  for (const name of ["src", "tests", "public", "package.json", "index.html", "vite.config.ts",
    "tsconfig.json", "tsconfig.app.json", "tsconfig.node.json"]) {
    await cp(join(source, name), local(name), { recursive: true, dereference: true });
  }
  // Vite caches and tsc build info stay in a private node_modules.
  await mkdir(local("node_modules"));
  for (const name of await readdir(join(source, "node_modules"))) {
    if (name.startsWith(".") || name === "komagif") continue;
    await symlink(join(source, "node_modules", name), local("node_modules", name), "junction");
  }
  if (!real) {
    // The migrated app no longer ships its old codec. Keep the independent
    // source of test inputs and reference pixels out of the app's module tree.
    const revision = "ec9ec875ab055b43cb21643bc102452e8ffa4948";
    await mkdir(local("tests/reference"));
    for (const name of ["binary.ts", "decoder.ts", "encoder.ts", "lzw.ts"]) {
      const path = "src/lib/gif/" + name;
      const bytes = migrated
        ? execFileSync("git", ["-C", source, "show", revision + ":" + path])
        : await readFile(local(path));
      await writeFile(local("tests/reference", name), bytes);
    }
  }
}

async function patch(path, edits) {
  const file = local(path);
  let text = await readFile(file, "utf8");
  for (const [pattern, replacement] of edits) {
    const updated = text.replace(pattern, replacement);
    assert.notEqual(updated, text, `ZeroBG source changed: ${path} (${pattern})`);
    text = updated;
  }
  await writeFile(file, text);
}

async function installCodec() {
  await cp(join(target, "web"), local("node_modules/komagif"), { recursive: true });
  if (migrated) return;
  await cp(join(here, "codec.ts"), local("src/lib/media/codec.ts"));
  await patch("src/lib/media/worker.ts", [
    [/import \{ decodeGif \} from "\.\.\/gif\/decoder";\s*import \{ GifEncoder \} from "\.\.\/gif\/encoder";/,
      'import { decodeGif, createGifEncoder } from "./codec";'],
    [/  const gif = new GifEncoder\(.*?\n  \};/s, "  return createGifEncoder(settings);"],
    ["const gif = decodeGif(data.buffer);", "const gif = await decodeGif(data.buffer);"],
  ]);
  // KomaGIF returns composited pixels. No consumer reads the original disposal code.
  await patch("src/lib/gif/decoder.ts", [
    [/(export type DecodedGifFrame = \{[^}]*?)disposalMethod:/, "$1disposalMethod?:"],
  ]);
}

async function installStream() {
  await cp(join(here, "stream.ts"), local("src/lib/media/stream.ts"));
  await patch("src/lib/media/workerProtocol.ts", [
    ["export type MediaWorkerRequest =", `export type MediaWorkerRequest =
  | { type: "gif-open"; buffer: ArrayBuffer }
  | { type: "gif-next" }`],
  ]);
  await patch("src/lib/media/workerClient.ts", [
    ["class MediaWorker {", "export class MediaWorker {"],
  ]);
  await patch("src/lib/media/worker.ts", [
    ["import { decodeGif, createGifEncoder }", "import { decodeGif, createGifEncoder, openGifStream }"],
    ["let encoder:", "let stream: Awaited<ReturnType<typeof openGifStream>> | undefined;\nlet encoder:"],
    ['if (data.type === "decode-gif") {', `if (data.type === "gif-open") {
      stream = await openGifStream(data.buffer);
      scope.postMessage({ ok: true, value: stream.info });
      return;
    }
    if (data.type === "gif-next") {
      if (!stream) throw new Error("GIF reader is not initialized");
      const frame = stream.read();
      scope.postMessage({ ok: true, value: frame }, [frame.rgba.buffer]);
      return;
    }
    if (data.type === "decode-gif") {`],
  ]);
  await patch("src/lib/fileHandlers.ts", [
    ["import { decodeGifAsync, EncoderWorker }", 'import { GifStream } from "./media/stream";\nimport { EncoderWorker }'],
    [/  const gif = await bench\.measure\("decode".*?\n};/s, `  const stream = new GifStream();
  try {
    const { frames, settings } = await stream.open(file, bench);
    return await processFrames(frames, settings, options, bench, setProgress);
  } finally {
    stream.terminate();
  }
};`],
  ]);
}

async function browserTest(browser, mode, model) {
  const candidate = mode !== "legacy";
  // Use the app's production Vite configuration, including its nested ES workers.
  const original = new Map();
  for (const path of ["index.html", "src/lib/processing.worker.ts", "src/lib/media/workerClient.ts"]) {
    original.set(path, await readFile(local(path)));
  }
  if (migrated && mode === "bulk") {
    const path = "src/lib/fileHandlers.ts";
    original.set(path, await readFile(local(path)));
    await cp(join(here, "bulk.js"), local("tests/bulk.js"));
    await patch(path, [
      ['import { GifStream } from "./media/gifStream";', 'import { GifStream } from "../../tests/bulk.js";'],
    ]);
  }
  await writeFile(local("index.html"), '<link rel="icon" href="data:,"><script type="module" src="./tests/probe.js"></script>');
  await cp(join(here, model ? "real.js" : "probe.js"), local("tests/probe.js"));
  if (!model) await cp(join(here, "model.js"), local("tests/model.js"));
  await cp(join(here, "queue.js"), local("tests/queue.js"));
  await patch("src/lib/processing.worker.ts", [
    [/^/, 'import { queue, resetQueue } from "../../tests/queue.js";\n'],
    model ? ["const ort = env.backends.onnx;", `env.allowLocalModels = true;
env.allowRemoteModels = false;
env.useBrowserCache = false;
env.localModelPath = "/ZeroBG/models/";
const ort = env.backends.onnx;`] : [/^/, 'import "../../tests/model.js";\n'],
    ["const started = performance.now();", "resetQueue();\n  const started = performance.now();"],
    ['send({ type: "done", result });', 'send({ type: "done", result: { ...result, queue } });'],
  ]);
  await patch("src/lib/media/workerClient.ts", [
    [/^/, 'import { trackReply } from "../../../tests/queue.js";\n'],
    ["(value) => resolve(value as T)", "(value) => { trackReply(request.type, value); resolve(value as T); }"],
  ]);
  build();
  const page = model ? null : await browser.newPage({ serviceWorkers: "block" });
  const server = createServer();
  // A missing worker response should fail the test, not block the runner.
  const timeout = page && setTimeout(() => page.close({ reason: "ZeroBG worker test timed out" }), 90000);
  try {
    const types = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".wasm": "application/wasm",
      ".json": "application/json", ".gif": "image/gif" };
    const files = new Map([["/ZeroBG/index.html", local("docs/index.html")]]);
    for (const file of await readdir(local("docs/assets"))) {
      files.set("/ZeroBG/assets/" + file, local("docs/assets", file));
    }
    let failWasm = candidate && !model;
    let wasmLoaded = false;
    let weightsLoaded = false;
    // Nested workers bypass page routing. Serve only this build on loopback.
    server.on("request", ({ url, method, headers }, response) => {
      if (headers.host !== `127.0.0.1:${server.address().port}`) return response.writeHead(403).end();
      const path = files.get(url) ?? model?.files.get(url);
      if (!path) return response.writeHead(404).end();
      if (method === "GET" && path.endsWith(".onnx")) weightsLoaded = true;
      if (/komagif-.*\.wasm$/.test(path)) {
        if (failWasm) return response.writeHead(503, { "Cache-Control": "no-store" }).end();
        wasmLoaded = true;
      }
      response.writeHead(200, {
        "Content-Type": types[extname(path)] ?? "application/octet-stream",
        "Content-Length": statSync(path).size,
        "Cache-Control": model?.files.has(url) ? "no-store" : "max-age=3600",
        "Cross-Origin-Resource-Policy": "same-origin",
        "Cross-Origin-Opener-Policy": "same-origin",
        "Cross-Origin-Embedder-Policy": "require-corp",
      });
      if (method === "HEAD") return response.end();
      const body = createReadStream(path);
      body.on("error", error => response.destroy(error));
      response.on("close", () => body.destroy());
      body.pipe(response);
    });
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    const url = `http://127.0.0.1:${server.address().port}/ZeroBG/index.html`;
    if (model) {
      const metrics = await runRealModel(browser, url, mode, model, controls);
      assert(weightsLoaded && wasmLoaded, "Expected ONNX weights and KomaGIF WASM");
      return metrics;
    }
    const errors = [];
    page.on("pageerror", error => errors.push(error.message));
    page.on("console", msg => { if (!failWasm && msg.type() === "error") console.error(msg.text()); });
    await page.goto(url);
    if (candidate) {
      await page.evaluate(() => window.failLoad());
      failWasm = false;
    }
    const fixtures = {};
    for (const key of ["partial", "rectangle", "restore", "transparency"]) {
      fixtures[key] = await readFile(join(root, "tests/fixtures", key + ".gif"), "base64");
    }
    const results = await page.evaluate(args => window.probe(args),
      { candidate, fixtures, mode, bench: mode !== "stream" && options.bench });
    assert.deepEqual(errors, []);
    assert.equal(wasmLoaded, candidate, "Unexpected GIF worker runtime");
    console.log(mode, { animation: results.animation, timings: results.timings });
    clearTimeout(timeout);
    if (memory && candidate) results.memory = await measureMemory(browser, page, mode, controls);
    return results;
  } finally {
    clearTimeout(timeout);
    server.close();
    server.closeAllConnections();
    await page?.close();
    for (const [path, bytes] of original) await writeFile(local(path), bytes);
  }
}

try {
  const model = real ? await prepareRealModel(options, dir) : undefined;
  await snapshot();
  const browser = await chromium.launch({ channel: "chrome", args: adapter ? [`--use-adapter-luid=${adapter}`] : [] });
  console.log("Chrome", browser.version());
  try {
    if (real && model.device === "webgpu") {
      const session = await browser.newBrowserCDPSession();
      console.log("Chrome renderer", (await session.send("SystemInfo.getInfo")).gpu.auxAttributes.glRenderer);
      await session.detach();
    }
    const baseline = !real && !migrated && await browserTest(browser, "legacy");
    await installCodec();
    const bulk = await browserTest(browser, "bulk", model);
    if (baseline) assert.deepEqual(bulk.animation, baseline.animation);
    if (!migrated) await installStream();
    if (real) {
      const stream = await browserTest(browser, "stream", model);
      console.table([...bulk, ...stream]);
      console.log("Real-model integration passed");
    } else {
      run(process.execPath, "node_modules/typescript/bin/tsc", "-b", "--pretty", "false");
      run("bun", "test", "--dots");
      build();
      const assets = await readdir(local("docs/assets"));
      assert.equal(assets.filter(name => /^komagif-.*\.wasm$/.test(name)).length, 1);
      const stream = await browserTest(browser, "stream");
      assert.deepEqual(stream.animation, bulk.animation);
      assert.deepEqual(stream.encoded, bulk.encoded);
      if (memory) console.table([...bulk.memory, ...stream.memory]);
      console.log("ZeroBG integration passed");
    }
  } finally {
    await browser.close();
  }
} finally {
  // rm unlinks directory junctions without traversing their targets.
  assert.equal(dirname(await realpath(dir)), target);
  await rm(dir, { recursive: true, maxRetries: 3 });
}
