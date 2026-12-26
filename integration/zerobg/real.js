// Browser entry in the isolated tests/ directory. Uses ZeroBG's real model loader.
import { ProcessingClient } from "../src/lib/processingClient";
import { INSPYRENET_MODEL_ID } from "../src/config/models";

function check(ok, message) {
  if (!ok) throw new Error(message);
}

window.prepareRealTest = async ({ device, stream, count, repeat }) => {
  check(crossOriginIsolated, "COOP/COEP missing");
  const client = new ProcessingClient();
  const load = async path => {
    const response = await fetch(path);
    check(response.ok, "Unable to load " + path);
    return new File([await response.blob()], "input.gif", { type: "image/gif" });
  };
  const warmup = await load("./input.gif");
  const input = repeat === 1 ? warmup : await load("./repeated.gif");

  async function convert(file, expected, reuse) {
    let ready;
    let progress = 0;
    let ordered = true;
    const result = await client.process({
      file, modelId: INSPYRENET_MODEL_ID, device, precision: "fp32",
      mattingModelId: "None", depthModelId: "None",
      options: { videoFormat: "gif", alphaThreshold: 127, alphaStrength: 0,
        invertGrayscale: false, erosion: 0, dilation: 0 },
    }, AbortSignal.timeout(600000), event => {
      if (event.type === "ready") ready = event;
      if (event.type === "progress") {
        progress++;
        if (event.current !== progress || event.total !== expected) ordered = false;
      }
    });
    URL.revokeObjectURL(result.transparentDataUrl);
    const { runtime, queue, frameCount, blob, benchmark } = result;
    const model = INSPYRENET_MODEL_ID.split("/")[1].replace(/-ONNX$/, "");
    check(runtime === [model, device.toUpperCase(), "FP32"].join(" · "), `Unexpected runtime: ${runtime}`);
    check(ready.reused === reuse, "Unexpected model cache state");
    const inference = benchmark.stages.find(stage => stage.stage === "inference");
    check(inference?.calls === expected && inference.totalMs > 0, "Missing real inference");
    check(ordered && progress === expected && frameCount === expected, "Lost or reordered frames");
    check(queue.decoded === expected && queue.acknowledged === expected, "Incomplete pipeline");
    check(stream ? queue.maxPending > 0 && queue.maxPending <= 2 : queue.maxPending === expected,
      "Unexpected decoder queue depth");
    check(blob.type === "image/gif" && blob.size > 0, "Missing output GIF");
    window.output = blob;
    return { runtime, setupMs: ready.setupMs, frames: frameCount, pending: queue.maxPending,
      totalMs: benchmark.totalMs, inferenceMs: inference.totalMs, bytes: blob.size };
  }

  window.convert = () => convert(input, count * repeat, true);
  return convert(warmup, count, false);
};
