# KomaGIF 公開 API

対象は Rust の `komagif` と、同じ処理を WebAssembly 経由で提供する Web 版。両方ともローカルで利用できる。[ビルドと利用方法](../README.ja.md)、[TypeScript 型定義](komagif.d.ts)、[内部構成](architecture.md)も参照。

| やりたいこと | Rust | TypeScript |
| --- | --- | --- |
| 静止 GIF を編集用に開く | `decode_still` | `codec.decodeStill` |
| 1 枚の RGBA 画像を保存する | `encode_still` | `codec.encodeStill` |
| 画像の寸法・枚数・時間を調べる | `Decoder::new` → `info()` | `codec.decoder` → `info` |
| 表示順に画面を取り出す | `next_frame()` | `nextFrame()` |
| GIF や動画の処理結果を順に書く | `Encoder::new` → `write_frame` → `finish` | `codec.encoder` → `writeFrame` → `finish` |
| 書き出し中の累積バイト数を調べる | `output_bytes()` | `outputBytes` |

## 1. 両言語に共通の契約

- 画素は左上から行優先の RGBA8。RGB にアルファを乗算せず、行末の余白はなく、長さは `width × height × 4` バイト。幅と高さはそれぞれ 1〜65,535 の整数で、別途リソース上限を適用する。
- 入力は 1 ファイル分の圧縮済みバイト列。逐次デコーダの生成時にブロックの終わりまで走査し、後方のループ拡張も含めてメタデータを確定する。画素の展開は 1 枚ずつ行うので、生成時点で後続の LZW の正しさまでは保証しない。トレーラ欠落、画面外の矩形、余分な画素などの扱いは[入力互換性](spec.md#入力互換性)を参照。
- 1 回の読み出しで返すのは、部分更新を合成した**表示時点の画面全体**。次の表示に備えて画面を消去・復元する前に返す。再生ループを自動で繰り返さず、ファイル内の各画像を 1 回ずつ返す。
- 書き込みには毎回、画面全体の RGBA を渡す。呼び出しを終えた時点でその入力を変更・再利用できる。1 枚の書き込みは 1 フレームに対応し、同じ内容のフレームも勝手に結合しない。

### 表示時間とループ

| 意味 | Rust | TypeScript |
| --- | --- | --- |
| フレームの表示時間 | `delay_cs: u16`（1 単位は 10 ms） | `delayMs: number`（読み出し時は 10 の倍数） |
| 1 周の合計時間 | `duration_cs: u64` | `durationMs: number` |
| ループ拡張なし | `LoopCount::Unspecified` | `null`（書き出し時の省略値） |
| 無限ループ | `LoopCount::Infinite` | `0` |
| 有限のループ指定 | `LoopCount::Finite(NonZeroU16)` | `1`〜`65535` の整数 |

有限値は拡張に記録された数をそのまま受け渡す。初回を含む総再生回数への換算は行わない。時間の合計に繰り返し分を含めない。表示時間 0 は 0 のまま保持し、遅延指定のない画像も 0 として数える。

JS の `writeFrame` は 0〜655,350 ms の有限値を受け付ける。0 は 0、正の値は `max(1, floor(delayMs / 10 + 0.5))` に変換する。例として 1 ms は 1、15 ms は 2、80 ms は 8 となる。一定 FPS の動画で累積誤差を避けたい場合、呼び出し側で開始・終了時刻をそれぞれ 10 ms 単位に丸めて差を渡す。

## 2. Rust

以下は本体を省略したシグネチャ。公開項目はクレートのルートから使う。`Decoder`、`Encoder`、`Error` のフィールドは非公開とする。

- `GifInfo`、`LoopCount`、`Dither`、`ErrorKind`、`Limits`、`EncodeOptions` は `Debug`、`Clone`、`Copy`、`PartialEq`、`Eq` を実装する。
- `Limits` と `EncodeOptions` は `Default` も実装し、必要な項目だけ指定できるようにする。

### 静止画

```rust
pub struct StillImage {
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
}

pub fn decode_still(input: &[u8], limits: Limits) -> Result<StillImage>;
pub fn encode_still(
    width: u16, height: u16, rgba: &[u8], options: EncodeOptions,
) -> Result<Vec<u8>>;
```

`decode_still` は 2 枚目の画像記述子を読み取った時点で走査を打ち切り、`AnimatedInput` を返す。`max_frames = 1` でも結果は変わらない。静止画を編集するアプリが後続のフレームを失ったまま上書きするのを防げる。先頭だけを明示的に取り出すときは `Decoder` を使う。

`encode_still` はループ拡張なし・表示時間 0 で 1 枚を書き出す。読み込み時に省略するプレーンテキストやコメントなどの拡張は再保存時に引き継がれない。

**静止画を開き、左上の 1 画素を透明にして保存する例**

```rust
use komagif::{decode_still, encode_still, EncodeOptions, Limits};

fn edit(input: &[u8]) -> komagif::Result<Vec<u8>> {
    let mut image = decode_still(input, Limits::default())?;
    image.rgba[3] = 0;
    encode_still(image.width, image.height, &image.rgba, EncodeOptions::default())
}
```

### 合成済みフレームの逐次読み出し

```rust
pub enum LoopCount {
    Unspecified,
    Infinite,
    Finite(std::num::NonZeroU16),
}

pub struct GifInfo {
    pub width: u16,
    pub height: u16,
    pub frame_count: u32,
    pub loop_count: LoopCount,
    pub duration_cs: u64,
    pub zero_delay_frames: u32,
}

pub struct FrameRef<'frame> {
    pub rgba: &'frame [u8],
    pub delay_cs: u16,
}

impl<'src> Decoder<'src> {
    pub fn new(input: &'src [u8], limits: Limits) -> Result<Self>;
    pub fn info(&self) -> GifInfo;
    pub fn next_frame(&mut self) -> Result<Option<FrameRef<'_>>>;
}
```

`Decoder` は圧縮入力を借用する。`FrameRef` の画素はデコーダの合成バッファを借用するため、参照を使用中は次の読み出しに進めない。編集や保持が必要な場合だけ `frame.rgba.to_vec()` でコピーする。

### 逐次書き出し

```rust
impl<W: std::io::Write> Encoder<W> {
    pub fn new(
        writer: W, width: u16, height: u16, loop_count: LoopCount,
        options: EncodeOptions,
    ) -> Result<Self>;
    pub fn write_frame(&mut self, rgba: &[u8], delay_cs: u16) -> Result<()>;
    pub fn output_bytes(&self) -> u32;
    pub fn finish(self) -> Result<W>;
}
```

**ループと表示時間を引き継いで再エンコードする例**

```rust
use komagif::{Decoder, Encoder, EncodeOptions, Limits};

fn transcode<W: std::io::Write>(input: &[u8], writer: W) -> komagif::Result<W> {
    let mut decoder = Decoder::new(input, Limits::default())?;
    let info = decoder.info();
    let mut encoder = Encoder::new(
        writer, info.width, info.height, info.loop_count, EncodeOptions::default(),
    )?;
    while let Some(frame) = decoder.next_frame()? {
        encoder.write_frame(frame.rgba, frame.delay_cs)?;
    }
    encoder.finish()
}
```

`output_bytes()` と TS の `outputBytes` は、生成またはフレーム書き込みが最後に成功した時点の GIF 出力バイト数を返す。ヘッダと拡張を含み、まだ書かれていないトレーラ、出力先の既存データ、バッファの空き容量は含まない。書き込み失敗後も直前の成功値を参照できる。TS の `finish()` 成功後はトレーラを含む返却配列の長さに更新する。

出力上限の判定にはトレーラの 1 バイトも含める。例えば上限が 1,000 バイトなら、フレーム書き込み完了時の累積値は最大 999 バイトとなる。

`Vec<u8>` を渡すと `finish()` から完成したバイト列を取得できる。呼び出し側が渡す [`Write`](https://doc.rust-lang.org/std/io/trait.Write.html) のメモリ確保や失敗時の後始末は出力先に依存する。途中で失敗すると、累積値に含まれない書きかけのデータが残り得る。既存ファイルを置き換える場合は `finish` の成功後に行う。

### 設定とエラー

```rust
pub struct EncodeOptions {
    pub alpha_threshold: u8,
    pub dither: Dither,
    pub limits: Limits,
}

#[non_exhaustive]
pub enum Dither { None, FloydSteinberg }

pub struct Limits {
    pub max_input_bytes: u32,
    pub max_pixels: u32,
    pub max_frames: u32,
    pub max_working_bytes: u32,
    pub max_output_bytes: u32,
}

pub type Result<T> = std::result::Result<T, Error>;

#[non_exhaustive]
pub enum ErrorKind {
    InvalidArgument, InvalidData, UnexpectedEof, Unsupported, AnimatedInput,
    LimitExceeded, AllocationFailed, InvalidState, Io,
}

impl Error {
    pub fn kind(&self) -> ErrorKind;
    pub fn offset(&self) -> Option<usize>;
}
```

`Error` は `std::error::Error + Send + Sync + 'static` を満たし、出力先の `std::io::Error` を `source()` でたどれる。`offset` は GIF 入力の先頭から数えた 0 始まりのバイト位置。特定できない場合や入力に関係しない場合は `None`。`UnexpectedEof` では不足した最初のバイトを指し、入力長と同じ値になることがある。例えば `b"GIF89a"` だけを渡すと `Some(6)` になる。

## 3. TypeScript / WebAssembly

Worker ごとに `createKomaGif` で非同期に初期化し、その後の操作は同期とする。引数は `WebAssembly.Module`、`Uint8Array`、`ArrayBuffer` のいずれか。実行時にも種類を検査し、範囲指定されたビューはその範囲だけを使う。型定義の対象は TypeScript 5.7 以降とする。[公開型の一覧](komagif.d.ts)も参照。

**背景除去の結果をフレームごとに書き出す例**

以下では [Web 版のビルド](../README.ja.md#インストール)で生成した `target/web/` をローカルパッケージ `komagif` として参照し、WASM はアプリから配信する。JS と WASM は同じビルドのものを組み合わせる。

```ts
import { createKomaGif, type KomaGif, type RgbaInput } from "komagif";

// Worker の受信処理を同期的に登録できるよう、最初の変換時に初期化する。
let codecPromise: Promise<KomaGif> | undefined;

async function loadCodec() {
  const response = await fetch(new URL("./komagif.wasm", import.meta.url));
  if (!response.ok) throw new Error("KomaGIF の読み込みに失敗しました");
  return createKomaGif(await response.arrayBuffer());
}

function getCodec() {
  codecPromise ??= loadCodec().catch((error) => {
    codecPromise = undefined;
    throw error;
  });
  return codecPromise;
}

export async function removeBackground(
  bytes: Uint8Array,
  infer: (rgba: Uint8ClampedArray<ArrayBuffer>, w: number, h: number) => Promise<RgbaInput>,
  maxOutputBytes: number,
  onProgress: (written: number, total: number, outputBytes: number) => void,
) {
  const codec = await getCodec();
  const decoder = codec.decoder(bytes);
  try {
    const { width, height, loopCount, frameCount } = decoder.info;
    const encoder = codec.encoder(width, height, {
      loopCount: loopCount ?? 0,
      limits: { maxOutputBytes },
    });
    try {
      for (let i = 0; ; i++) {
        const frame = decoder.nextFrame();
        if (frame === null) break;
        const rgba = await infer(frame.rgba, width, height);
        encoder.writeFrame(rgba, frame.delayMs || 100);
        onProgress(i + 1, frameCount, encoder.outputBytes);
      }
      return encoder.finish();
    } finally {
      encoder.close();
    }
  } finally {
    decoder.close();
  }
}
```

例では [ZeroBG の検証事例](../integration/zerobg/README.md)に合わせ、ループ指定なしを無限、表示時間 0 を 100 ms に補正している。元の値を保つ場合は `loopCount` と `frame.delayMs` をそのまま渡す。`onProgress` で上限への接近を通知できる。残りの画像の圧縮率は変化するため、最終サイズの予測は目安になる。Worker の分担は[内部構成](architecture.md)を参照。

`getCodec()` は初期化中の Promise を共有し、初期化が失敗した場合だけ破棄する。次の呼び出しで読み込みを再試行できる。初期化後に WASM トラップが発生した場合は、Worker を作り直すか、無効になったインスタンスを破棄して再初期化する。

- 入力ビューの `byteOffset` と `byteLength` が示す範囲だけをコピーする。呼び出し中は共有メモリも含めて入力を書き換えない。デコーダ生成後に元の圧縮入力を、`writeFrame` 後に元の画素を再利用してよい。
- `nextFrame` と `decodeStill` の画素、`finish` と `encodeStill` の結果は JS が所有する独立した配列。後続の操作や `close` で内容は変わらず、`ImageData`、`Blob`、Worker 転送に使える。
- コーデックのエラーは `KomaGifError` を送出する。`code` は Rust の `ErrorKind` と対応するスネークケース、`offset` は位置または `null`。テスト用の生成や `InstanceType<typeof KomaGifError>` の利用に対応するため、コンストラクタを公開する。
- 初期化時の引数違反は `invalid_argument`、WASM のコンパイル・リンク失敗は元の例外で Promise を拒否する。初期化後の予期しない WASM トラップは元の例外を再送出し、同じインスタンスの全ハンドルを無効化する。復旧には `createKomaGif` を再実行する。

## 4. 既定値と終了条件

以下は 0.1.0 の既定値。TS の設定名はキャメルケースで、省略または `undefined` の項目ごとに Rust と同じ既定値を適用する。`Limits` は全項目がそろった値を表し、API に渡す `LimitOptions` では上書きしたい項目だけを指定できる。`exactOptionalPropertyTypes` が有効な場合も同じ扱いになる。

| 設定 | 既定値 | 意味 |
| --- | ---: | --- |
| `alpha_threshold` | 127 | アルファが閾値以下なら透明、それ以外は不透明 |
| `dither` | `FloydSteinberg` | 減色が必要な画像に適用。TS では `"floyd-steinberg"` または `"none"` |
| `max_input_bytes` | 128 MiB | 圧縮入力全体の長さ |
| `max_pixels` | 40,000,000 | 論理画面およびクリッピング前の各画像矩形の画素数 |
| `max_frames` | 10,000 | 1 ファイルの画像数 |
| `max_working_bytes` | 512 MiB | デコーダまたはエンコーダ 1 個の内部作業バッファの合計 |
| `max_output_bytes` | 256 MiB | ヘッダからトレーラまでの GIF 出力バイト数 |

各上限は 1〜4,294,967,295 の整数、`alphaThreshold` は 0〜255 の整数で、境界値を含む。MiB は 1,048,576 バイト。呼び出し側の入力・出力、保持した画像、WASM 入出力のコピーは内部作業量に含めない。プロセス全体の使用量を保証する値ではない。

内部バッファの計上には対象環境の型のサイズを使う。`max_working_bytes` を必要量ぎりぎりに設定すると、同じ画像と設定でも 64 ビットのネイティブ版と wasm32 で上限判定が異なる場合がある。

### Web 版の出力とメモリ

`maxOutputBytes` は許容する GIF の長さを指定する。既定の 256 MiB は、1 枚あたり平均 0.5 MiB なら 30 fps で約 17 秒分に相当する。上限を引き上げても、その容量を確保できる保証はない。

Web 版は圧縮出力全体を WASM 内の連続した `Vec<u8>` に保持する。wasm32 ではこの配列の長さは最大 `isize::MAX`（2 GiB − 1 バイト）。拡張時に新旧のバッファが一時的に共存することがあり、`finish()` や `encodeStill()` の返却時には JS 側にも出力全体のコピーが必要になる。実際に書き出せるサイズは利用環境や同時に保持するデータ量によって変わる。

設定上限や配列の長さの上限を超えると `limit_exceeded`、メモリ確保の失敗を検出すると `allocation_failed` になる。失敗後に途中までの GIF は取り出せない。変換中は `outputBytes` を確認し、必要に応じて解像度やフレーム数を減らして新しいエンコーダでやり直す。圧縮出力を分割して受け取る機能は将来の検討項目とする。

### エラーの優先順位

Rust と TS は同じ順序で判定する。各段階で最初に検出したエラーを返し、後続の入力を調べて上書きしない。

1. ハンドルを使う入出力はまず状態を確認する。解放後・失敗後・`finish` 後なら `InvalidState`。正常に読み終えたデコーダは解放されるまで終端を返し続ける。
2. 引数の型、設定値の範囲、出力寸法、表示時間を確認する。不正なら `InvalidArgument`。
3. 圧縮 GIF の入力バイト数、指定寸法の画素数と実行環境で表現できるサイズ、書き込み枚数の上限を確認する。超過時は `LimitExceeded`。その後、RGBA の長さが計算値と異なれば `InvalidArgument`。例えば 1 × 1 に 4 GiB の RGBA ビューを渡すと `invalid_argument` になる。ここまでを WASM 側の入力確保・コピー前に行う。
4. 読み込みはファイルの出現順に構造と上限を検査し、画素展開は構造走査後に行う。静止画 API では 2 枚目の画像記述子がそろった時点で `AnimatedInput` を返し、2 枚目の枚数上限や後続データは検査しない。そこまでの切断や上限超過は先に返す。

例えば、解放済みの `writeFrame` に負の時間を渡しても `invalid_state`。既定の上限で `encode_still(65535, 65535, &[], options)` は `LimitExceeded`、`encode_still(1, 1, &[], options)` は `InvalidArgument` となる。読み込み時は[静止画と逐次デコーダの比較例](spec.md#同じ入力でエラーの境界を確かめる)を参照。

### 終了・失敗後の操作

JavaScript では、開いたデコーダとエンコーダをそれぞれ `try` / `finally` で囲み、`finally` で `close()` を呼ぶ。特にメタデータだけを参照した場合や、先頭の 1 枚だけ読み取って中断した場合は、JavaScript の参照が消えても WASM 内のハンドルは自動で解放されない。

| 操作・状況 | 契約 |
| --- | --- |
| 正常な読み出し終了 | Rust は `Ok(None)`、TS は `null`。再度呼んでも同じ結果 |
| 読み込み中の切断・破損 | 必要なブロックの途中で切れたら `UnexpectedEof`。不正な構造や辞書参照は `InvalidData`。[入力互換性](spec.md#入力互換性)の許容条件を適用する |
| 引数違反 | 書き出し時の寸法 0、RGBA 長の不一致、範囲外や非整数の設定値は `InvalidArgument`。JS で暗黙の切り詰めをしない |
| リソース不足 | 設定上限または実行環境で表現できるサイズを超えたら `LimitExceeded`。確保の失敗を検出したら `AllocationFailed` |
| `finish` | 1 枚以上の書き込み後にトレーラを一度書き、出力をフラッシュして終了。0 枚は `InvalidState`、出力先の書き込み・フラッシュ失敗は `Io` |
| 処理失敗後 | 読み出し・書き込み・終了に失敗したハンドルは再開不可。以後の入出力は `InvalidState`。通常のエラーは他のハンドルに影響しない。Rust の `finish` は成否ともに所有権を消費する |
| メタデータ参照 | TS の `decoder.info` と `encoder.outputBytes` は JS に値を保持し、正常終了・失敗・解放後も参照できる |
| 中断・解放 | Rust のドロップと JS の `close()` では GIF を完成させない。JS の `close()` は何度呼んでもよい。`finish` 後または解放後の入出力は `InvalidState` |
