// Comparison only. Reuse the migrated player's eager decoder and the same
// frame pipeline, model and encoder as the unmodified streaming conversion.
import { RawImage } from "@huggingface/transformers";
import { assertGifInputSize, decodeGifAsync, DEFAULT_GIF_DELAY_MS } from "../src/lib/gif";

export class GifStream {
  async open(file, bench) {
    const gif = await bench.measure("decode", async () => {
      assertGifInputSize(file.size);
      return decodeGifAsync(await file.arrayBuffer());
    });
    const { width, height, frames, loopCount } = gif;
    let seconds = 0;
    const inputs = frames.map(({ data, delay }) => {
      const timestamp = seconds;
      const duration = (delay || DEFAULT_GIF_DELAY_MS) / 1000;
      seconds += duration;
      return { image: new RawImage(data, width, height, 4), timestamp, duration };
    });
    return {
      frames: inputs,
      settings: {
        width, height, frameCount: frames.length, loopCount: loopCount ?? 0,
        fps: Math.max(1, Math.round(frames.length / seconds)),
      },
    };
  }

  // decodeGifAsync terminates its worker before returning.
  terminate() {}
}
