// Run after web/build.mjs. An optional second WASM build must use the same ABI.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createKomaGif } from "../target/web/index.js";

const width = 1280;
const height = 720;
const current = await createKomaGif(await readFile(new URL("../target/web/komagif.wasm", import.meta.url)));
const baseline = process.argv[2] && await createKomaGif(await readFile(process.argv[2]));

function noise(side) {
  // Keep 2,040 distinct colors so all cases use the sparse lookup at 8 bits.
  let seed = 7;
  function pick(n) {
    seed ^= seed << 13;
    seed ^= seed >>> 17;
    seed ^= seed << 5;
    return (seed >>> 0) % n;
  }
  const offset = side === 256 ? 0 : 96;
  const palette = new Map();
  while (palette.size < 2040) {
    const rgb = [offset + pick(side), offset + pick(side), offset + pick(side)];
    palette.set(rgb.join(), [...rgb, 255]);
  }
  const colors = [...palette.values()];
  const rgba = new Uint8Array(width * height * 4);
  for (let i = 0; i < rgba.length; i += 4) rgba.set(colors[pick(colors.length)], i);
  return rgba;
}

const rows = [];
for (const side of [32, 48, 64, 256]) {
  const input = noise(side);
  const encode = (codec) => codec.encodeStill(width, height, input, { dither: "floyd-steinberg" });
  // Warm up and check output before timing. Alternate which build runs first.
  const output = encode(current);
  if (baseline) assert.equal(Buffer.compare(output, encode(baseline)), 0, `GIF differs for ${side}³`);
  const builds = baseline ? [current, baseline] : [current];
  const samples = new Map(builds.map((codec) => [codec, []]));
  for (let run = 0; run < 5; run++) {
    for (const codec of builds) {
      const start = performance.now();
      encode(codec);
      samples.get(codec).push(performance.now() - start);
    }
    builds.reverse();
  }
  const median = (codec) => Number(samples.get(codec).sort((a, b) => a - b)[2].toFixed(1));
  const row = { range: `${side}³`, currentMs: median(current) };
  if (baseline) row.baselineMs = median(baseline);
  rows.push(row);
}
console.table(rows);
