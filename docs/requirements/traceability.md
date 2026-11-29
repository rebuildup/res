# Requirements traceability

Maps canonical requirement IDs (`spec.md` の `REQ-*`) to design decisions,
implementation contracts, acceptance conditions, and GitHub Issues.
One row per requirement; IDs are stable — do not renumber.

- 設計参照: `spec.md` の章・入力資料の章番号、または `docs/adr/`。
- 契約 (`docs/specs/`): 実装契約ファイルは各実装 Issue で作成する。現存: `cli.md`・`configuration.md`（Issue #6）、`storage.md`（Issue #7）、`collector.md`・`refresh.md`（Issue #8）、`system-collector.md`・`read-queries.md`・`diagnostics.md`（Issue #9）、`retention.md`（Issue #10）、`runtime-collector.md`（Issue #11）、`inventory-collector.md`（Issue #12）、`connectivity-collector.md`（Issue #13）、`wsl-interop.md`（Issue #14）。
- 受入条件: `spec.md` 第 10 章の `AT-xx`。
- Issue: Work Unit Issue（#6〜#19、Issue #3 で登録・依存関係設定済み）への割当。複数 Issue に跨る要求は主担当を先に記す。

凡例: `spec §x.y` = `docs/requirements/spec.md` の該当節、`in §x` =
`input/device-resource-utility-spec-v3.md` の該当章、`R<n>` =
`review/<n>-*.md` のレビュー disposition。

