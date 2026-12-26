// Copied into src/lib/media. The processing worker pulls one frame at a time
// through ZeroBG's existing single-flight MediaWorker transport.
import { RawImage } from "@huggingface/transformers";
import type { GifFrame, GifInfo } from "komagif";
import type { Benchmark } from "../benchmark";
import type { InputFrame } from "./framePipeline";
import { MediaWorker } from "./workerClient";

export class GifStream extends MediaWorker {
  async open(file: File, bench: Benchmark) {
    const info = await bench.measure("decode", async () => {
      const buffer = await file.arrayBuffer();
      return this.send<GifInfo>({ type: "gif-open", buffer }, [buffer]);
    });
    const { width, height, frameCount, durationMs, zeroDelayFrames, loopCount } = info;
    const seconds = (durationMs + 100 * zeroDelayFrames) / 1000;
    return {
      frames: this.frames(info, bench),
      settings: {
        width, height, frameCount,
        fps: Math.max(1, Math.round(frameCount / seconds)),
        loopCount: loopCount ?? 0,
      },
    };
  }

  private async *frames(info: GifInfo, bench: Benchmark): AsyncGenerator<InputFrame> {
    let timestamp = 0;
    for (let i = 0; i < info.frameCount; i++) {
      const { rgba, delayMs } = await bench.measure("decode", () =>
        this.send<GifFrame>({ type: "gif-next" })
      );
      const duration = (delayMs || 100) / 1000;
      yield {
        image: new RawImage(rgba, info.width, info.height, 4),
        timestamp,
        duration,
      };
      timestamp += duration;
    }
  }
}
