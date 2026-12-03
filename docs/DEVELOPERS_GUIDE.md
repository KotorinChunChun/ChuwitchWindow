# ChuwitchWindow 開発者ガイド

開発者向けにビルド方法、プロジェクト構成、テスト手順を説明します。必須ルールと資料目録は [AGENTS.md](../AGENTS.md)、配布・公開手順は [dev/RELEASE_RULE.md](../dev/RELEASE_RULE.md) を基準とします。

利用者向けの資料は [README.md](../README.md) と [USERS_GUIDE.md](USERS_GUIDE.md) です。

## 開発手法

スタートアップから常駐するアプリのため Rust を採用し、バイナリのサイズとトレイ常駐時の消費メモリを 10MB 級に抑えています。設定 UI は React です。設定画面を開くと WebView2 が起動し、消費メモリは約 250MB になります。このためスタートアップで起動したときは設定画面を表示せず、設定画面を閉じたときは WebView2 を破棄します。

出荷済み仕様: [v0.1.0-req.md](../dev/history/v0.1.0-req.md)、[v0.2.1-req.md](../dev/history/v0.2.1-req.md)。  
現行リリースの記録は [v0.2.3の要求](../dev/history/v0.2.3/v0.2.3-req.md) と [検証結果](../dev/history/v0.2.3/v0.2.3-imp.md) を参照してください。v0.2.2の設計資料は [要求](../dev/v0.2.2-req.md)、[実装](../dev/v0.2.2-imp.md)、[タスク](../dev/v0.2.2-task.md) にあります。

## ビルド方法

前提: Node.js v18 以上、Rust、Tauri CLI の前提（Visual Studio Build Tools 等）。

```powershell
npm install
npm run tauri dev
npm run tauri build
```

成果物: `src-tauri/target/release/chuwitchwindow.exe`。インストーラは `src-tauri/target/release/bundle/nsis/`。

テスト:

```powershell
npm test
cargo test --manifest-path src-tauri/Cargo.toml
```

フロントは Vitest + jsdom（`src/**/*.test.ts(x)`）。Rust は `#[cfg(test)]` の単体テスト。タイトルバーの判定は非表示の試験ウィンドウで確認する。

### CLIからの自動判定

KotorinToysに収録された開発版では、ChuwitchWindowのディレクトリから `pwsh` で次のように実行できます。`$runLog` には対象版の `dev/history/vX.Y.Z/logs/<実行識別子>/` を指定します。

```powershell
./dev/scripts/test-debug-ChuwitchWindow-all.ps1 -List
./dev/scripts/test-debug-ChuwitchWindow-all.ps1 -Feature Drag -LogDirectory $runLog
./dev/scripts/test-debug-ChuwitchWindow-all.ps1 -Feature Desktop -LogDirectory $runLog
./dev/scripts/test-debug-ChuwitchWindow-all.ps1 -Feature Platform -LogDirectory $runLog
./dev/scripts/test-debug-ChuwitchWindow-all.ps1 -Feature All -LogDirectory $runLog
./dev/scripts/test-debug-ChuwitchWindow-all.ps1 -Feature Runtime -RunningProcessId $appProcessId -LogDirectory $runLog
```

`Drag` はタイトルバー、グループ選定と前面化、吸着、モニター間のXY補正を検証します。`MonitorMovement` と `Arrange` では、仮想の作業領域を使い、実際の試験窓を動かして座標・サイズ・元に戻す処理を検証します。`Runtime` は `--startup` で起動済みの対象PIDについて、管理窓口の応答、設定画面の非表示、配置計画CLIの応答を確認します。`All` に `-RunningProcessId` を指定すると、実行中のアプリの検証も追加できます。

結果はJSONで返し、選んだ試験がすべて通過すると終了コードは `0`、失敗・試験0件・必須ケースの欠落があれば `1` です。`All` は登録済みの自動試験をすべて実行し、`missingCases` に未通過の必須ケースを出します。`isolation` は試験の境界を示します。

