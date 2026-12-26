// KomaGIF の公開 API（TypeScript 5.7 以降）。

/** 呼び出し中は別のスレッドからも書き換えない。 */
export type RgbaInput = Uint8Array | Uint8ClampedArray;

/** null はループ拡張なし、0 は無限、1〜65535 は拡張に記録する値。 */
export type LoopCount = number | null;

/** 各値は 1〜4,294,967,295 の整数。 */
export interface Limits {
  maxInputBytes: number;
  /** 論理画面とクリッピング前の各画像矩形に適用する。 */
  maxPixels: number;
  maxFrames: number;
  /** ハンドル単位の作業領域。入出力のコピーは含まない。 */
  maxWorkingBytes: number;
  /** ヘッダとトレーラを含む GIF 全体の上限。 */
  maxOutputBytes: number;
}

/** 省略または undefined の項目には既定の上限を使う。 */
export type LimitOptions = { [K in keyof Limits]?: Limits[K] | undefined };

export interface EncodeOptions {
  /** 0〜255 の整数。この値以下のアルファは透明になる。 */
  alphaThreshold?: number | undefined;
  dither?: "none" | "floyd-steinberg" | undefined;
  limits?: LimitOptions | undefined;
}

export interface AnimationOptions extends EncodeOptions {
  loopCount?: LoopCount | undefined;
}

export interface GifInfo {
  readonly width: number;
  readonly height: number;
  readonly frameCount: number;
  readonly loopCount: LoopCount;
  /** 1 周分。表示時間 0 の補正は含まない。 */
  readonly durationMs: number;
  readonly zeroDelayFrames: number;
}

export interface StillImage {
  readonly width: number;
  readonly height: number;
  readonly rgba: Uint8ClampedArray<ArrayBuffer>;
}

export interface GifFrame {
  /** 論理画面全体のコピー。Worker 間で buffer を転送できる。 */
  readonly rgba: Uint8ClampedArray<ArrayBuffer>;
  readonly delayMs: number;
}

export interface Decoder {
  /** 生成時に確定した不変の値。close 後も参照できる。 */
  readonly info: GifInfo;
  /** ファイル内の全画像を一度ずつ返した後は null。 */
  nextFrame(): GifFrame | null;
  /** WASM 内のハンドルを解放する。途中で読み出しをやめる場合も finally で呼ぶ。複数回呼んでもよい。 */
  close(): void;
}

export interface Encoder {
  /** 最後に成功した操作までの累積出力バイト数。finish 後はトレーラを含み、close 後も参照できる。 */
  readonly outputBytes: number;
  /** 画面全体と表示時間（0〜655,350 ms）を渡す。 */
  writeFrame(rgba: RgbaInput, delayMs: number): void;
  /** 1 枚以上書いた後に一度だけ呼ぶ。返却値は JS が所有する。 */
  finish(): Uint8Array<ArrayBuffer>;
  /** 未完了の出力を破棄し、WASM 内のハンドルを解放する。finally で呼ぶ。finish 後も呼べる。 */
  close(): void;
}

export interface KomaGif {
  /** 2 枚目の画像記述子を読み取ったら maxFrames の判定に先立ち animated_input エラー。 */
  decodeStill(input: Uint8Array, limits?: LimitOptions): StillImage;
  encodeStill(
    width: number,
    height: number,
    rgba: RgbaInput,
    options?: EncodeOptions,
  ): Uint8Array<ArrayBuffer>;
  decoder(input: Uint8Array, limits?: LimitOptions): Decoder;
  encoder(width: number, height: number, options?: AnimationOptions): Encoder;
}

export type ErrorCode =
  | "invalid_argument"
  | "invalid_data"
  | "unexpected_eof"
  | "unsupported"
  | "animated_input"
  | "limit_exceeded"
  | "allocation_failed"
  | "invalid_state"
  | "io";

export class KomaGifError extends Error {
  constructor(code: ErrorCode, message: string, offset?: number | null);
  readonly code: ErrorCode;
  /** GIF 入力の先頭を 0 としたバイト位置。unexpected_eof では入力長と等しい場合がある。該当しなければ null。 */
  readonly offset: number | null;
}

/** ビューは指定範囲だけを使用する。予期しない WASM トラップ後は再初期化が必要。 */
export function createKomaGif(
  wasm: WebAssembly.Module | Uint8Array | ArrayBuffer,
): Promise<KomaGif>;
