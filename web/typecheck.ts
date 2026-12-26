// Compile-only checks for the implementation and the declarations shipped by build.mjs.
import type { KomaGif, Limits, RgbaInput } from "./index.js";

declare const source: typeof import("./index.js");
declare const published: typeof import("../docs/komagif.js");
source satisfies typeof published;
published satisfies typeof source;

declare const codec: KomaGif;
declare const pixels: RgbaInput;
declare const limit: number | undefined;
const limits = { maxInputBytes: undefined, maxOutputBytes: limit };
const options = { alphaThreshold: undefined, dither: undefined, limits };
const file = codec.encodeStill(1, 1, pixels, options);
codec.decoder(file, limits);
codec.decodeStill(file, limits);
codec.encoder(1, 1, { ...options, loopCount: undefined });
codec.encoder(1, 1, { limits: undefined });

declare const complete: Limits;
// @ts-expect-error Only overrides allow omitted or undefined limits.
complete.maxFrames = undefined;
// @ts-expect-error Numeric options cannot be arbitrary strings.
codec.encoder(1, 1, { limits: { maxOutputBytes: "infinite" } });
