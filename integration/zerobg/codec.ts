// Copied into ZeroBG's src/lib/media in the isolated build only.
import { createKomaGif } from "komagif";
import wasmUrl from "komagif/komagif.wasm?url";
import type { DecodedGif } from "../gif/decoder";
import type { EncoderSettings, FrameEncoder } from "./workerProtocol";

// ZeroBG creates one worker per decode or encode. WebM needs no GIF runtime.
async function openCodec() {
  const response = await fetch(wasmUrl);
  if (!response.ok) throw new Error(`KomaGIF WASM: HTTP ${response.status}`);
  return createKomaGif(await response.arrayBuffer());
}

async function openDecoder(buffer: ArrayBuffer) {
  const codec = await openCodec();
  return codec.decoder(new Uint8Array(buffer));
}

// One reader per conversion worker. Early termination disposes its whole
// WASM instance. In the normal path release the handle before the last send.
export async function openGifStream(buffer: ArrayBuffer) {
  const decoder = await openDecoder(buffer);
  let remaining = decoder.info.frameCount;
  return {
    info: decoder.info,
    read() {
      const frame = decoder.nextFrame();
      if (!frame) throw new Error("GIF ended before its advertised frame count");
      if (--remaining === 0) decoder.close();
      return frame;
    },
  };
}

export async function decodeGif(buffer: ArrayBuffer): Promise<DecodedGif> {
  const decoder = await openDecoder(buffer);
  try {
    const { width, height, frameCount, loopCount } = decoder.info;
    // The WASM work limit does not include the frames retained by ZeroBG.
    if (width * height * 4 * frameCount > 512 * 1024 * 1024) {
      throw new Error("GIF expands beyond the in-memory frame limit");
    }
    const frames: DecodedGif["frames"] = [];
    for (;;) {
      const frame = decoder.nextFrame();
      if (!frame) break;
      frames.push({ data: frame.rgba, width, height, delay: frame.delayMs });
    }
    return { width, height, loopCount, frames };
  } finally {
    decoder.close();
  }
}

export async function createGifEncoder(settings: EncoderSettings): Promise<FrameEncoder> {
  const codec = await openCodec();
  const { width, height, alphaThreshold, loopCount } = settings;
  const encoder = codec.encoder(width, height, {
    alphaThreshold: Math.max(0, Math.min(255, Math.round(alphaThreshold ?? 127))),
    loopCount: Math.max(0, Math.min(65535, Math.round(loopCount ?? 0))),
    dither: "floyd-steinberg",
  });
  return {
    addFrame({ rgba, duration }) {
      // Same rounding and minimum as ZeroBG, including fractional video rates.
      const cs = Math.max(1, Math.min(65535, Math.round(duration * 1000 / 10) || 1));
      encoder.writeFrame(rgba, cs * 10);
    },
    finish() {
      return new Blob([encoder.finish()], { type: "image/gif" });
    },
  };
}
