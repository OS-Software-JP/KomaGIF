// Only --package produces a publishable directory. Local builds stay private.
import { execFileSync } from "node:child_process";
import { copyFile, mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { stripTypeScriptTypes } from "node:module";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const { values: { package: packaging } } = parseArgs({ options: { package: { type: "boolean" } } });
const root = new URL("../", import.meta.url);
const out = new URL(packaging ? "target/npm/" : "target/web/", root);
const cwd = fileURLToPath(root);
const metadata = JSON.parse(
  execFileSync("cargo", ["metadata", "--locked", "--no-deps", "--format-version", "1"], {
    cwd, encoding: "utf8",
  }),
);
const { name, version, description, license, repository, keywords } =
  metadata.packages.find((pkg) => pkg.name === "komagif");
const manifest = {
  name, version, type: "module",
  types: "./index.d.ts",
  exports: {
    ".": { types: "./index.d.ts", default: "./index.js" },
    "./komagif.wasm": "./komagif.wasm",
  },
};
await mkdir(out, { recursive: true });
if (packaging) {
  if (!description || !license || !repository || !keywords.length) {
    throw new Error("Missing package metadata in Cargo.toml");
  }
  manifest.description = description;
  manifest.license = license;
  manifest.keywords = keywords;
  manifest.repository = { type: "git", url: `git+${repository}.git` };
  manifest.files = ["index.js", "index.d.ts", "komagif.wasm", "README.md", "LICENSE"];
  // npm can also include files such as extra READMEs despite a files allowlist.
  const allowed = new Set(["package.json", ...manifest.files]);
  for (const entry of await readdir(out, { withFileTypes: true })) {
    if (!entry.isFile() || !allowed.has(entry.name)) {
      throw new Error(`Unexpected file in target/npm: ${entry.name}`);
    }
  }
} else {
  manifest.private = true;
}

execFileSync("cargo", [
  "rustc", "--locked", "--lib", "--release", "--features", "wasm-api",
  "--target", "wasm32-unknown-unknown", "--target-dir", "target", "--crate-type", "cdylib",
], { cwd, stdio: "inherit" });

const source = await readFile(new URL("index.ts", import.meta.url), "utf8");
const js = stripTypeScriptTypes(source, { mode: "transform" });
if (packaging) {
  for (const file of ["README.md", "LICENSE"]) {
    await copyFile(new URL(file, root), new URL(file, out));
  }
}
await Promise.all([
  writeFile(new URL("package.json", out), JSON.stringify(manifest, null, 2) + "\n"),
  writeFile(new URL("index.js", out), js),
  copyFile(new URL("docs/komagif.d.ts", root), new URL("index.d.ts", out)),
  copyFile(
    new URL("target/wasm32-unknown-unknown/release/komagif.wasm", root),
    new URL("komagif.wasm", out),
  ),
]);
console.log("KomaGIF " + version + " → " + fileURLToPath(out));
