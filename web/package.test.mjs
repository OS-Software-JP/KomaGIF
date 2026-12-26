// Build both variants first with node web/build.mjs and node web/build.mjs --package.
import assert from "node:assert/strict";
import { execFileSync, execSync } from "node:child_process";
import { mkdtemp, readFile, rename, rm, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const target = join(root, "target");
const local = join(target, "web");
const readManifest = async (dir) => JSON.parse(await readFile(join(dir, "package.json"), "utf8"));

test("only the npm build is publishable and matches the crate", async () => {
  const dev = await readManifest(local);
  const pkg = await readManifest(join(target, "npm"));
  const metadata = JSON.parse(execFileSync(
    "cargo", ["metadata", "--locked", "--no-deps", "--format-version", "1"],
    { cwd: root, encoding: "utf8" },
  ));
  const crate = metadata.packages.find((p) => p.name === "komagif");
  assert.deepEqual(crate.dependencies, []);
  assert.equal(dev.private, true);
  assert.equal(pkg.private, undefined);
  assert.equal(pkg.license, "MIT");
  for (const key of ["name", "version", "description", "license", "keywords"]) {
    assert.deepEqual(pkg[key], crate[key]);
  }
  assert.deepEqual(pkg.repository, { type: "git", url: `git+${crate.repository}.git` });
  assert.equal(pkg.type, "module");
  assert.equal(pkg.types, "./index.d.ts");
  assert.equal(pkg.exports["."].types, pkg.types);
  assert.deepEqual(pkg.exports, dev.exports);
  assert.equal(pkg.dependencies, undefined);
});

test("install the npm tarball offline and round-trip a still and an animation", async (t) => {
  const cwd = await mkdtemp(join(target, "npm-check-"));
  assert.equal(dirname(cwd), target);
  t.after(() => rm(cwd, { recursive: true, force: true }));
  await writeFile(join(cwd, "package.json"), '{"private":true}\n');
  const [pack] = JSON.parse(execSync("npm pack ../npm --offline --ignore-scripts --json", {
    cwd, encoding: "utf8",
  }));
  assert.deepEqual(pack.files.map((file) => file.path).sort(), [
    "LICENSE", "README.md", "index.d.ts", "index.js", "komagif.wasm", "package.json",
  ]);
  await rename(join(cwd, pack.filename), join(cwd, "package.tgz"));
  execSync("npm install ./package.tgz --offline --ignore-scripts --no-audit --no-fund --no-save", { cwd });
  const installed = join(cwd, "node_modules", "komagif");
  for (const file of ["LICENSE", "README.md", "index.js", "index.d.ts", "komagif.wasm"]) {
    const source = file === "LICENSE" || file === "README.md" ? root : local;
    assert.deepEqual(await readFile(join(installed, file)), await readFile(join(source, file)), file);
  }
  execFileSync(process.execPath, ["--input-type=module", "--eval", `
    import assert from "node:assert/strict";
    import { readFile } from "node:fs/promises";
    import { createKomaGif } from "komagif";
    const wasm = await readFile(new URL(import.meta.resolve("komagif/komagif.wasm")));
    const codec = await createKomaGif(wasm);
    const pixels = new Uint8ClampedArray([255, 0, 0, 255, 0, 0, 0, 0]);
    const gif = codec.encodeStill(2, 1, pixels);
    assert.deepEqual(codec.decodeStill(gif).rgba, pixels);

    const writer = codec.encoder(2, 1, { loopCount: 0 });
    const moved = new Uint8ClampedArray([0, 0, 0, 0, 255, 0, 0, 255]);
    writer.writeFrame(pixels, 80);
    writer.writeFrame(moved, 120);
    const animation = writer.finish();
    assert.throws(() => codec.decodeStill(animation), { code: "animated_input" });
    const reader = codec.decoder(animation);
    try {
      assert.equal(reader.info.loopCount, 0);
      assert.equal(reader.info.durationMs, 200);
      assert.deepEqual(reader.nextFrame(), { rgba: pixels, delayMs: 80 });
      assert.deepEqual(reader.nextFrame(), { rgba: moved, delayMs: 120 });
      assert.equal(reader.nextFrame(), null);
    } finally {
      reader.close();
    }
  `], { cwd });
});
