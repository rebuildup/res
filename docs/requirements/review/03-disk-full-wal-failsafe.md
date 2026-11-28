# R3: ディスク枯渇時の WAL 書き込み失敗と読み取り不能リスク

- 重要度: High
- 出典: `input/device-resource-utility-review-v3.md` 指摘 3（該当箇所 DATA-15、DATA-16、AT-24）

## 指摘の要旨

ディスク残量枯渇時に Collector の書き込みが `SQLITE_FULL` で失敗する。
「不要な履歴記録を抑制する」の閾値・対象が曖昧で、WAL 肥大化やチェックポイント
不能により「最もツールが必要な瞬間に DB が読めなくなる」リスクへの防御が不足。
空き容量が `total_budget_mib` の 2 倍（例: 64 MiB）を下回ったら時系列・
inventory の新規書き込みを停止し、直前スナップショットの読み取り可能性を
最優先保護するフェイルセーフを推奨。

## 一次情報による確認

- sqlite.org/lang_transaction.html §3: `SQLITE_FULL`（database or disk full）は
  自動ロールバック対象エラーで、文単位の巻き戻しが試みられる。
- Phase 0 証跡 `docs/verification/phase0/P0-01-sqlite.md`: `max_page_count` による
  容量枯渇 proxy で `SQLITE_FULL`（DiskFull）発生後も DB は読取可能・
  `integrity_check=ok` を維持することを実測済み。実ディスク枯渇（物理 ENOSPC）と
  `-wal` 自体の拡張不能時のチェックポイントは未検証として残る。
- WAL のチェックポイントは DB 本体への書き戻しを伴うため空き領域を要する点は
  wal.html の checkpoint 記述と整合する。

## Disposition

**accepted**（フェイルセーフ条件を DATA-16 へ明記）

フェイルセーフの閾値（`total_budget_mib` の 2 倍）は予算値から導出可能で、
新規書き込み停止＋最小状態更新への縮退は REQ-DATA-10 の「観測失敗を隠蔽しない」
および REQ-DATA-16 の容量管理方針と整合する。技術的問題はない。

## 反映先

- `spec.md`: REQ-DATA-16（フェイルセーフ条件を MUST として追記）
- `spec.md`: AT-24（`SQLITE_FULL` 後も直前スナップショットが読めることを明記）
- 残課題: 実ディスク枯渇・`-wal` 拡張不能時の挙動は Phase 0 残存検証または
  Issue #1 の未検証項目として追跡する
