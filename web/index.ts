import type {
  AnimationOptions, Decoder, Encoder, EncodeOptions, ErrorCode, GifInfo,
  KomaGif, LimitOptions, RgbaInput,
} from "../docs/komagif.js";

export type {
  AnimationOptions, Decoder, Encoder, EncodeOptions, ErrorCode, GifFrame,
  GifInfo, KomaGif, LimitOptions, Limits, LoopCount, RgbaInput, StillImage,
} from "../docs/komagif.js";

export class KomaGifError extends Error {
  readonly code: ErrorCode;
  readonly offset: number | null;

  constructor(code: ErrorCode, message: string, offset: number | null = null) {
    super(message);
    this.name = "KomaGifError";
    this.code = code;
    this.offset = offset;
  }
}

// Private ABI of src/wasm.rs. A call returns the address of a short-lived
// result record. The wrapper never retains a view across calls or exposes one.
interface Abi {
  memory: WebAssembly.Memory;
  kg_abi(): number;
  kg_input(length: number, input: number, pixels: number, frames: number, working: number): number;
  kg_decode(handle: number, still: number): number;
  kg_next(handle: number): number;
  kg_encoder(
    width: number, height: number, repeat: number, alpha: number, dither: number,
    pixels: number, frames: number, working: number, output: number, stillLength: number,
  ): number;
  kg_frame(handle: number, length: number): number;
  kg_write(handle: number, delay: number): number;
  kg_finish(handle: number): number;
  kg_close(handle: number): void;
}

const NONE = 0xffff_ffff;
const STILL = NONE - 1;
const errors: readonly ErrorCode[] = [
  "invalid_argument", "invalid_data", "unexpected_eof", "unsupported",
  "animated_input", "limit_exceeded", "allocation_failed", "invalid_state", "io",
];

function fail(code: ErrorCode, offset: number | null = null): never {
  const at = offset === null ? "" : ` at GIF byte ${offset}`;
  throw new KomaGifError(code, `KomaGIF ${code.replaceAll("_", " ")}${at}`, offset);
}

function allocate<T>(create: () => T): T {
  try {
    return create();
  } catch (error) {
    if (error instanceof RangeError) fail("allocation_failed");
    throw error;
  }
}

function checkInteger(value: number, min: number, max: number): number {
  if (!Number.isInteger(value) || value < min || value > max) fail("invalid_argument");
  return value;
}

function checkObject(value: object): void {
  if (!value || typeof value !== "object" || Array.isArray(value)) fail("invalid_argument");
}

// Zero is an internal sentinel for defaults, never a valid explicit limit.
function limits(options: LimitOptions = {}) {
  checkObject(options);
  const read = (n?: number) => n === undefined ? 0 : checkInteger(n, 1, NONE);
  return {
    input: read(options.maxInputBytes),
    pixels: read(options.maxPixels),
    frames: read(options.maxFrames),
    working: read(options.maxWorkingBytes),
    output: read(options.maxOutputBytes),
  };
}

// An iframe has its own constructors. Intrinsic getters check the actual
// buffer/view type across realms, even when Symbol.toStringTag is overridden.
const typedArrayName = Object.getOwnPropertyDescriptor(
  Object.getPrototypeOf(Uint8Array.prototype), Symbol.toStringTag,
)!.get!;
const bufferLength = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "byteLength")!.get!;

function isArrayBuffer(value: unknown): value is ArrayBuffer {
  try {
    bufferLength.call(value);
    return true;
  } catch {
    return false;
  }
}

function isUint8Array(value: unknown): value is Uint8Array {
  return typedArrayName.call(value) === "Uint8Array";
}

function checkBytes(view: RgbaInput, kind: "bytes" | "rgba"): number {
  if (!isUint8Array(view) && !(kind === "rgba" && typedArrayName.call(view) === "Uint8ClampedArray")) {
    fail("invalid_argument");
  }
  const length = view.byteLength;
  // Empty, detached and out-of-bounds views all report length zero. This
  // intrinsic checks the view itself without reading bytes or copying it.
  if (length === 0) {
    try {
      Uint8Array.prototype.values.call(view);
    } catch {
      fail("invalid_argument");
    }
  }
  if (length > NONE) {
    // u32::MAX cannot be an RGBA length (multiple of four). This preserves
    // Rust's dimension and frame limit checks without wrapping at 4 GiB.
    if (kind === "rgba") return NONE;
    fail("limit_exceeded");
  }
  return length;
}

function delayCs(ms: number): number {
  if (!Number.isFinite(ms) || ms < 0 || ms > 655350) fail("invalid_argument");
  return ms === 0 ? 0 : Math.max(1, Math.floor(ms / 10 + 0.5));
}

async function compile(input: WebAssembly.Module | Uint8Array | ArrayBuffer) {
  if (isUint8Array(input)) {
    checkBytes(input, "bytes");
    // Shared memory is not an allowed WebAssembly.compile BufferSource.
    const bytes = isArrayBuffer(input.buffer)
      ? new Uint8Array(input.buffer, input.byteOffset, input.byteLength)
      : allocate(() => new Uint8Array(input));
    return WebAssembly.compile(bytes);
  }
  if (isArrayBuffer(input)) {
    let bytes: Uint8Array<ArrayBuffer>;
    try {
      bytes = new Uint8Array(input);
    } catch {
      fail("invalid_argument");
    }
    return WebAssembly.compile(bytes);
  }
  try {
    WebAssembly.Module.exports(input);
  } catch {
    fail("invalid_argument");
  }
  return input;
}

