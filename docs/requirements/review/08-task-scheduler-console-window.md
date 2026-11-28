# R8: Windows Task Scheduler 登録時のコンソールウィンドウ点滅問題

- 重要度: Low
- 出典: `input/device-resource-utility-review-v3.md` 指摘 8（該当箇所 29 章、OPS-01、P0-03）

## 指摘の要旨

Rust 製の通常 CLI バイナリ（console サブシステム）を Task Scheduler から
5 分ごとに起動すると、標準設定では黒いコマンドプロンプトが一瞬表示され
開発作業を妨害する。対話ユーザーセッション内で console サブシステム exe を
起動すると、明示的非表示化（`CREATE_NO_WINDOW` 相当、または S4U 等）なしに
コンソールウィンドウが割り当てられる。Phase 0 検証項目への追加と Phase 6
Windows 実機チェック項目への追加を推奨。

## 一次情報による確認

Windows のプロセス生成仕様に関する指摘であり、console サブシステム exe が
対話セッションでコンソールを割り当てられる挙動は既知。実際の非表示化方式
（`CREATE_NO_WINDOW`/S4U/タスクの実行条件設定）は環境依存のため、
仕様では「確認すべき事項」として固定し、実装方式は Phase 0/6 の実測で確定する。

## Disposition

**accepted**（検証項目として仕様へ反映。実装方式は実測で確定）

REQ-OPS-01 に「コンソールウィンドウが表示されない実行方式を確認する」を
MUST として追記し、実装方式の選択は検証結果に委ねる。

## 反映先

- `spec.md`: REQ-OPS-01（コンソール非表示の確認 MUST）
- `spec.md`: 受入条件補足（Phase 6 Windows 実機検証チェック項目）
- 残課題: 非表示化の具体方式は Issue #1 残存検証（P0-04/P0-08 系）で実測する
