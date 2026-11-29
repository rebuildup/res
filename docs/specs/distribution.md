# Distribution contract

`res` の配布は2チャネルで構成し、同一リリース候補（同一タグ・同一コミット）
から生成する。チャネル間でバージョンや内容が乖離してはならない。

## Channels

| Channel | Package / asset | Provides | Install |
| --- | --- | --- | --- |
| crates.io | `device-resource-utility` | `res` binary + `res` library crate | `cargo install device-resource-utility` |
| GitHub Releases | `res-<target>.tar.gz` / `.zip` + `.sha256` | `res` binary per target | download, extract, place on PATH |

- crates.io のクレート名は `device-resource-utility`。`res` は crates.io で
  既存クレートに取得済みのため。ライブラリ名・バイナリ名は `res` のまま
  （`Cargo.toml` の `[lib] name` / `[[bin]] name`）。
- プロジェクト名・リポジトリ名・CLI 名は `res` を維持する。
- GitHub Releases のバイナリは `.github/workflows/release.yml` がタグ
  `v*` でビルドする。タグは `Cargo.toml` の `version` と一致必須
  （version-check ジョブで強制）。

## Package metadata contract

- `version` = semver、タグ `v<version>` と一致
- `rust-version`（MSRV）= `1.89`。下回るツールチェーンでは build しない
- `license` = `MIT`、`LICENSE` ファイルをパッケージに同梱
- `edition` = `2024`
- パッケージ内容は `src/`、`Cargo.toml`、`Cargo.lock`、`README.md`、
  `LICENSE` のみ。開発用ファイル（`docs/`、`.agents/`、`.github/`、
  `mise.toml` 等）は `exclude` で除外する
- `Cargo.lock` を同梱し、`cargo install --locked` で再現可能にする

## Release procedure

1. リリースブランチを `main` にマージし、タグ `vX.Y.Z` を付与して push
2. `release.yml` が version-check → バイナリビルド（windows x86_64-msvc、
   linux x86_64-gnu、macOS aarch64/x86_64-darwin）→ GitHub Release 作成
   まで自動実行する
3. crates.io への公開:
   - **初回公開**: ローカルで `cargo login`（API token）後
     `cargo publish --locked`。トークンは crates.io アカウント設定で発行
   - **Trusted Publishing（推奨・以降の経路）**: crates.io の crate 設定で
     GitHub Actions を trusted publisher として登録（repo
     `rebuildup/res`、workflow `release.yml`）。その後リポジトリ変数
     `CRATES_IO_PUBLISH=true` を設定すると、タグ push 時に
     `publish-crates` ジョブが OIDC で自動 publish する
     （`id-token: write` 権限、トークン不要）
   - **現状**: `device-resource-utility v0.1.1` を crates.io に公開済み
     （初回はローカル `cargo publish`）。trusted publisher は未設定の
     ため `publish-crates` は skip され、公開は手動 `cargo publish`
     で行う

## Install / update / uninstall

- Install: `cargo install device-resource-utility`（Rust toolchain が前提。
  MSRV 1.89）
- Update: `cargo install device-resource-utility --force`（新版が出たら
  再実行）。自己更新機構は持たない
- Uninstall binary: `cargo uninstall device-resource-utility`
  （`res`/`res.exe` が PATH から消える。データ・設定は残る）
- バイナリ直配置の場合も同じ: `res setup` → `res doctor` で導入確認
- clone は通常利用の前提にしない。`cargo install --path .` は開発・検証用

## Plugin distribution

CLI とは別に、Agent Plugin パッケージを同一リポジトリから配布する
（詳細は `docs/specs/plugin.md`「Plugin package distribution」）。

| Runtime | Package | Install |
| --- | --- | --- |
| Claude Code | `plugins/res/`（Agent Plugins 1.0.0） | `claude plugin marketplace add rebuildup/res` → `claude plugin install res@rebuildup` |
| Codex | 同上 + `hooks/hooks.json` bundled hooks | `codex plugin marketplace add rebuildup/res` → `codex plugin add res@rebuildup` |
| Cursor | 同上（Agent Plugins 標準 plugin.json） | Cursor Marketplace 申請経路（要件は plugin.md 参照） |
| OpenCode | `plugins/opencode/` | `opencode plugin add 'github:rebuildup/res#main::path:plugins/opencode'` |
| pi | ルート `package.json` の `pi` マニフェスト | `pi install git:github.com/rebuildup/res` |

Plugin は `res` CLI が PATH 上にあることを前提とし、観測・診断ロジックを
重複実装しない。CLI 未導入時は各アダプターが fail-open で無害。
Plugin の `plugin.json` version は CLI のリリースバージョンと一致させる。

## Post-install contract

パッケージから導入した CLI だけで以下が成立すること（検証済み:
`docs/verification/release/distribution.md`）:

- `res setup`（config・data dir・OS scheduler 登録、冪等）
- `res doctor`（健全性レポート）
- Collector（OS scheduler 経由の定期観測）
- Plugin（`res hook claude-code` を runtime の hook 機構へ登録）
