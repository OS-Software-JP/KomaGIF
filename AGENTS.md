# KomaGIF 開発ガイド

このリポジトリ全体に適用する。KomaGIF は静止画とアニメーションを扱う GIF 専用のコーデック。Rust と WebAssembly で同じ実装を使う。コーデックは Rust 標準ライブラリだけで実装し、Web 版にも実行時の外部依存を追加しない。

## 変更する場所

- **Rust** — 公開 API は `src/lib.rs` から再エクスポートする。GIF の処理は `src/` に集約する。対応する最低 Rust バージョンは [Cargo.toml](Cargo.toml) の `rust-version`（現在 1.88）に合わせる。
- **Web** — `src/wasm.rs` は内部用の WASM インターフェース、`web/index.ts` は JS 向けの実装。[公開型定義](docs/komagif.d.ts) は手書きで配布物にコピーされる。型の変更時は `web/typecheck.ts` も確認する。
- **ドキュメント** — 挙動は [仕様書](docs/spec.md)、呼び出し方とエラーは [公開 API](docs/api.md)、処理の分担は [内部設計](docs/architecture.md) を参照する。利用方法が変わったら [英語 README](README.md) と [日本語 README](README.ja.md) の説明とコード例をそろえる。

## 互換性を守るための注意点

- 圧縮入力は全体を受け取り、合成済みの画面を 1 枚ずつ返す。全フレームの RGBA をコーデック内に蓄積しない。初期画面と disposal 2 の消去領域は透明にする。
- 表示時間は Rust では 10 ms 単位、Web ではミリ秒。表示時間 0 と、ループ指定なし・無限・有限の区別を保つ。再生時の補正はアプリ側で行う。
- 入力に由来するサイズは確保や WASM へのコピー前に検査する。`src/limits.rs` と [エラーの優先順位](docs/api.md#エラーの優先順位) を確認する。例えば `decode_still` は 2 枚目の画像記述子がそろうと、`max_frames = 1` でも `AnimatedInput` を返す。
- 書き出しは `finish()` で完了する。Web 版のデコーダとエンコーダは、途中終了時も `finally` で `close()` を呼ぶ。WASM 呼び出しをまたいで `memory.buffer` のビューを使い回さない。
- 不具合修正には該当する層の回帰テストを加える。GIF の互換性は、自前の往復に加え、既知の入力と期待画素・表示時間・エラー種別を照合する。`tests/compat.rs` と `tests/fixtures/` が参考になる。

## 変更に応じた検証

リポジトリ直下で実行する。全検査の構成は [CI](.github/workflows/ci.yml) を参照。文書だけの変更では、変更したリンク、例、コマンドの整合性を確認する。

### Rust

```sh
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked
cargo doc --locked --no-deps
```

### コーデック本体・WASM・Web API

Node.js 24 と `wasm32-unknown-unknown` を使う。ターゲットが未導入なら `rustup target add wasm32-unknown-unknown` を実行する。

```sh
cargo clippy --locked --target wasm32-unknown-unknown --features wasm-api -- -D warnings
node web/build.mjs
node --test web/index.test.mjs
npm exec --yes --package=typescript@5.9.3 -- tsc -p web/tsconfig.json
```

Web テストは `target/web/` を読み込むため、変更後に再ビルドする。通常の `cargo test` が省略するネイティブ版と WASM 版のバイト比較もここで実行する。ビルドは型注釈を除去するだけなので、型検査は別途実行する。

### 配布物

名前・バージョン・ライセンスは `Cargo.toml` で管理する。上記の通常ビルドでローカル用の `target/web/` を生成してから、配布用の `target/npm/` を作り、両方を検査する。

```sh
cargo package --locked
node web/build.mjs --package
node --test web/package.test.mjs
```

作業中の変更を含む場合の手順は [配布物の検証と公開手順](docs/release.md) を参照。[ZeroBG との結合検証](integration/zerobg/README.md) は専用の開発環境を使う任意の追加検証。

## Git と公開

- `target/` の生成物は直接編集しない。ローカル専用のファイル、認証情報、個人のパスや未発表の計画をコミットや配布物に含めない。
- GitHub の公開範囲の変更、タグ作成、crates.io・npm への公開はそれぞれ独立した操作。明示的に依頼されたものだけを実行する。配布物の検証に公開ワークフローは使わない。
