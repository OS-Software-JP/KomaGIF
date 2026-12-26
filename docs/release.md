# KomaGIF の配布物の検証と公開手順

Rust クレートと npm パッケージの名前・バージョン・ライセンスは [Cargo.toml](../Cargo.toml) で管理します。初版は両方とも `komagif` の `0.1.0`、ライセンスは [MIT](../LICENSE) です。GitHub の公開設定と、両レジストリへの登録はそれぞれ独立した操作です。

## 公開せずに検証する

[日本語 README の開発手順](../README.ja.md#開発)に加えて、リポジトリのルートで次を実行します。Rust stable、`wasm32-unknown-unknown` ターゲット、Node.js 24 と npm を使います。

```sh
cargo package --locked --list
cargo package --locked
node web/build.mjs
node web/build.mjs --package
node --test web/package.test.mjs
npm pack ./target/npm --dry-run --ignore-scripts
```

- Cargo は `target/package/` にアーカイブを作り、展開してビルドします。作業中の変更を含めてローカル検証するときだけ `cargo package` に `--allow-dirty` を付けます。Rust ソース、テストと小さな GIF、ネイティブ版と Web 版を比較するためのビルド用ファイル、README、LICENSE が対象です。
- `target/web/` はローカル用で `private: true` のままです。`--package` で作る `target/npm/` だけが配布用です。テストは実際の tarball を一時ディレクトリにオフラインでインストールし、ES モジュールの読み込み、WASM の初期化、静止画と透過アニメーションの往復を確認します。
- npm の内容は `package.json`、`index.js`、`index.d.ts`、`komagif.wasm`、`README.md`、`LICENSE` の 6 ファイルです。余分なファイルがあるとビルドは停止します。原因を確認し、配布用ディレクトリの外に移してから再実行します。

[CI](../.github/workflows/ci.yml) は `main` への push、プルリクエスト、手動実行で検証だけを行います。Windows で最低対応版の Rust 1.88 を検査し、Linux で stable 版を使って展開したクレートのオフラインテスト、型検査、Rust と WASM の出力比較も実行します。タグを作ってもパッケージは公開されません。

## GitHub で公開する前の確認

リポジトリ所有者が [英語版](../README.md) と [日本語版](../README.ja.md) の利用例とリンクを確認します。公開するブランチとタグについて、過去のファイルやコミットの作成者・コミッターのメールアドレスも確認します。GitHub の公開範囲を変更しても、パッケージは自動では公開されません。

## パッケージの初回公開

以下は実際に配布物を公開する操作です。GitHub リポジトリの公開後、各レジストリへの公開を決めてから進めます。

1. 両レジストリでパッケージ名の空き状況を再確認します。公開する `main` のコミットで CI が成功していること、作業ツリーがクリーンなことを確認し、上記の配布物を作り直します。
2. [crates.io の公開ガイド](https://doc.rust-lang.org/cargo/reference/publishing.html)に従ってメールを確認し、初回公開の権限を持つトークンで認証します。リポジトリのルートから `cargo publish --locked --registry crates-io` を実行します。
3. [npm の公開ガイド](https://docs.npmjs.com/creating-and-publishing-unscoped-public-packages/)に従い、2 要素認証を有効にしたアカウントでログインします。`target/npm/` に移動し、`npm publish --access public --ignore-scripts` を実行します。
4. 別の空のプロジェクトから `cargo add komagif` と `npm install komagif` をそれぞれ試し、README の例が動くことを確認します。初回用のトークンは不要になったら失効させます。

## 2 回目以降の更新

初回公開後は [crates.io](https://crates.io/docs/trusted-publishing) と [npm](https://docs.npmjs.com/trusted-publishers/) で GitHub Actions の Trusted Publishing を設定します。リポジトリに長期トークンを登録する必要はありません。

| 設定項目 | 値 |
| --- | --- |
| GitHub の所有者 | `OS-Software-JP` |
| リポジトリ | `KomaGIF` |
| ワークフローのファイル名 | `publish.yml` |
| GitHub Environment | `release` |

GitHub の `release` 環境ではデプロイ可能なブランチを `main` に制限し、必要に応じて承認者を指定します。npm は新規設定から 2 日以内に最初の認証付き公開を成功させる必要があるため、次の更新に合わせて設定します。

1. `Cargo.toml` のバージョンを更新し、`cargo check` で `Cargo.lock` に反映します。両方を同じコミットに含めます。
2. GitHub Actions で [Publish packages](../.github/workflows/publish.yml) を開き、`main` を選びます。`confirm` に対象の名前とバージョン（例 `komagif@0.1.1`）を入力し、`registry` で公開先を指定します。
3. ワークフローは選択したコミットの CI を再実行します。公開ジョブは公開済みの `OS-Software-JP/KomaGIF` の `main` でのみ動作し、入力した名前とバージョンが一致しない場合は配布前に停止します。
4. `both` は crates.io、npm の順で公開します。片方だけ成功した場合は、登録済みのバージョンを各レジストリで確認し、同じコミットから未登録の公開先だけを選んで再実行します。
