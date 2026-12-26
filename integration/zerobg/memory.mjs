// Optional Windows measurement. Read the OS high-water mark before copying
// the output out of Chrome. JS heap size alone misses workers and WASM.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createInterface } from "node:readline";

export function peakMiB(pid) {
  assert(Number.isSafeInteger(pid) && pid > 0);
  const bytes = Number(execFileSync("powershell.exe", [
    "-NoProfile", "-NonInteractive", "-Command",
    `[Diagnostics.Process]::GetProcessById(${pid}).PeakWorkingSet64`,
  ], { windowsHide: true, encoding: "utf8" }));
  assert(bytes > 0, "Missing peak working set");
  return bytes / (1024 * 1024);
}

export async function rendererTimes(session) {
  const { processInfo } = await session.send("SystemInfo.getProcessInfo");
  return new Map(processInfo.filter(p => p.type === "renderer").map(p => [p.id, p.cpuTime]));
}

// Chrome can also have spare renderers. Require the same single active PID
// during both warmup and conversion and reject ambiguous samples.
export function activeRenderer(before, after) {
  const [first, second] = [...after]
    .map(([pid, time]) => ({ pid, cpu: time - (before.get(pid) ?? time) }))
    .sort((a, b) => b.cpu - a.cpu);
  assert(first?.cpu > 0 && first.cpu > 2 * (second?.cpu ?? 0), "Ambiguous renderer");
  return first.pid;
}

const used = new Set();

export function freshRenderer(before, ready) {
  const pid = activeRenderer(before, ready);
  assert(!used.has(pid), "A reused renderer would retain an earlier peak");
  used.add(pid);
  return pid;
}

// A large ONNX download/initialization can set the process lifetime peak
// before conversion starts. Sample the current working set separately.
export async function sampleConversion(pid, convert) {
  assert(Number.isSafeInteger(pid) && pid > 0);
  const helper = spawn("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", `
    $ErrorActionPreference = 'Stop'
    $p = [Diagnostics.Process]::GetProcessById(${pid})
    while (-not $p.HasExited) {
      $p.Refresh()
      [Console]::WriteLine($p.WorkingSet64)
      [Threading.Thread]::Sleep(20)
    }
  `], { windowsHide: true, stdio: ["ignore", "pipe", "inherit"] });
  let samples = 0, startMiB = 0, peakMiB = 0;
  const lines = createInterface({ input: helper.stdout });
  try {
    await new Promise((resolve, reject) => {
      helper.once("error", reject);
      helper.once("exit", () => reject(new Error("Working set sampler exited")));
      lines.on("line", line => {
        const mib = Number(line) / (1024 * 1024);
        if (++samples === 1) startMiB = mib;
        peakMiB = Math.max(peakMiB, mib);
        resolve();
      });
    });
    const result = await convert();
    assert(helper.exitCode === null && samples > 1 && startMiB > 0, "Incomplete samples");
    return { ...result, startMiB, peakMiB, samples };
  } finally {
    lines.close();
    helper.kill();
  }
}

export async function outputBytes(page) {
  const base64 = await page.evaluate(() => new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result.split(",")[1]);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(window.output);
  }));
  return Buffer.from(base64, "base64");
}

async function sample(browser, session, url, input, count, stream) {
  const page = await browser.newPage({ serviceWorkers: "block" });
  try {
    await page.goto(url);
    const before = await rendererTimes(session);
    await page.evaluate(args => window.prepareMemoryTest(...args), [input, count, stream]);
    const ready = await rendererTimes(session);
    const pid = freshRenderer(before, ready);
    const warm = peakMiB(pid);
    const { pending, ms } = await page.evaluate(() => window.convert());
    assert.equal(activeRenderer(ready, await rendererTimes(session)), pid, "Renderer changed");
    const peak = peakMiB(pid);
    assert(peak >= warm, "Invalid working set peak");

    // Compare encoded bytes only after reading the peak. Never expand the
    // output to an array of full frames in the measurement renderer.
    const output = await outputBytes(page);
    return { peak, warm, pending, ms, output };
  } finally {
    await page.close();
  }
}

export async function measureMemory(browser, fixturePage, mode, controls) {
  const session = await browser.newBrowserCDPSession();
  const stream = mode === "stream";
  const rows = [];
  try {
    for (const [width, height, count] of [[512, 512, 24], [512, 512, 96], [512, 512, 384], [1920, 1080, 60]]) {
      const size = `${width}x${height}`;
      const key = `${size}/${count}`;
      const input = await fixturePage.evaluate(args => window.stripeInput(...args), [width, height]);
      if (stream) assert.deepEqual(input, controls.get(key).input, "Input changed");
      const trials = [];
      for (let run = 0; run < 3; run++) {
        const { output, ...metrics } = await sample(browser, session, fixturePage.url(), input, count, stream);
        if (!stream && run === 0) controls.set(key, { input, output });
        assert(output.equals(controls.get(key).output), `Output mismatch at ${key}`);
        trials.push(metrics);
      }
      const median = key => Number(trials.map(t => t[key]).sort((a, b) => a - b)[1].toFixed(1));
      rows.push({
        mode, size, frames: count, pending: Math.max(...trials.map(t => t.pending)),
        warmMiB: median("warm"), peakMiB: median("peak"), ms: median("ms"),
        peaks: trials.map(t => t.peak.toFixed(1)).join(" / "),
      });
      console.log(rows.at(-1));
    }
    return rows;
  } finally {
    await session.detach();
  }
}
