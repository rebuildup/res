# R2: `busy_timeout = 250` と暗黙トランザクション昇格による `SQLITE_BUSY` 頻発

- 重要度: High
- 出典: `input/device-resource-utility-review-v3.md` 指摘 2（該当箇所 DATA-06、COL-04、AT-05）

## 指摘の要旨

4 カテゴリが独立並行実行され各自 SQLite へ書き込む設計で、`busy_timeout = 250`
は `inventory`（最大 500 件 DELETE＋INSERT）や `wal_autocheckpoint` と他カテゴリ
書き込みの競合に短すぎる。トランザクション開始方式も未指定。書き込みは
`BEGIN IMMEDIATE`、Writer の `busy_timeout` は 2000〜5000ms、Query は
50〜250ms に分離を推奨。

## 一次情報による確認

- sqlite.org/lang_transaction.html §2.2: DEFERRED は最初のアクセスまで実際には
  開始せず、SELECT で始まった Tx が書込みへ昇格する際、他接続が既に書込み中なら
  `SQLITE_BUSY` で失敗する。IMMEDIATE は直ちに書込み Tx を開始する。
- sqlite.org/isolation.html: BEGIN IMMEDIATE 成功後は当該 Tx が
  `SQLITE_BUSY` で失敗しないことを保証する（WAL では `SQLITE_BUSY_SNAPSHOT`
  の可能性も BEGIN IMMEDIATE で回避できる）。
- busy handler（`busy_timeout`）はロック待機にのみ適用され、昇格失敗や
  `SQLITE_BUSY_SNAPSHOT` では待機しない。指摘の技術的根拠は正しい。

## Disposition

**accepted**

`BEGIN IMMEDIATE`＋Writer/Query 別 `busy_timeout` は一次情報が推奨する構成であり、
技術的問題はない。

## 反映先

- `spec.md`: REQ-DATA-07（`BEGIN IMMEDIATE` MUST、busy_timeout の接続別初期値）
- `spec.md`: AT-05（同時書き込みで `SQLITE_BUSY` 失敗しないことを明記）
