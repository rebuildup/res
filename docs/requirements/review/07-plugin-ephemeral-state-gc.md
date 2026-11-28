# R7: Plugin 通知重複防止用一時状態（PLG-06）の保存先と GC 仕様の未定義

- 重要度: Medium
- 出典: `input/device-resource-utility-review-v3.md` 指摘 7（該当箇所 DATA-04、PLG-06）

## 指摘の要旨

DATA-04 で「永続的なセッション別状態ディレクトリは作成しない」としつつ
PLG-06 で Hook 間の状態保持に期限付き小さな通知用状態を許容しているが、
配置先と削除タイミング（誰がいつ消すか）が未定義。セッション ID ごとの
一時ファイルが GC なしに蓄積すると P-07（Bounded consumption）に違反する。
OS 標準テンポラリ領域または `<data-dir>/ephemeral/` に限定し、書込み時に
TTL（例: 24 時間）超過の古いファイルを掃除することを推奨。

## 一次情報による確認

仕様の GC 責務欠落の指摘であり、技術検証対象ではない。通知重複防止専用・
エージェント管理 DB 非作成という PLG-06 の境界を維持したまま、書込み時
 opportunistic GC を課す整理は REQ-DATA-04・REQ-DATA-15（一時ファイルは
処理終了後回収）とも整合する。

## Disposition

**accepted**

保存先限定＋TTL＋書込み時回収の明記は bounded consumption を構造的に保証する。
技術的問題はない。

## 反映先

- `spec.md`: REQ-PLG-06（保存先・TTL・GC 責務を MUST として追記）
- `spec.md`: AT-22（TTL 経過後の回収・無制限蓄積なしを明記）