export async function createKomaGif(
  wasm: WebAssembly.Module | Uint8Array | ArrayBuffer,
): Promise<KomaGif> {
  const instance = await WebAssembly.instantiate(await compile(wasm));
  const abi = instance.exports as unknown as Abi;
  if (!(abi.memory instanceof WebAssembly.Memory) || abi.kg_abi?.() !== 1) {
    fail("unsupported");
  }

  // A trap can leave allocator or codec state unusable. Don't call back into
  // that instance during cleanup. Ordinary codec errors affect one handle.
  let broken = false;
  function invoke<T>(fn: () => T): T {
    if (broken) fail("invalid_state");
    try {
      return fn();
    } catch (error) {
      broken = true;
      throw error;
    }
  }

  function call(fn: () => number) {
    const address = invoke(fn);
    const words = new Uint32Array(abi.memory.buffer, address >>> 0, 13);
    const error = words[0]!;
    if (error !== 0) {
      fail(errors[error - 1] ?? "invalid_state", words[1] === NONE ? null : words[1]!);
    }
    return {
      id: words[2]!,
      ptr: words[3]!,
      length: words[4]!,
      width: words[5]!,
      height: words[6]!,
      frameCount: words[7]!,
      loopCount: words[8] === NONE ? null : words[8]!,
      durationMs: (words[9]! + words[10]! * 0x1_0000_0000) * 10,
      zeroDelayFrames: words[11]!,
      delayMs: words[12]! * 10,
    };
  }

  type Reply = ReturnType<typeof call>;

  function buffer(reply: Reply) {
    return new Uint8Array(abi.memory.buffer, reply.ptr, reply.length);
  }

  function pixels(reply: Reply) {
    return allocate(() => new Uint8ClampedArray(buffer(reply)));
  }

  function output(reply: Reply) {
    return allocate(() => new Uint8Array(buffer(reply)));
  }

  function session(id: number) {
    let closed = false;
    function close() {
      if (closed) return;
      closed = true;
      if (!broken) invoke(() => abi.kg_close(id));
    }
    function run<T>(operation: () => T): T {
      if (closed || broken) fail("invalid_state");
      try {
        return operation();
      } catch (error) {
        close();
        throw error;
      }
    }
    return { id, close, run };
  }

  function openInput(input: Uint8Array, options?: LimitOptions) {
    if (broken) fail("invalid_state");
    const l = limits(options);
    const length = checkBytes(input, "bytes");
    const reply = call(() => abi.kg_input(length, l.input, l.pixels, l.frames, l.working));
    const handle = session(reply.id);
    handle.run(() => buffer(reply).set(input));
    return handle;
  }

  function openOutput(
    width: number, height: number, options: AnimationOptions, still: { rgba: RgbaInput } | null,
  ) {
    if (broken) fail("invalid_state");
    checkInteger(width, 1, 65535);
    checkInteger(height, 1, 65535);
    checkObject(options);
    const { alphaThreshold, dither } = options;
    const alpha = alphaThreshold === undefined ? NONE : checkInteger(alphaThreshold, 0, 255);
    if (dither !== undefined && dither !== "none" && dither !== "floyd-steinberg") {
      fail("invalid_argument");
    }
    const mode = dither === undefined ? NONE : dither === "none" ? 0 : 1;
    const count = still ? null : options.loopCount;
    const repeat = still ? STILL : count == null ? NONE : checkInteger(count, 0, 65535);
    const l = limits(options.limits);
    const length = still ? checkBytes(still.rgba, "rgba") : 0;
    const reply = call(() => abi.kg_encoder(
      width, height, repeat, alpha, mode, l.pixels, l.frames, l.working, l.output, length,
    ));
    const handle = session(reply.id);
    if (still) handle.run(() => buffer(reply).set(still.rgba));
    return { ...handle, initialBytes: reply.length };
  }

  return {
    decodeStill(input, options) {
      const handle = openInput(input, options);
      try {
        const image = call(() => abi.kg_decode(handle.id, 1));
        return { width: image.width, height: image.height, rgba: pixels(image) };
      } finally {
        handle.close();
      }
    },

    decoder(input, options): Decoder {
      const handle = openInput(input, options);
      return handle.run(() => {
        const meta = call(() => abi.kg_decode(handle.id, 0));
        const info: GifInfo = Object.freeze({
          width: meta.width,
          height: meta.height,
          frameCount: meta.frameCount,
          loopCount: meta.loopCount,
          durationMs: meta.durationMs,
          zeroDelayFrames: meta.zeroDelayFrames,
        });
        return {
          info,
          nextFrame() {
            return handle.run(() => {
              const frame = call(() => abi.kg_next(handle.id));
              if (frame.length === 0) return null;
              return { rgba: pixels(frame), delayMs: frame.delayMs };
            });
          },
          close: handle.close,
        };
      });
    },

    encodeStill(width, height, rgba, options: EncodeOptions = {}) {
      const handle = openOutput(width, height, options, { rgba });
      try {
        return output(call(() => abi.kg_write(handle.id, 0)));
      } finally {
        handle.close();
      }
    },

    encoder(width, height, options = {}): Encoder {
      const handle = openOutput(width, height, options, null);
      let bytes = handle.initialBytes;
      return {
        get outputBytes() { return bytes; },
        writeFrame(rgba, delayMs) {
          handle.run(() => {
            const delay = delayCs(delayMs);
            const length = checkBytes(rgba, "rgba");
            const target = call(() => abi.kg_frame(handle.id, length));
            buffer(target).set(rgba);
            bytes = call(() => abi.kg_write(handle.id, delay)).length;
          });
        },
        finish() {
          return handle.run(() => {
            const result = output(call(() => abi.kg_finish(handle.id)));
            handle.close();
            bytes = result.byteLength;
            return result;
          });
        },
        close: handle.close,
      };
    },
  };
}
