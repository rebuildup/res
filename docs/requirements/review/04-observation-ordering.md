# R4: 更新順序（DATA-08）の新旧判定基準と古いバッチの扱い

- 重要度: Medium
- 出典: `input/device-resource-utility-review-v3.md` 指摘 4（該当箇所 DATA-08、11.2 章、11.8 章、AT-06）

## 指摘の要旨

「古い観測結果によって最新状態が巻き戻らない」の新旧判定が `started_at` か
`finished_at` か未定義で、古いバッチが後着した際に `observations` へ記録するか
破棄するかも未定義。`finished_at` 基準で実装されると、遅く終わった古い観測が
新しい観測を上書きするバグになり得る。

## 一次情報による確認

仕様曖昧性の指摘であり、一次情報による技術検証対象ではない。`started_at` 基準は
「観測開始時点の状態」という意味論に整合し、走査・プローブの所要時間差による
誤判定を防ぐ。

## Disposition

**accepted**

`started_at` 基準（同一時は `finished_at`）＋ `collection_state.latest_observation_id`
の条件付き UPDATE＋古いバッチは `observations` へ記録するが最新ポインタは進めない、
という整理は DATA-08 の意図を曖昧さなく実装可能にする。技術的問題はない。

## 反映先

- `spec.md`: REQ-DATA-08（判定基準・条件付き UPDATE・古いバッチの扱いを明記）
- `spec.md`: AT-06（When/Then を `started_at` 基準で具体化）