| REQ ID | Summary | Design / ADR | Contract (`docs/specs/`) | Acceptance | Issue | Status |
| --- | --- | --- | --- | --- | --- | --- |
| REQ-PRN-01 | Local source of truth | spec §1.2, in §3.2 | docs/specs/storage.md | AT-30 | #7 | spec 定義済み |
| REQ-PRN-02 | Collect once, query many | spec §1.2, in §3.2 | docs/specs/collector.md | AT-01, AT-02, AT-03 | #8 | spec 定義済み |
| REQ-PRN-03 | Agent-independent collection | spec §1.2, in §3.2 | docs/specs/collector.md | AT-01, AT-02 | #8 | spec 定義済み |
| REQ-PRN-04 | Proactive notification | spec §1.2, in §3.2 | docs/specs/plugin.md | AT-18 | #17 | spec 定義済み |
| REQ-PRN-05 | Non-invasive integration | spec §1.2, spec §9.2, in §3.2/§39 | — | AT-26, AT-28 | #6, #19 | spec 定義済み |
| REQ-PRN-06 | Problem-oriented utility | spec §1.2, spec §5.3, in §3.2/§23 | docs/specs/context.md | AT-11 | #15 | spec 定義済み |
| REQ-PRN-07 | Bounded consumption | spec §1.2, spec §9.3, in §3.2/§43〜44 | docs/specs/retention.md | AT-30 | #10 | spec 定義済み |
| REQ-PRN-08 | Knowledge separation | spec §1.2, spec §8, in §3.2/§30 | aude-skills skills/resource-efficiency | AT-29 | #18 | spec 定義済み |
| REQ-DATA-01 | SQLite を永続正本に使用 | spec §3.1, in §9 | docs/specs/configuration.md | AT-01 | #7 | spec 定義済み |
| REQ-DATA-02 | 環境ごと単一ローカル DB | spec §3.1, in §9 | docs/specs/configuration.md | AT-01 | #7 | spec 定義済み |
| REQ-DATA-03 | OS 標準データ/設定領域 | spec §3.1, in §9 | docs/specs/configuration.md | — | #6 | spec 定義済み |
| REQ-DATA-04 | ファイル構成・補助ファイル・セッション別 dir 禁止 | spec §3.1, in §9 | docs/specs/configuration.md | AT-22 | #6 | spec 定義済み |
| REQ-DATA-05 | SQLite 3.51.3+ / 修正バックポート版 | spec §3.2, in §10 | docs/specs/storage.md | — (doctor で確認) | #7 | spec 定義済み |
| REQ-DATA-06 | WAL・PRAGMA 群・Query は query_only オープン | spec §3.2, in §10, R1 | docs/specs/storage.md | AT-02, AT-31 | #7 | spec 定義済み |
| REQ-DATA-07 | トランザクション分離・BEGIN IMMEDIATE・busy_timeout 分離 | spec §3.2, in §10, R2 | docs/specs/storage.md | AT-04, AT-05 | #7 | spec 定義済み |
| REQ-DATA-08 | バッチ完全公開・started_at 基準の新旧判定 | spec §3.2, in §10, R4 | docs/specs/storage.md | AT-05, AT-06 | #7 | spec 定義済み |
| REQ-DATA-09 | 観測時刻と DB 参照時刻の区別・鮮度 | spec §3.2, in §10 | docs/specs/storage.md | AT-08 | #7 | spec 定義済み |
| REQ-DATA-10 | DB 障害区分・自動再生成禁止 | spec §3.2, in §10 | docs/specs/storage.md | AT-23, AT-24 | #7 | spec 定義済み |
| REQ-DATA-11 | Availability/Freshness/Outcome の分離 | spec §3.4, in §12 | docs/specs/storage.md | AT-08, AT-09 | #7 | spec 定義済み |
| REQ-DATA-12 | UTC 保存・単調時計 | spec §3.4, in §12 | docs/specs/storage.md | — | #7 | spec 定義済み |
| REQ-DATA-13 | 欠損のゼロ偽装禁止 | spec §3.4, in §12 | docs/specs/storage.md | AT-10 | #7 | spec 定義済み |
| REQ-DATA-14 | 保持方針・時系列対象限定 | spec §3.5, in §13 | docs/specs/retention.md | AT-22 | #10 | spec 定義済み |
| REQ-DATA-15 | 容量予算 16/32 MiB・ログ/一時ファイル制限 | spec §3.5, in §13 | docs/specs/retention.md | AT-30 | #10 | spec 定義済み |
| REQ-DATA-16 | 保持管理・VACUUM 禁止・容量逼迫フェイルセーフ | spec §3.5, in §13, R3 | docs/specs/retention.md | AT-22, AT-24 | #10 | spec 定義済み |
| REQ-COL-01 | OS スケジューラー起動・エージェント非依存 | spec §4.2, in §14 | docs/specs/collector.md, docs/specs/scheduler.md | AT-01 | #8, #16 | spec 定義済み |
| REQ-COL-02 | 参照の副作用なし・SWR 不採用 | spec §4.2, in §14 | docs/specs/collector.md | AT-02 | #8 | spec 定義済み |
| REQ-COL-03 | 明示 refresh・重複防止・最小間隔 | spec §4.2, in §14 | docs/specs/collector.md | AT-07, AT-32 | #8 | spec 定義済み |
| REQ-COL-04 | カテゴリ別 Collector 排他 | spec §4.2, in §14 | docs/specs/collector.md | AT-07 | #8 | spec 定義済み |
| REQ-COL-05 | 計測回数のエージェント数非依存 | spec §4.2, in §14 | docs/specs/collector.md | AT-03, AT-30 | #8 | spec 定義済み |
| REQ-COL-06 | スリープ/復帰時の欠落扱い | spec §4.2, in §14 | docs/specs/collector.md | — | #8 | spec 定義済み |
| REQ-COL-07 | スケジューリング負荷・常駐サービス不要 | spec §4.2, in §14 | docs/specs/collector.md | AT-30 | #8 | spec 定義済み |
| REQ-SYS-01 | ストレージ観測対象と範囲 | spec §4.3, in §15 | docs/specs/system-collector.md | AT-13 | #9 | spec 定義済み |
| REQ-SYS-02 | CPU 観測・カウンター差分 | spec §4.3, in §15 | docs/specs/system-collector.md | AT-10, AT-13 | #9 | spec 定義済み |
| REQ-SYS-03 | メモリ観測・OS 別意味区別 | spec §4.3, in §15 | docs/specs/system-collector.md | AT-10, AT-13 | #9 | spec 定義済み |
| REQ-SYS-04 | 時系列集計の取得可能性 | spec §4.3, in §15 | docs/specs/system-collector.md | AT-13 | #9 | spec 定義済み |
| REQ-RUN-01 | プロセス観測項目・権限非必須 | spec §4.4, in §16 | docs/specs/runtime-collector.md | AT-10, AT-14 | #11 | spec 定義済み |
| REQ-RUN-02 | プロセス診断の問い合わせ | spec §4.4, in §16 | docs/specs/runtime-collector.md | — | #11 | spec 定義済み |
| REQ-RUN-03 | ポート観測・所有者確認 | spec §4.4, in §16 | docs/specs/runtime-collector.md | AT-14 | #11 | spec 定義済み |
| REQ-RUN-04 | NIC 観測・転送量差分・重複集計禁止 | spec §4.4, in §16 | docs/specs/runtime-collector.md | AT-10 | #11 | spec 定義済み |
| REQ-INV-01 | 走査対象の限定 | spec §4.5, in §17 | docs/specs/inventory-collector.md | AT-11 | #12 | spec 定義済み |
| REQ-INV-02 | 具体的結果の必須出力・件数上限 | spec §4.5, in §17 | docs/specs/inventory-collector.md | AT-11 | #12 | spec 定義済み |
| REQ-INV-03 | 重複計上防止・サイズ精度 | spec §4.5, in §17 | docs/specs/inventory-collector.md | AT-11 | #12 | spec 定義済み |
| REQ-INV-04 | 決定論的分類 | spec §4.5, in §17 | docs/specs/inventory-collector.md | AT-11 | #12 | spec 定義済み |
| REQ-INV-05 | 走査負荷制限・部分結果の非公開 | spec §4.5, in §17 | docs/specs/inventory-collector.md | AT-12 | #12 | spec 定義済み |
| REQ-INV-06 | 差分利用と完全再計測 | spec §4.5, in §17 | docs/specs/inventory-collector.md | — | #12 | spec 定義済み |
| REQ-INV-07 | 改善候補の提示と断定禁止 | spec §4.5, in §17 | docs/specs/inventory-collector.md | AT-11 | #12 | spec 定義済み |
| REQ-CON-01 | 設定済み SSH ホストのみ | spec §4.6, in §18 | docs/specs/connectivity-collector.md | AT-15 | #13 | spec 定義済み |
| REQ-CON-02 | OpenSSH 利用・`ssh -G` は試験でない | spec §4.6, in §18 | docs/specs/connectivity-collector.md | AT-15 | #13 | spec 定義済み |
| REQ-CON-03 | プローブの非対話オプション・引数配列実行 | spec §4.6, in §18 | docs/specs/connectivity-collector.md | AT-15, AT-16 | #13 | spec 定義済み |
| REQ-CON-04 | プローブ全体の実行期限管理 | spec §4.6, in §18 | docs/specs/connectivity-collector.md | AT-15 | #13 | spec 定義済み |
| REQ-CON-05 | 状態分類 10 値 | spec §4.6, in §18 | docs/specs/connectivity-collector.md | AT-15, AT-16 | #13 | spec 定義済み |
| REQ-CON-06 | バックオフと認証失敗の長期化 | spec §4.6, in §18 | docs/specs/connectivity-collector.md | AT-15, AT-16 | #13 | spec 定義済み |
| REQ-CON-07 | 到達性とリモート内部状態の分離 | spec §4.6, in §18 | docs/specs/connectivity-collector.md | AT-16 | #13 | spec 定義済み |
| REQ-WSL-01 | Windows/WSL DB 分離 | spec §4.7, in §19 | docs/specs/wsl-interop.md | AT-17 | #14 | spec 定義済み |
| REQ-WSL-02 | `res.exe` 参照・タイムアウト・HOST_CAPACITY_UNKNOWN | spec §4.7, in §19, R5 | docs/specs/wsl-interop.md | AT-17 | #14 | spec 定義済み |
| REQ-WSL-03 | VHDX 容量関連付け | spec §4.7, in §19 | docs/specs/wsl-interop.md | AT-17 | #14 | spec 定義済み |
| REQ-WSL-04 | 二重計測防止・取得時刻分離 | spec §4.7, in §19 | docs/specs/wsl-interop.md | AT-17 | #14 | spec 定義済み |
| REQ-WSL-05 | 停止中 WSL の強制起動禁止 | spec §4.7, in §19 | docs/specs/wsl-interop.md | — | #14 | spec 定義済み |
| REQ-DIA-01 | 診断結果の構造（code/severity/target/...） | spec §5.1, in §20 | docs/specs/diagnostics.md | AT-08, AT-20 | #9, #15 | spec 定義済み |
| REQ-DIA-02 | severity 3 値・鮮度分離 | spec §5.1, in §20 | docs/specs/diagnostics.md | AT-08 | #9, #15 | spec 定義済み |
| REQ-DIA-03 | 初期診断コード一覧 | spec §5.1, in §20 | docs/specs/diagnostics.md | AT-20 | #9, #15 | spec 定義済み |
| REQ-DIA-04 | 初期閾値・CPU 連続性条件 | spec §5.1, in §20, R9 | docs/specs/diagnostics.md | AT-20, 補足診断テスト | #9, #15 | spec 定義済み |
| REQ-DIA-05 | 事実と候補の区別 | spec §5.1, in §20 | docs/specs/diagnostics.md | AT-11 | #9, #15 | spec 定義済み |
| REQ-CLI-01 | 読み取り系の非計測・非変更 | spec §5.2, in §21.3 | docs/specs/read-queries.md | AT-02, AT-21 | #9 | spec 定義済み |
| REQ-CLI-02 | 共通オプション・コマンド別引数 | spec §5.2, in §21.4 | docs/specs/read-queries.md + docs/specs/cli.md | AT-13, AT-14 | #9, #11, #12, #13 | spec 定義済み |
| REQ-CLI-03 | refresh の対象・重複防止・`--force` なし | spec §5.2, in §21.5 | docs/specs/refresh.md | AT-07, AT-32 | #8 | spec 定義済み |
| REQ-CLI-04 | 終了コード契約 | spec §5.2, in §21.6 | docs/specs/cli.md | AT-32 | #6 | spec 定義済み |
| REQ-CLI-05 | 出力経路・JSON 純粋性・refresh `action` | spec §5.2, in §21.7/§22, R6 | docs/specs/cli.md | AT-32 | #6, #8 | spec 定義済み |
| REQ-CLI-06 | JSON エンベロープ・公開契約・スキーマ版 | spec §5.2, in §22 | docs/specs/cli.md | AT-03 | #6, #15 | spec 定義済み |
| REQ-PLG-01 | セッション開始時の自動通知 | spec §6, in §24/§26 | docs/specs/plugin.md | AT-18 | #17 | spec 定義済み |
| REQ-PLG-02 | 周期的通知確認・15 分間隔 | spec §6, in §26 | docs/specs/plugin.md | AT-19 | #17 | spec 定義済み |
| REQ-PLG-03 | 正常時の短い要約・重複抑制 | spec §6, in §26 | docs/specs/plugin.md | AT-19 | #17 | spec 定義済み |
| REQ-PLG-04 | 異常時の具体的通知 | spec §6, in §26 | docs/specs/plugin.md | AT-20 | #17 | spec 定義済み |
| REQ-PLG-05 | 通知の鮮度反映・fail 時の正常通知禁止 | spec §6, in §26 | docs/specs/plugin.md | AT-20 | #17 | spec 定義済み |
| REQ-PLG-06 | 重複防止状態・ephemeral 保存先・TTL GC | spec §6, in §26, R7 | docs/specs/plugin.md | AT-19, AT-22 | #17 | spec 定義済み |
| REQ-PLG-07 | 再通知条件・60 分間隔 | spec §6, in §26 | docs/specs/plugin.md | AT-20 | #17 | spec 定義済み |
| REQ-PLG-08 | 通知予算（トークン/文字数） | spec §6, in §26 | docs/specs/plugin.md | AT-30 | #17 | spec 定義済み |
| REQ-PLG-09 | Hook での計測禁止・起動コスト評価 | spec §6, in §26 | docs/specs/plugin.md | AT-21, AT-30 | #17 | spec 定義済み |
| REQ-PLG-10 | Fail-open | spec §6, in §26 | docs/specs/plugin.md | AT-26 | #17 | spec 定義済み |
| REQ-CFG-01 | TOML 設定スキーマ | spec §7, in §27 | docs/specs/configuration.md | AT-27 | #6 | spec 定義済み |
| REQ-CFG-02 | 設定管理（不正報告・秘密非保存・版管理） | spec §7, in §28 | docs/specs/configuration.md | AT-25 | #6 | spec 定義済み |
| REQ-OPS-01 | setup（冪等・コンソール非表示確認） | spec §7, in §29, R8 | docs/specs/lifecycle.md, docs/specs/scheduler.md | AT-27, 補足 Phase 6 項目 | #16 | spec 定義済み |
| REQ-OPS-02 | doctor の確認項目・副作用なし | spec §7, in §29 | docs/specs/lifecycle.md | — | #16 | spec 定義済み |
| REQ-OPS-03 | uninstall（登録解除・データ既定保持） | spec §7, in §29 | docs/specs/lifecycle.md, docs/specs/scheduler.md | AT-26 | #16 | spec 定義済み |
| REQ-SKL-01 | Skill 配置方針・既存調査 | spec §8, in §30 | aude-skills skills/resource-efficiency | AT-29 | #18 | spec 定義済み |
| REQ-SKL-02 | Skill の目的と段階 | spec §8, in §31 | aude-skills skills/resource-efficiency | AT-29 | #18 | spec 定義済み |
| REQ-SKL-03 | 必須知識領域 | spec §8, in §32 | aude-skills skills/resource-efficiency | AT-29 | #18 | spec 定義済み |
| REQ-SKL-04 | Skill 構造・改善手法記述契約 | spec §8, in §33〜34 | aude-skills skills/resource-efficiency | AT-29 | #18 | spec 定義済み |
| REQ-TECH-01 | 採用技術スタック | spec §9.1, in §35 | ADR-0001（toolchain） | — | #6 | spec 定義済み |
| REQ-TECH-02 | 既存ユーティリティ再利用方針 | spec §9.1, in §36 | — | — | #6 | spec 定義済み |
| REQ-TECH-03 | コード構成・単一 crate 優先 | spec §9.1, in §37 | — | — | #6 | spec 定義済み |
| REQ-SEC-01 | 読み取り専用境界・変更操作禁止 | spec §9.2, in §39 | — | AT-28 | #6, #19 | spec 定義済み |
| REQ-SEC-02 | 機密情報非保存・通知最小化 | spec §9.2, in §40 | docs/specs/plugin.md | AT-25 | #7, #11, #17 | spec 定義済み |
| REQ-SEC-03 | 非信頼データの扱い | spec §9.2, in §41 | docs/specs/cli.md | AT-25 | #6, #15 | spec 定義済み |
| REQ-SEC-04 | 障害分離 | spec §9.2, in §42 | — | AT-23, AT-26 | #19 | spec 定義済み |
| REQ-PERF-01 | 性能・運用予算 | spec §9.3, in §43 | docs/specs/system-collector.md + docs/specs/collector.md | AT-30 | #9, #19 | spec 定義済み |
| REQ-PERF-02 | 累積コスト測定 | spec §9.3, in §44 | — | AT-30 | #19 | spec 定義済み |
| REQ-PERF-03 | 計測回数のスケーラビリティ | spec §9.3, in §45 | — | AT-03, AT-30 | #19 | spec 定義済み |
