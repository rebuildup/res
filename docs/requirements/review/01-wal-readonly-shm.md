# R1: WAL 読み取り専用 Query の `-shm` 権限・オープン方式

- 重要度: High
- 出典: `input/device-resource-utility-review-v3.md` 指摘 1（該当箇所 DATA-06、21.3 章）

## 指摘の要旨

「読み取り専用の Query が DB 初期化・マイグレーション・ジャーナル設定を変更しては
ならない」を `SQLITE_OPEN_READONLY` で実装すると、WAL モードで Collector 正常終了後
（`-wal`/`-shm` 消滅時）に `SQLITE_READONLY`/`SQLITE_CANTOPEN` で失敗し得る。
`SQLITE_OPEN_READWRITE`（`SQLITE_OPEN_CREATE` なし）＋ `PRAGMA query_only = ON`
を推奨。

## 一次情報による確認

sqlite.org/wal.html §5 "Read-Only Databases": SQLite 3.22.0 以降、読み取り専用
WAL DB は ①`-shm`/`-wal` が既存かつ読取可能、②DB を含むディレクトリに書込権があり
`-shm`/`-wal` を作成可能、③immutable 指定、のいずれかで開ける。Collector が
最終接続として正常終了すると WAL と shm を削除してクリーンアップするため、
`SQLITE_OPEN_READONLY` で開いた接続が `-shm` を作成できない環境では失敗し得る。
指摘の失敗シナリオは一次情報と整合する。

## Disposition

**accepted**（推奨修正どおり `query_only` 方式を採用）

`SQLITE_OPEN_READWRITE`（CREATE なし）＋ `PRAGMA query_only = ON` は DB 新規作成・
スキーマ変更・書き込みを禁止しつつ WAL の `-shm` 操作を正常に動かせる、保守的で
正しい方式であり、技術的問題はない。`SQLITE_OPEN_READONLY` を維持する代替案は
ディレクトリ権限・バージョン条件への依存が残るため採用しない。

## 反映先

- `spec.md`: REQ-DATA-06（オープン方式の MUST を明記）
- `spec.md`: AT-02（クリーンアップ後 DB の Query 成功）＋ AT-31（`query_only`
  での書込拒否を独立確認）
