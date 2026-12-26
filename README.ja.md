# KomaGIF

[English](https://github.com/OS-Software-JP/KomaGIF/blob/main/README.md)

KomaGIF（コマジフ）は外部依存ゼロの Rust 製 GIF エンコーダ・デコーダです。GIF87a と GIF89a を読み込み、GIF89a で書き出します。ネイティブアプリと JavaScript で同じ Rust の実装を使えます。

- 静止画を開くときにアニメーションを検出し、意図せず先頭の 1 枚だけで上書きするのを防げます。
- 部分更新を合成した画面全体を RGBA で 1 フレームずつ取得できます。
- 透過アニメーションの書き出しでは、各フレームの表示時間、ループ、メモリ使用量の上限を指定できます。

## インストール

| 環境 | プロジェクトで実行するコマンド | パッケージと API |
| --- | --- | --- |
| Rust 1.88 以降 | `cargo add komagif` | [crates.io](https://crates.io/crates/komagif) · [docs.rs](https://docs.rs/komagif/latest/komagif/) |
| JavaScript / TypeScript | `npm install komagif` | [npm](https://www.npmjs.com/package/komagif) · [TypeScript 型定義](https://github.com/OS-Software-JP/KomaGIF/blob/main/docs/komagif.d.ts) |

npm パッケージには ES モジュール、TypeScript の型定義、ビルド済みの WebAssembly バイナリが含まれます。Rust のインストールは不要です。

## Rust で使う

次の例はそれぞれ、バイナリクレートの `src/main.rs` に保存して `cargo run` で実行できます。

### 静止画

赤と透明の 2 画素を GIF にしてから復号し、赤色と透明度を確認します。

```rust
use komagif::{EncodeOptions, Limits, decode_still, encode_still};

fn main() -> komagif::Result<()> {
    let pixels = [255, 0, 0, 255, 0, 0, 0, 0];
    let gif = encode_still(2, 1, &pixels, EncodeOptions::default())?;
    let image = decode_still(&gif, Limits::default())?;
    assert_eq!(&image.rgba[..4], &pixels[..4]);
    assert_eq!(image.rgba[7], 0);
    Ok(())
}
```

`decode_still` は 2 枚目の画像を検出すると `AnimatedInput` を返します。先頭だけ取り出すときやアニメーションを処理するときは `Decoder::next_frame` を使います。

### アニメーション

赤い画素が左から右へ移動する 2 枚の画像を繰り返し再生します。Rust では表示時間を 10 ms 単位で指定するため、1 枚目は 80 ms、2 枚目は 120 ms です。

```rust
use komagif::{Decoder, EncodeOptions, Encoder, Limits, LoopCount};

fn main() -> komagif::Result<()> {
    let mut writer = Encoder::new(Vec::new(), 2, 1, LoopCount::Infinite, EncodeOptions::default())?;
    writer.write_frame(&[255, 0, 0, 255, 0, 0, 0, 0], 8)?;
    writer.write_frame(&[0, 0, 0, 0, 255, 0, 0, 255], 12)?;
    let gif = writer.finish()?;

    let mut reader = Decoder::new(&gif, Limits::default())?;
    assert_eq!(reader.info().duration_cs, 20);
    while let Some(frame) = reader.next_frame()? {
        println!("{} ms", u32::from(frame.delay_cs) * 10);
    }
    Ok(())
}
```

`Vec::new()` の代わりにファイルなどの `std::io::Write` 実装を渡すと、圧縮したデータを順次書き込めます。最後に `finish()` を呼び、終端を書いて出力先をフラッシュします。

## JavaScript・TypeScript で使う

同梱の `komagif.wasm` で一度初期化したコーデックは、複数の画像で使い回せます。ブラウザでの実行に Node.js や外部パッケージは不要です。

### Node.js

次のコードを `example.mjs` に保存し、Node.js 24 で `node example.mjs` を実行します。パッケージ内の WASM は `komagif/komagif.wasm` から取得できます。

```js
import { readFile } from "node:fs/promises";
import { createKomaGif } from "komagif";

const url = new URL(import.meta.resolve("komagif/komagif.wasm"));
const codec = await createKomaGif(await readFile(url));
const pixels = new Uint8Array([255, 0, 0, 255, 0, 0, 0, 0]);
const gif = codec.encodeStill(2, 1, pixels);
const image = codec.decodeStill(gif);
console.log(image.width, image.height, image.rgba[7]); // 2 1 0
```

続けて次のコードを実行すると、Rust の例と同じ 2 枚のアニメーションを作れます。JavaScript では表示時間を ms 単位で指定します。`loopCount` の `0` は無限ループです。

```js
const encoder = codec.encoder(2, 1, { loopCount: 0 });
try {
  encoder.writeFrame(pixels, 80);
  encoder.writeFrame(new Uint8Array([0, 0, 0, 0, 255, 0, 0, 255]), 120);
  const animation = encoder.finish(); // Uint8Array
  console.log(animation.byteLength);
} finally {
  encoder.close();
}
```

### ブラウザの Worker

`node_modules/komagif/` から `index.js` と `komagif.wasm` をコピーし、次のモジュール Worker（`worker.js`）と同じディレクトリから配信します。受信処理は起動直後に登録します。最初のメッセージで WASM を初期化し、同じ Worker 内で再利用します。読み込みに失敗した場合は次のメッセージで再試行します。

```js
import { createKomaGif } from "./index.js";

let codecPromise;

async function loadCodec() {
  const response = await fetch(new URL("./komagif.wasm", import.meta.url));
  if (!response.ok) throw new Error(`WASM fetch failed (HTTP ${response.status})`);
  return createKomaGif(await response.arrayBuffer());
}

function getCodec() {
  codecPromise ??= loadCodec().catch((error) => {
    codecPromise = undefined;
    throw error;
  });
  return codecPromise;
}

self.onmessage = async ({ data: bytes }) => {
  try {
    const codec = await getCodec();
    const decoder = codec.decoder(bytes);
    try {
      self.postMessage({ info: decoder.info });
      for (;;) {
        const frame = decoder.nextFrame();
        if (frame === null) break;
        self.postMessage({ frame }, [frame.rgba.buffer]);
      }
      self.postMessage({ done: true });
    } finally {
      decoder.close();
    }
  } catch (error) {
    self.postMessage({ error: String(error) });
  }
};
```

次のコードをページ側のモジュールとして `worker.js` と同じディレクトリに置きます。`sample.gif` は HTML ファイルと同じ場所に置いてください。Worker に GIF のバイト列を `Uint8Array` で送ると、画像情報（`data.info`）、各フレーム（`data.frame.rgba` と `data.frame.delayMs`）、完了通知（`data.done`）の順に届きます。この例では 1 件の処理で Worker を終了します。大きなアニメーションでは Worker 内でフレームを処理すると、メインスレッドに未処理の画像がたまるのを防げます。

```js
const response = await fetch("./sample.gif");
if (!response.ok) throw new Error(`GIF fetch failed (HTTP ${response.status})`);
const bytes = new Uint8Array(await response.arrayBuffer());
const worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
worker.onmessage = ({ data }) => {
  console.log(data);
  if (data.done || data.error) worker.terminate();
};
worker.postMessage(bytes, [bytes.buffer]);
```

## 入出力の注意点

- 画素は左上から行優先で、行末に余白のない RGBA8（ストレートアルファ）です。復号したフレームは表示時点の合成済み画面全体です。Rust は借用、JavaScript は転送可能なコピーを返します。
- 表示時間は Rust が 10 ms 単位、JavaScript が ms 単位です。0 の補正は呼び出し側で行います。
- 圧縮済み入力はファイル全体を渡し、1 フレームずつ展開します。Web 版は `finish()` まで圧縮出力を WASM 内に保持し、返却時に JavaScript 側へコピーします。
- JavaScript で開いたデコーダとエンコーダは、`finally` で `close()` を呼んでください。先頭フレームだけ取り出して中断するときなど、JavaScript 側の参照を手放すだけでは WASM 内に作業領域が残ることがあります。
- `maxOutputBytes`（既定 256 MiB）の範囲内でも、メモリ不足で書き出しに失敗することがあります。大きな変換では `outputBytes` で累積出力量を確認してください。[Web 版の出力とメモリ](https://github.com/OS-Software-JP/KomaGIF/blob/main/docs/api.md#web-版の出力とメモリ)に対処方法をまとめています。
- 初期画面は透明です。disposal 2 では前フレームの矩形を透明に戻します。逐次出力では全画面を毎回書き、透明色を常に 1 色予約します。保持できる不透明色は、透過のない静止画で最大 256 色、逐次出力で各フレーム最大 255 色です。

## 開発

Web 版をソースからビルドするには、Rust 1.88 以降と Node.js 24 を使います。KomaGIF リポジトリのルートで次のコマンドを実行してください。`rustup target add` は初回のみ必要です。

```sh
rustup target add wasm32-unknown-unknown
node web/build.mjs
```

ビルド時に `wasm-api` feature が有効になり、`target/web/` に `index.js`、`index.d.ts`、`komagif.wasm`、`package.json` が生成されます。Node.js 組み込みの `stripTypeScriptTypes` を使うため、バージョンによっては実験的機能の警告が表示されます。

手元の変更は、KomaGIF と同じ親ディレクトリにあるプロジェクトから試せます。利用側のプロジェクトで、Rust なら `cargo add --path ../KomaGIF`、JavaScript なら `npm install ../KomaGIF/target/web` を実行します。

### テスト

Web 版をビルドしてから、KomaGIF リポジトリのルートで次のコマンドを実行します。

```sh
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo clippy --locked --target wasm32-unknown-unknown --features wasm-api -- -D warnings
node --test web/index.test.mjs
```

Web 版のテストでは、`wasm-api` の有無による公開関数の違いを検査し、ネイティブ版との比較テストも実行します。ディザあり・なしの両方で、生成した GIF と復号後の RGBA をバイト単位で比較します。この比較は Node.js とビルド済みの Web 版を使うため、通常の `cargo test` ではスキップします。

- **型検査** — TypeScript 5.7 以降の `tsc -p web/tsconfig.json` で実装と配布用の型定義を検査できます。`strict` と `exactOptionalPropertyTypes` を有効にしています。通常のビルドでは型注釈だけを取り除きます。
- **ベンチマーク** — ビルド後に `node web/bench-quantize.mjs` を実行すると、2,040 色を異なる範囲に分布させた 1280 × 720 の画像で、ディザありの `encodeStill` の処理時間を測定します。表示値は予備実行を除く 5 回の中央値（ms）です。引数に同じ内部インターフェースの比較用 `.wasm` ファイルを指定すると、生成した GIF のバイト列が一致することを確認して両方を計測します。

## 資料

- [配布物の検証と公開手順](https://github.com/OS-Software-JP/KomaGIF/blob/main/docs/release.md)では、両パッケージをローカルで確認する方法と公開手順を説明しています。
- [仕様書](https://github.com/OS-Software-JP/KomaGIF/blob/main/docs/spec.md)に、入力互換性、フレーム合成の規則、検証項目をまとめています。
- [公開 API](https://github.com/OS-Software-JP/KomaGIF/blob/main/docs/api.md)に、Rust と TypeScript の利用例、エラー、リソース上限を記載しています。
- [内部モジュール設計](https://github.com/OS-Software-JP/KomaGIF/blob/main/docs/architecture.md)で、データの流れ、メモリ管理、テストの範囲を説明します。
- [ZeroBG での検証事例](https://github.com/OS-Software-JP/KomaGIF/blob/main/integration/zerobg/README.md)では、[InSPyReNet による背景除去](https://github.com/OS-Software-JP/KomaGIF/blob/main/integration/zerobg/README.md#実モデルでの変換)を含め、Chrome で一括デコードと逐次デコードの出力とピークメモリを比較しています。再現には別途、検証時の ZeroBG の開発版とテスト素材が必要です。

## ライセンス

[MIT](https://github.com/OS-Software-JP/KomaGIF/blob/main/LICENSE)
