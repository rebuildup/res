# Input materials

Verbatim copies of the source documents that define `res`. Files here are
immutable once committed; corrections go through `../spec.md` and
`../review/`, never by editing the input.

## Provenance

| File | Original name | Source | Imported (JST) |
| --- | --- | --- | --- |
| [device-resource-utility-spec-v3.md](device-resource-utility-spec-v3.md) | Device Resource Utility プロダクトコンセプト・技術仕様・実装計画書 第3稿 | ChatGPT会話内の第3稿の文書本文（3.0-draft） | 2026-11-29 |
| [device-resource-utility-review-v3.md](device-resource-utility-review-v3.md) | 第3稿に対する第三者レビュー（READY WITH CHANGES、全9件） | 同会話内でユーザーが提示したレビュー本文 | 2026-11-29 |

会話に表示されたMarkdown本文を転記した。原本のエクスポートデータとのバイト単位の照合は未実施。リモートからの読み戻しで、第3稿の全65章・AT-01〜AT-30、レビューの全9件（High 3、Medium 4、Low 2）および末尾を確認した。

第3稿に残る仮称は原文の一部として保持する。ユーザーの後続決定により、正式なプロジェクト名・ディレクトリ名・CLI名はいずれも `res` である。修正後仕様にはこの決定およびレビュー9件の disposition を反映する。

入力資料の到着による外部依存は解消済み。要求正本化は Issue [#2](https://github.com/rebuildup/res/issues/2) / Draft PR [#5](https://github.com/rebuildup/res/pull/5) で継続する。