- `Drag` はタイトルバーの入力処理から実際の試験窓の移動までを通します。内容領域の中ボタンは捕捉せず、試験窓のメッセージ受信まで確認します。
- `Hotkeys` は押下・解放のイベントをディスパッチ処理に渡し、全割り当ての実行先と、記録中の入力の扱いを確認します。
- `Desktop` は専用の隠し窓へ画面変更通知を送り、連続通知で回収が1回にまとまることを確認します。仮想のモニター構成と専用の実ウィンドウで、固定サイズの保持や、Windowsが先に回収した窓を動かさないことも確認します。トレイと設定画面の制御は試験用の状態、設定画面の操作はフロントエンド試験で確認します。
- `Platform` は隔離したレジストリキーでPATHの登録・照会・解除を実行します。自動起動と管理者昇格は代替のタスクスケジューラと昇格先に要求を渡し、登録・解除の状態や成功・失敗を確認します。

CLIは物理マウス・キーボード、モニター着脱、通知領域のシェル表示、UACダイアログを代替入力や試験用の実装で扱います。利用者のウィンドウ配置、画面構成、タスク登録、ユーザーPATHを使った実機確認とは区別します。

### モニターを外したときのログを確認する

常駐中にモニターを外した時刻を控え、`%LOCALAPPDATA%\kotorichun\chuwitchwindow\data\logs` にある日別ログ `chuwitchwindow.log.YYYY-MM-DD` で `displayTopology` を探します。ファイル名の日付とログの時刻はUTCです。切断前後の各画面について、画面番号、プライマリかどうか、画面全体と作業領域の座標が並びます。同じ `operation` の行を追うと、各ウィンドウの判定理由と移動結果を確認できます。

- `recoverySkipped` は見送りです。ピン留め、除外ルール、現役画面に表示済み、計画後に座標が変化したなどの理由が付きます。
- `recoveryRequested` はWindowsが移動要求を受け付けた時点です。移動前と予定の座標が付きます。
- `recoveryConfirmed` は移動後に読み直した座標とサイズが計画に一致した結果です。`recoveryUnconfirmed` は1秒以内に一致しなかった結果で、読み取れた実座標と理由が付きます。Windowsが要求を拒否した場合は `recoveryRequestFailed` が残ります。

### 2画面の配置計画だけを検証する

製品CLIでは `ChuwitchWindow --dry-run --rotate-cw` や `ChuwitchWindow --dry-run --arrange=grid` で、現在の画面に対する予定をJSONで取得できます。 `moves` には移動先のモニター番号と画面座標、`skipped` には対象外にした理由が入ります。理由は `pinned`（ピン留め）、`excludedRule`（除外ルール）、`outsideOperation`（範囲外）、`fixedSize`（整列時の固定サイズ）、`noDestination`（画面なし）です。無効な指定は終了コード2です。

ChuwitchWindowのディレクトリから、既存のCargo試験をケース名で指定します。2画面と架空の窓IDを使い、通常の `--shift-next`、`--swap=2`、`--arrange=grid` と同じ引数解釈・対象判定・座標計算を通します。アプリの起動、ウィンドウの作成・移動、設定や履歴の読み書きは行いません。

```powershell
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib logic::tests::plans_placement_for_two_sample_displays_without_touching_windows -- --exact --nocapture
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib arrange::tests::plans_grid_on_selected_sample_display_without_touching_windows -- --exact --nocapture
```

巡回の試験は、設定したモニター順位と未設定時の左からの順序、プライマリの選択、同一・異なるグループ、ピン留め・除外条件、画面をまたぐ窓の所属と前後順を判定します。整列の試験は、選んだ画面だけを対象にし、ピン留め・除外・固定サイズの窓を避ける配置を判定します。どちらも計画の座標を表示し、期待値と違えば非ゼロで終了します。既存の `-Feature MonitorMovement` と `-Feature Arrange` にも必須ケースとして含まれます。

