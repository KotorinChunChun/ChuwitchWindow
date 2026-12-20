# ChuwitchWindow 配布・公開手順

ChuwitchWindow を配布するときはこの手順に従う。ビルド、配布物の生成、外部公開、署名はそれぞれ別の工程とする。外部公開、Git タグ、マージ、署名はユーザーの明示指示がある場合だけ実施する。

## 前提

- Windows 10 / 11
- Node.js 18 以上と npm
- Rust と Cargo
- Tauri 2 の Windows 向け前提（Visual Studio Build Tools、WebView2 等）
- PowerShell 7 以降（`pwsh`）
- GitHub 公開を行う場合だけ GitHub CLI と認証済みアカウント

## バージョン更新

KotorinToys対応のセットアップは、フロントエンドのビルド後に `cargo build --locked --manifest-path src-tauri/Cargo.toml --features custom-protocol --release` で実行ファイルを作成し、検証済みのInno Setupコンパイラーを指定して `dev/scripts/package-release-ChuwitchWindow-managed.ps1` で生成する。出力先には対象版の `dev/history/vX.Y.Z/logs/<実行識別子>/` 内の未作成フォルダーを指定する。公開する資産はセットアップ、製品別配布台帳、SHA-256一覧の3点とする。

次の 3 ファイルのバージョンを同じ値へ更新する。

1. `package.json`
2. `src-tauri/Cargo.toml`
3. `src-tauri/tauri.conf.json`

次の補助スクリプトで更新し、差分を照合する。

```powershell
pwsh -File .\dev\scripts\update-ChuwitchWindow-version.ps1 -NewVersion "0.2.2"
```

このスクリプトは 3 ファイルを更新した後、`npm install --package-lock-only --ignore-scripts` で `package-lock.json` を整合させる。

## 検証と Release ビルド

プロジェクトルートで実行する。

```powershell
pwsh -NoProfile -Command "npm ci"
pwsh -NoProfile -Command "npm test"
pwsh -NoProfile -Command "cargo test --manifest-path src-tauri/Cargo.toml"
pwsh -NoProfile -Command "npm run tauri build"
```

主な成果物:

- 実行ファイル: `src-tauri/target/release/chuwitchwindow.exe`
- NSIS インストーラ: `src-tauri/target/release/bundle/nsis/`

成果物のローカル控えは `release/` に置く。`release/` は Git 対象外である。

## ZIP 版の生成

Release ビルド済みの `chuwitchwindow.exe` と `README.md` を一時ディレクトリへコピーし、`release/ChuwitchWindow_vX.Y.Z.zip` として圧縮する。生成だけを自動化する場合、スクリプト名は `dev/scripts/package-ChuwitchWindow-zip.ps1` とし、外部公開処理を含めない。

## 外部公開

単体版のNSISは `ChuwitchWindow-Standalone-<版>-Setup.exe` で公開する。KotorinToys管理用の `ChuwitchWindow-<版>-setup.exe` とは区別し、管理用の台帳に単体版を登録しない。両方を配布する場合、Assetsの表示名と本文にも用途を明記する。

ユーザーが公開を明示した場合、KotorinToys対応版は検証済みのInnoセットアップ、製品別配布台帳、SHA-256一覧をGitHub Releasesへ登録する。タグは `vMAJOR.MINOR.PATCH` とする。公開後はKotorinToysの配布一覧へ反映し、公開元からの取得と照合を確認する。生成またはアップロードの一部が失敗した場合、全体を成功扱いにしない。

ZIPとNSISによる従来の配布には `dev/scripts/publish-release-ChuwitchWindow-all.ps1` を使う。Releaseビルド、ZIPとNSISの生成、GitHub公開の順に実行する。公開前の確認に `y` と回答した場合だけ続行し、成果物生成または公開に失敗した場合は非0で終了する。

```powershell
pwsh -File .\dev\scripts\publish-release-ChuwitchWindow-all.ps1
```

既存成果物だけを公開する入口は現時点では存在しない。追加する場合は `publish-exe-ChuwitchWindow-all.ps1` とし、成果物がなければ失敗させ、暗黙にビルドへ切り替えない。

## 署名

本リポジトリの工程では Authenticode 署名を行わない。コード署名は MSI X 側の別工程で扱う。証明書や秘密鍵を本リポジトリへ保存せず、`*.pfx` と `*.p12` は Git 対象外とする。

## リリース後の資料

リリースした事実だけでは版別資料を完成扱いにしない。要求・実装・検証の完了条件を満たした後、`dev/vX.Y.Z-req.md`、`imp.md`、必要な `task.md` と関連資料を `dev/history/vX.Y.Z/` へ移す。未完了事項を切り離す場合は、元資料と引き継ぎ先の双方へ出典とリンクを残す。