## プロジェクト構成

```
├── AGENTS.md                  # 必須ルール・配置・資料目録
├── README.md
├── LICENSE
├── docs/                      # 利用者向け
│   ├── USERS_GUIDE.md
│   ├── DEVELOPERS_GUIDE.md    # 本ファイル
│   ├── FAQ.md
│   └── *.png
├── dev/                       # 開発者本人の計画・判断・記録（正式資料は Git 追跡）
│   ├── README.md              # 開発資料の入口
│   ├── RELEASE_RULE.md        # 配布・公開手順の正本
│   ├── scripts/               # 実在する運用スクリプト（Git 追跡）
│   ├── private/               # 非公開資料（Git 対象外）
│   ├── temp/                  # プロジェクト外の一時制作物（Git 対象外）
│   ├── history/               # 完了した版の要求
│   ├── PLAN_IDEAS.md
│   ├── PLAN_REJECT.md
│   ├── v0.2.2-req.md
│   ├── v0.2.2-imp.md
│   ├── v0.2.2-task.md
│   └── v0.2.2-*.md            # 現行版の設計・テスト・UX（D01〜D09 等）
├── src/                       # フロント（React + TypeScript）
├── src-tauri/                 # バックエンド（Rust / Tauri 2）
└── release/                   # Git 対象外。成果物のローカル控え
```

`src-tauri/src/` の主なモジュール: `lib.rs`, `commands.rs`, `config.rs`, `monitor.rs`, `window.rs`, `logic.rs`, `hotkey.rs`, `tray.rs`, `hotplug.rs`, `history.rs`, `admin.rs`, `logger.rs`, `pin.rs`, `rule.rs`, `arrange.rs`。

## バージョン管理

次の3箇所（および `getVersion()` が読む `tauri.conf.json`）を揃える。

1. `src-tauri/Cargo.toml`
2. `src-tauri/tauri.conf.json`
3. `package.json`

次の補助スクリプトで上記 3 ファイルと `package-lock.json` を更新できる。実行後は差分を照合する。

```powershell
pwsh -File .\dev\scripts\update-ChuwitchWindow-version.ps1 -NewVersion "0.2.2"
```

## リリース手順（本リポジトリ固有）

プロジェクト固有の手順は [dev/RELEASE_RULE.md](../dev/RELEASE_RULE.md)。署名は MSI X 側の別工程（Q12）であり、本リポジトリでは行わない。外部公開は明示依頼時だけ行う。

すべて **pwsh**。

```powershell
cd C:\develop\ChuwitchWindow
npm test
cargo test --manifest-path src-tauri/Cargo.toml
# バージョンを対象版へ揃える
npm run tauri build
```

- exe: `src-tauri/target/release/chuwitchwindow.exe`
- NSIS: `src-tauri/target/release/bundle/nsis/`
- zip には exe と README.md
- タグ例: `v0.2.2`
- 公開控えはローカル `release/`（Git 対象外）

品質ゲート: [v0.2.2-quality-gates.md](../dev/v0.2.2-quality-gates.md)。

GitHub 公開を伴うスクリプトは `dev/scripts/publish-release-ChuwitchWindow-all.ps1`。公開の明示依頼がある場合だけ使用し、通常のビルド確認では実行しない。

## 技術スタック

| レイヤー       | 技術                                                         |
| -------------- | ------------------------------------------------------------ |
| フレームワーク | [Tauri 2](https://tauri.app/)                                |
| フロントエンド | React 18 + TypeScript                                        |
| スタイリング   | [Tailwind CSS v4](https://tailwindcss.com/)                  |
| アニメーション | [Framer Motion](https://motion.dev/)                         |
| アイコン       | [Lucide React](https://lucide.dev/)                          |
| バックエンド   | Rust + [windows-rs](https://github.com/microsoft/windows-rs) |
| ビルドツール   | Vite 7                                                       |

## ライセンス

MIT。ルートの `LICENSE`。
