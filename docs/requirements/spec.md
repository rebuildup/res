# res — 正本仕様

`res`（Device Resource Utility）の canonical な要求仕様。入力資料
（`input/device-resource-utility-spec-v3.md` 第3稿、`input/device-resource-utility-review-v3.md`
第三者レビュー READY WITH CHANGES 全9件）を取り込み、レビュー指摘を反映した修正後仕様である。

- 文書バージョン: 1.0
- 規範表現: MUST / MUST NOT / SHOULD / MAY（入力資料 1.1 と同じ）
- プロジェクト名・CLI 名・ディレクトリ名: `res`（ユーザー決定。入力資料中の仮称・未定表記はこの決定で確定したものとして扱う）
- 対象環境: macOS / Windows / Linux / WSL2（初期リリースの実装・検証対象は Windows 11 と WSL2。macOS/Linux は仕様上の対象だが初期検証範囲は別途定める）

各要求は `REQ-<領域>-<番号>` で識別する。入力資料の対応箇所を `出典` に記す。
受入条件は `AT-xx` で識別し、第 9 章に一覧する。

---

## 1. プロダクト定義

### 1.1 目的

開発デバイスのリソース状態を継続的に把握し、具体的な問題とその改善対象を、人間および
AI エージェントに提供するローカルユーティリティ（出典: 第3稿 2〜3 章）。

`res` は実行制御基盤・オーケストレーター・ジョブ管理システムではない。

### 1.2 基本原則

| ID | 原則 | 要求 |
| --- | --- | --- |
| REQ-PRN-01 | Local source of truth | 状態情報の正本は対象デバイス自身が保持する MUST |
| REQ-PRN-02 | Collect once, query many | 同一情報を利用者ごとに計測しない MUST |
| REQ-PRN-03 | Agent-independent collection | 計測の実行をエージェントの認識・判断・CLI 利用・Hook 発火に依存させない MUST |
| REQ-PRN-04 | Proactive notification | エージェントへの状態提供を、エージェント自身のツール探索に依存させない MUST |
| REQ-PRN-05 | Non-invasive integration | 既存の開発コマンド・実行経路・権限管理・プロジェクト構成に介入しない MUST |
| REQ-PRN-06 | Problem-oriented utility | メトリクス表示ではなく問題認識と改善対象の特定を重視する MUST |
| REQ-PRN-07 | Bounded consumption | 計測回数・通知回数・累積 CPU 時間・I/O・通信量・保存容量を制限する MUST |
| REQ-PRN-08 | Knowledge separation | リソース効率化の判断原則は CLI 実装から分離し Agent Skill として管理する MUST |

### 1.3 非目標（MUST NOT）

以下への拡大を MUST NOT とする（出典: 第3稿 4.2 章）。別ツールで必要になっても本プロダクトへ統合する理由にしない。

- コマンド実行ラッパー、PATH 上での既存コマンド置換、ビルド・テストの実行前強制ブロック
- ジョブキュー、ジョブスケジューラー、リソース予約、Lease 管理、実行権限管理
- エージェント登録・認証、エージェント間の実行調整、プロセス実行の時系列追跡、任意の開発コマンドの監督
- 中央管理サーバー、マシン間の状態同期、独自 SSH プロトコル
- 汎用自動クリーンアップエンジン、常駐リアルタイム監視基盤、専用 GUI
- AI による独自の診断・最適化推論エンジン

### 1.4 決定論的予防処理との関係

OS や既存開発ツールの設定で防止可能な問題は、それらの機能を利用する MUST。
`res` はそれらを強制・監督せず、問題の検出と改善情報の提供に留める（REQ-PRN-05 と一体）。

---

## 2. アーキテクチャ

### 2.1 構成

Collector・Query・Context Renderer は同一 CLI バイナリに含める MUST。
Agent Plugin はランタイム固有の通知接続を担当する薄いアダプターとし、システム計測を
独自に実装してはならない MUST NOT（出典: 第3稿 5 章）。

### 2.2 コンポーネント責務

Collector / Platform Adapter / Analyzer / Repository / Query / Renderer /
Scheduler Integration / Agent Plugin / Agent Skill の責務分離を維持する。
Analyzer は機械学習・LLM を用いない決定論的処理とする MUST（出典: 第3稿 6 章）。

### 2.3 依存方向

Agent Plugin → CLI Context Interface、CLI → Application Services →
Query / Collector / Analyzer、Collector → Platform Adapters → Repository、
Query → Repository、Repository → SQLite の方向を維持する MUST。

禁止する依存: Collector→Agent Plugin、Repository→Agent Runtime、
CLI→hoxay / skill-graph / aude-skills への必須依存、Agent Skill→Resource Utility
への必須依存。OS 固有処理は Platform Adapter に閉じ込める MUST（出典: 第3稿 7 章）。

### 2.4 識別子

`device_id` / `environment_id` / `hostname` / `platform` / `architecture` /
`host_environment_id` を区別する MUST。識別子はインストール時に生成・設定し、
ホスト名変更や CLI 更新で変化しない MUST。ハードウェアシリアル番号等の機密性の高い
識別情報を使用しない MUST NOT。Windows と WSL2 は同一物理デバイスに属し得るが
異なる観測環境として扱う MUST（出典: 第3稿 8 章）。

### 2.5 正本の定義

各観測項目の正本を一意に定義する MUST: Windows 物理ストレージ・物理ホストメモリは
Windows 側、WSL 内ファイルシステム・プロセス・ポートは WSL 側、macOS ローカル情報は
macOS 側、SSH 到達性は接続元環境側。SSH 到達性を対象ホストの普遍的状態として保存しない
MUST NOT（出典: 第3稿 8.2 章）。

---

## 3. 保存・データ契約

### 3.1 保存形式

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-DATA-01 | 状態情報の永続的正本に SQLite を使用する。専用サーバー・外部サービスを必要としない | MUST | 9 章 |
| REQ-DATA-02 | 各実行環境は固定されたローカル SQLite DB を持つ。同一環境でエージェント別・セッション別・プロジェクト別の DB を作らない。SQLite 補助ファイルの生成は許容 | MUST | 9 章 |
| REQ-DATA-03 | OS 標準のユーザー単位データ領域を使う（macOS: Application Support、Windows: LocalAppData、Linux/WSL: XDG_DATA_HOME）。設定は OS 標準の設定領域。プロジェクト dir・Git worktree 内に観測 DB を生成しない。初期リリースは単一開発ユーザー・単一 OS ユーザーを対象とし、複数 OS ユーザーでの同一 DB 共有は対象外 | MUST | 9 章 |
| REQ-DATA-04 | 概念構成: `<data-dir>/resources.sqlite3`（+`-wal`/`-shm`）、`locks/`、`<config-dir>/config.toml`。`-wal`/`-shm` は SQLite 管理であり直接編集しない。永続的なセッション別状態ディレクトリは作成しない | MUST | 9 章 |

### 3.2 SQLite 利用契約

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-DATA-05 | WAL Reset Bug 修正済みの SQLite 3.51.3 以降、または修正バックポート版を使う。実際にリンクされる SQLite バージョンを確認する。クレートのバージョンだけで適合判断しない。第一候補は修正済み SQLite のバイナリ同梱 | MUST | 10 章 |
| REQ-DATA-06 | 原則 WAL モード。初期設定候補: `journal_mode=WAL`、`synchronous=NORMAL`、`foreign_keys=ON`、`wal_autocheckpoint=256`。適用対象接続・初期化時点を区別して設定する。**読み取り系 Query は DB 初期化・マイグレーション・ジャーナル設定変更を行わない。WAL モードでは `SQLITE_OPEN_READONLY` が `-shm`/`-wal` 非存在時に失敗し得るため、Query 接続は `SQLITE_OPEN_READWRITE`（`SQLITE_OPEN_CREATE` は付与しない）で開き、接続直後に `PRAGMA query_only = ON` を設定する**（レビュー指摘 1、一次情報: sqlite.org/wal.html §5 Read-Only Databases） | MUST | 10 章 + R1 |
| REQ-DATA-07 | 計測処理は DB トランザクション外で実行する。ファイルシステム走査・SSH 接続・プロセス取得の待機中に書き込みトランザクションを保持しない。観測完了後に短いトランザクションで保存する。読み取りも必要データ取得時点でトランザクションを終了する。描画・入力待ち・通信・通知中に読み取りトランザクションを保持しない。**全ての書き込みトランザクションは `BEGIN IMMEDIATE` で開始する**（DEFERRED の途中昇格は busy_timeout を待たず `SQLITE_BUSY`/`SQLITE_BUSY_SNAPSHOT` を返し得るため。一次情報: sqlite.org/lang_transaction.html §2.2, sqlite.org/isolation.html）。**Writer 接続の `busy_timeout` は 2000〜5000ms を初期値とし、Query 接続は 50〜250ms に分離してよい**（レビュー指摘 2） | MUST | 10 章 + R2 |
| REQ-DATA-08 | 同一観測バッチの結果は完全な状態で公開する（部分公開禁止）。**最新性の判定は `started_at` を基準とし、同一の場合は `finished_at` とする。`collection_state.latest_observation_id` の更新は `new.started_at >= current.started_at` の条件付き UPDATE で行う。古いバッチ自体は `observations` に記録してよいが最新ポインタは進めない**（レビュー指摘 4） | MUST | 10 章 + R4 |
| REQ-DATA-09 | DB 読み取り時刻とリソース観測時刻を区別する。一貫した読み取りトランザクションは全項目の同時取得を意味しない。異なる周期のデータにはそれぞれ観測時刻と鮮度を持たせる | MUST | 10 章 |
| REQ-DATA-10 | DB 非存在・破損・ロック取得不能・書き込み容量不足を区別する。観測情報を取得できないことを正常状態として扱わない。Query が DB を自動削除・再生成しない。復旧は明示的メンテナンス操作で行う。観測データは再取得可能なため業務データ級の永続性は要求しないが、破損・観測失敗を隠蔽しない | MUST | 10 章 |

### 3.3 論理データモデル

以下の論理モデルを初期実装が満たす MUST。SQL 型・インデックス・制約の詳細は実装時に確定してよいが、情報の意味と取得契約を変更してはならない MUST NOT（出典: 第3稿 11 章）。

- `environment`: environment_id, device_id, host_environment_id, hostname, platform, architecture, created_at。1 DB = 1 観測環境
- `observations`: observation_id, category, scope_key, started_at, finished_at, outcome, error_code, duration_ms
- `samples`: observation_id, metric, resource_key, observed_at, value, unit, quality（例: `storage.available_bytes` 等）
- `storage_inventory`: observation_id, root_key, path, category, apparent_bytes, allocated_bytes（取得不能時 null）, size_quality, last_modified_at
- `process_snapshot`: observation_id, pid, process_started_at, parent_pid, process_name, executable_path, working_directory, cpu_usage, memory_bytes（取得不能項目は null。コマンドライン・環境変数は保存しない）
- `port_snapshot`: observation_id, protocol, local_address, local_port, socket_state, pid, process_started_at（TCP LISTEN と UDP bind を区別。PID 不明でもポート情報は保持）
- `connectivity`: observation_id, target_key, probe_kind, status, duration_ms, error_code, consecutive_failures, next_probe_at（認証情報は保存しない）
- `collection_state`: category, scope_key, last_attempt_at, last_success_at, latest_observation_id, last_outcome, next_due_at（最新成功と最新失敗を区別。失敗で直前成功を破棄しないが古い値であることを明示）
- 診断結果は原則として保存済み観測値と現在設定から導出する。独立永続テーブルを必須とせず、イベントソーシング・ワークフロー状態管理・履歴システムを構築しない MUST NOT

### 3.4 鮮度

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-DATA-11 | Availability（available/unavailable/unsupported）、Freshness（fresh/stale/unknown）、Last collection outcome（success/partial/failed/never）を独立して扱う。過去の成功情報と最新の失敗結果を両方表現できる | MUST | 12 章 |
| REQ-DATA-12 | 永続的観測時刻は UTC 保存。人間向け表示はローカル時刻変換可。実行時間計測には可能な限り単調時計を使う | MUST | 12 章 |
| REQ-DATA-13 | 未取得・取得失敗・非対応をゼロ・空文字列・正常状態へ変換しない MUST NOT | MUST | 12 章 |

### 3.5 保持・容量

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-DATA-14 | 時系列保持: 数値履歴（CPU/メモリ/ディスク・ネットワーク累積転送量）7 日、ストレージインベントリ・プロセス・ポートは最新成功結果、SSH は直近結果＋最大 7 日履歴、Collector 実行結果は最新状態＋限定履歴。全プロセス・全ポート・全ファイルの詳細を時系列保存しない。長期履歴・多段階集約・DWH は対象外 | MUST | 13 章 |
| REQ-DATA-15 | 容量予算: 主 DB 16 MiB、WAL 等補助含むデータ dir 通常 32 MiB 以内、専用無制限ログを生成しない、一時ファイルは処理終了後回収。`max_page_count`/`journal_size_limit` だけで全ファイル総容量が上限内になるとはみなさない | MUST | 13 章 |
| REQ-DATA-16 | 古い記録の定期削除、SQLite 空きページ再利用優先、毎回の VACUUM 禁止、低頻度のチェックポイント・容量回収、容量超過時の原因診断可能化、書き込み継続で逼迫が悪化する場合の不要履歴抑制。**フェイルセーフ: 対象ボリュームの空き容量が `total_budget_mib` の 2 倍（初期値 64 MiB）を下回った場合、時系列 `samples`・`inventory` の新規書き込みを停止し最小限の `DISK_CRITICAL` 状態更新のみに制限して、既存の直前スナップショットの読み取り可能性を最優先で保護する**（レビュー指摘 3） | MUST | 13 章 + R3 |

---

## 4. 観測仕様

### 4.1 分類と周期

初期リリースの 4 カテゴリ（出典: 第3稿 14 章。周期・期限は Phase 0 実測で調整可）:

| カテゴリ | 対象 | 初期周期 | 初期実行期限 |
| --- | --- | ---: | ---: |
| `system` | ディスク、CPU、メモリ | 5 分 | 3 秒 |
| `runtime` | プロセス、ポート、NIC | 10 分 | 10 秒 |
| `inventory` | 開発用ディレクトリ容量 | 60 分 | 60 秒 |
| `connectivity` | 設定済み SSH ホスト | 15 分 | 1 ホスト 10 秒 |

期限は観測処理自身の制限であり、外部開発コマンドの実行期限管理ではない。

### 4.2 Collector 要件

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-COL-01 | Collector は OS 標準スケジューラーから実行される。エージェント非起動でもデバイスとスケジューラー稼働中は観測継続 | MUST | 14 章 |
| REQ-COL-02 | `res status`/`context`/診断 Query/Plugin Hook/DB 読み取り/古いデータ発見を契機とする暗黙の再計測を開始しない MUST NOT。Stale-While-Revalidate は採用しない。古いデータは古いものとして返す | MUST | 14 章 |
| REQ-COL-03 | `res refresh` による明示的更新を提供し通常の参照経路から分離。同一カテゴリ計測が進行中なら新規開始しない。最低再計測間隔内の成功済み計測は結果を再利用する | MUST | 14 章 |
| REQ-COL-04 | 同一カテゴリ・対象の Collector は同時に 1 つだけ実行される。SQLite 書き込み排他とは別に計測重複防止の最小限ローカル排他機構を使ってよい。カテゴリ別独立とし、グローバルロックで長時間停止させない。排他機構は Collector 専用で、エージェント・開発プロセスの実行調整へ転用しない MUST NOT | MUST | 14 章 |
| REQ-COL-05 | 通常の定期計測回数はエージェント数・Hook 発火数・Query 数に依存しない MUST。エージェント 20 個でも計測回数は 1 個と同じ。明示的手動更新には別途頻度制限を適用 | MUST | 14 章 |
| REQ-COL-06 | スリープ中に観測のため強制復帰しない。復帰後にスリープ期間中の全観測を再実行しない。欠落期間は欠落として扱い、現在必要な観測を一度実行する方式を優先 | MUST | 14 章 |
| REQ-COL-07 | OS 固有スケジューラー設定を利用。複数カテゴリを一つの定期起動で処理する方式とカテゴリ別実行方式を比較してよい。プロセス起動回数削減だけを目的に長い計測が短い計測を妨げる構造にしない。初期実装は常駐サービスを要求しない | MUST | 14 章 |

### 4.3 System Collector

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-SYS-01 | ストレージ観測: ボリューム識別子・マウント位置・総容量・利用可能・使用容量・FS 種別・観測環境。原則ローカル永続ストレージ対象。ネットワークマウント・疑似 FS を無制限走査しない | MUST | 15 章 |
| REQ-SYS-02 | CPU 観測: 論理 CPU 数・CPU 使用状況・OS 提供の負荷指標。CPU 率算出に連続観測が必要な場合は OS の適切な計測方法または前回カウンター値を使い、不必要な長時間待機をしない。前回値が無ければ取得不能として扱う | MUST | 15 章 |
| REQ-SYS-03 | メモリ観測: 総メモリ・利用可能・スワップ・取得可能な OS 固有メモリ圧力。Linux available / macOS memory pressure / Windows available physical の意味を区別 | MUST | 15 章 |
| REQ-SYS-04 | 保存済み観測から直近 1 時間・24 時間・最大 7 日・現在値・最小/最大/平均・観測点数・期間変化量を取得可能にする。観測不足・長時間欠落を高精度連続状態として表示しない。ストレージ減少傾向は示してよいが高度な枯渇予測モデルは不要 | MUST | 15 章 |

### 4.4 Runtime Collector

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-RUN-01 | プロセス観測: PID・生成時刻・親 PID・プロセス名・CPU・メモリ・実行ファイル・作業ディレクトリ。管理者権限を必須とせず、権限で取得不能な項目は欠損として扱う | MUST | 16 章 |
| REQ-RUN-02 | プロセス診断: メモリ/CPU 上位・長時間存在・指定 PID の問い合わせ。長時間稼働=異常・孤立・ハングと判定しない。アプリ固有の応答状態を保証しない | MUST | 16 章 |
| REQ-RUN-03 | ポート観測: TCP LISTEN・UDP bind・ローカルアドレス・ポート・所有 PID・取得可能なプロセス情報。追加の OS 固有コマンド調査なしに所有者確認可能にする。使用中=競合と判定せず、初期実装は指定ポート占有状態を返す | MUST | 16 章 |
| REQ-RUN-04 | ネットワーク観測: NIC 識別・接続状態・受信/送信バイトカウンター・取得可能なリンク情報。累積カウンター差分から観測期間転送量を算出。カウンターリセット・再起動・IF 消失・観測欠落を考慮。仮想 IF を無条件合算し同一通信を重複集計しない。プロセス別通信量・パケットキャプチャ・帯域測定・通信内容取得は行わない MUST NOT | MUST | 16 章 |

### 4.5 Inventory Collector

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-INV-01 | 設定された開発用ディレクトリを対象（Git 親 dir・Rust ビルド成果物・JS 依存・パッケージキャッシュ・mise 等ツールチェーン・開発ログ・一時成果物・設定仮想ディスク）。ホーム全体・ルート FS を無条件再帰走査しない MUST NOT | MUST | 17 章 |
| REQ-INV-02 | カテゴリ合計だけでなく実際のパス・容量・分類・観測時刻・取得可能な更新時刻・測定方式・測定精度・走査完全性を必須出力。各走査ルートの容量上位対象を取得。保存件数: 各ルート最大 50・全体最大 500・CLI 標準表示 10 | MUST | 17 章 |
| REQ-INV-03 | 親子ディレクトリの重複合計をしない。ハードリンク・APFS クローン・スパース・圧縮で論理サイズと物理使用容量が異なり得る。正確な物理使用量を取得不能なら概算値として扱う。取得サイズをそのまま回収可能容量とみなさない | MUST | 17 章 |
| REQ-INV-04 | 既知構成・設定ルールから決定論的に分類（`rust-build-artifact`/`javascript-dependency`/`package-cache`/`toolchain`/`git-worktree`/`log`/`temporary-artifact`/`virtual-disk`/`other`）。LLM 分類を必要としない。曖昧な対象は `other`/未分類 | MUST | 17 章 |
| REQ-INV-05 | 同一ルートの重複走査をしない。シンボリックリンク循環を防止し既定では先を再帰走査しない。別 FS への走査拡張を明示的に制御。取得不能ディレクトリを結果に反映。実行期限で終了。部分結果を完全なインベントリとして公開しない MUST NOT | MUST | 17 章 |
| REQ-INV-06 | ボリューム空き容量変化を走査頻度調整に利用してよいが、全体不変は個別不変を意味しない。一定期間ごとに完全再計測 | MUST | 17 章 |
| REQ-INV-07 | 大容量の既知生成物・キャッシュを確認候補として示してよいが、候補=削除可能ではない。worktree 未使用・変更保全・キャッシュ安全削除・プロセス安全停止を観測情報だけで断定しない | MUST | 17 章 |

### 4.6 Connectivity Collector

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-CON-01 | 明示設定された SSH ホストのみ定期確認。`~/.ssh/config` 全ホストを自動追加しない。初期設定の接続先一覧は空 | MUST | 18 章 |
| REQ-CON-02 | 既存 OpenSSH クライアントと既存 SSH 設定を利用。独自 SSH 認証処理を実装しない MUST NOT。設定解決に `ssh -G` を利用してよいが接続試験ではない。接続成立確認には実際の非対話通信が必要 | MUST | 18 章 |
| REQ-CON-03 | 認証付き疎通確認の基本: `ssh -n -T -o BatchMode=yes -o ConnectTimeout=3 -o ConnectionAttempts=1 -o StrictHostKeyChecking=yes -o ClearAllForwardings=yes -o PermitLocalCommand=no <configured-host> <probe-command>`。ホスト名・引数をシェル文字列へ無条件連結せず引数配列で安全実行。接続多重化・認証設定との相互作用を Phase 0 で確認 | MUST | 18 章 |
| REQ-CON-04 | OpenSSH ConnectTimeout は総実行時間を制限できない可能性があるため、Collector 自身がプローブ全体の実行期限を管理する。本ツール自身の子プロセス管理であり外部開発コマンド監督ではない | MUST | 18 章 |
| REQ-CON-05 | 状態分類: reachable / timeout / connection_refused / dns_failure / authentication_failed / host_key_error / proxy_failure / remote_command_failed / unknown_failure / not_checked。正確な分類不能時は `unknown_failure`。OpenSSH エラーメッセージを安定した機械可読契約として扱わない | MUST | 18 章 |
| REQ-CON-06 | 失敗時バックオフ: normal 15 分、failure 1 → 30 分、failure 2+ → 60 分。認証失敗・ホスト鍵エラーでは設定変更または明示的再確認まで長時間バックオフを優先し、対象ホストのセキュリティ対策・認証ログへ悪影響を与えない | MUST | 18 章 |
| REQ-CON-07 | SSH 到達性観測とリモート内部リソース状態取得は別機能。プローブ成功でリモートのディスク・メモリ正常と判断しない。定期プローブを理由にリモート側 DB の取得・同期をしない MUST NOT | MUST | 18 章 |

### 4.7 Windows / WSL2

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-WSL-01 | Windows ホストと WSL 環境の SQLite DB は分離。双方の OS から同一 WAL DB を直接開く方式は禁止 MUST NOT | MUST | 19 章 |
| REQ-WSL-02 | WSL から Windows 側状態が必要な場合、Windows 側 CLI を Windows 実行ファイルとして呼ぶ方式を第一候補（例: `res.exe status --json`）。新規計測を発生させない。**`res.exe` 呼び出しは WSL 側 Collector の定期収集時にのみ行い、読み取りコマンドはプロセス起動・接続待機を行わず保存済み結果を返す。収集時の各 interop 呼び出しには独立した実行期限を設け（初期値 20 秒）、未導入・タイムアウト・エラー時は `HOST_CAPACITY_UNKNOWN` を出力しつつ WSL 自身の状態取得は正常終了（終了コード 0）させる**（レビュー指摘 5、Issue #102 で収集側フェッチへ改訂） | MUST | 19 章 + R5 |
| REQ-WSL-03 | 区別する: WSL ゲスト FS 容量・仮想ディスク容量上限・ホスト上 VHDX サイズ・VHDX が存在する物理ボリューム空き容量。固定的に C ドライブを対象とせず実際の VHDX 配置に基づく。配置情報を取得不能なら Windows 側容量を正しく関連付けられないことを明示 | MUST | 19 章 |
| REQ-WSL-04 | Windows 側が保持する物理ホスト情報を WSL 側 Collector が独自に計測し直さない。Collector は Windows 側正本の読み取り専用 CLI 経由で定期的に参照し、結果を WSL 側 DB に保存する。WSL 側と Windows 側の観測情報は別々の取得時刻を保持 | MUST | 19 章 |
| REQ-WSL-05 | WSL 観測継続のためだけに停止中の WSL インスタンスを Windows 側から強制起動しない。WSL 非稼働期間は観測欠落として扱う | MUST | 19 章 |

---

## 5. 診断・CLI

### 5.1 診断モデル

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-DIA-01 | 診断は観測結果から決定論的に導出。各結果に code/severity/target/observed_at/freshness/evidence/message を含め、必要に応じ CLI コマンド・Skill を含める | MUST | 20 章 |
| REQ-DIA-02 | severity は info/warning/critical。鮮度・取得失敗を severity だけで表現しない | MUST | 20 章 |
| REQ-DIA-03 | 初期診断コード: `DISK_LOW`, `DISK_CRITICAL`, `DISK_DECLINING`, `LARGE_BUILD_ARTIFACTS`, `LARGE_CACHE`, `MEMORY_LOW`, `CPU_SUSTAINED_HIGH`, `SSH_UNREACHABLE`, `SSH_AUTH_FAILED`, `PORT_IN_USE`, `DATA_STALE`, `COLLECTION_FAILED`, `INVENTORY_INCOMPLETE`, `HOST_CAPACITY_UNKNOWN`。汎用ルールエンジン・独自 DSL を作らず、明確な型と関数による診断規則を優先 | MUST | 20 章 |
| REQ-DIA-04 | 初期閾値: ディスク warning=20 GiB 以下または 10% 以下 / critical=5 GiB 以下または 2% 以下。メモリ warning=2 GiB 以下または 10% 以下 / critical=512 MiB 以下または 3% 以下。CPU warning=直近 3 回の新鮮な観測で 85% 以上（critical は初期実装で未定義）。OS 固有指標・デバイス容量に応じ設定変更可能。絶対容量閾値は開発用途対象ボリュームの既定値で小容量システム予約パーティションへ無条件適用しない。**CPU 条件は「直近 3 回の観測がすべて `stale_after_seconds` 以内であり、かつ隣接する観測間隔が `interval_seconds * 2` 以内であること」とする**（観測欠落またぎの誤発火防止。レビュー指摘 9） | MUST | 20 章 + R9 |
| REQ-DIA-05 | 大容量キャッシュの存在を容量枯渇の確定原因と断定しない。診断結果は観測事実と改善候補を区別する | MUST | 20 章 |

### 5.2 CLI 契約

公開コマンド（出典: 第3稿 21 章）: `status`, `disk`, `cpu`, `memory`, `processes`,
`ports`, `network`, `ssh`, `context`, `refresh`, `doctor`, `setup`, `uninstall`。
抽象的な `inspect` への集約はせず具体的問題を直接指定できる体系とする。
内部では共通 Query・Renderer・引数処理を再利用する。

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-CLI-01 | 読み取り系（`status`/`disk`/`cpu`/`memory`/`processes`/`ports`/`network`/`ssh`/`context`）はシステム計測・SSH 接続開始・FS 走査・プロセス停止・DB スキーマ変更・設定変更・スケジューラー登録変更を MUST NOT。`doctor` は導入状態の軽量直接検査を行ってよいが暗黙の詳細計測・SSH プローブは行わない | MUST | 21.3 章 |
| REQ-CLI-02 | 読み取り系の共通オプション `--json`/`--help`、時系列対応コマンドに `--since <duration>`。`disk --top/--volume`、`processes --sort/--top`、`ports --port`、`ssh --host` 等を提供。履歴を持たない詳細インベントリを履歴があるように表示しない | MUST | 21.4 章 |
| REQ-CLI-03 | `refresh` は `system`/`runtime`/`inventory`/`connectivity`/`all` を受け付け、未指定時は軽量な `system`。`all` は設定・有効化済みカテゴリのみ対象。明示更新にも重複防止と最小再計測間隔を適用。制限を無視する `--force` は初期実装で提供しない MUST NOT | MUST | 21.5 章 |
| REQ-CLI-04 | 終了コード: 0 正常、1 実行時エラー、2 不正引数、3 対象データ/設定非存在、4 DB 利用不能・破損、5 観測処理の失敗/部分失敗。warning/critical のリソース状態自体は Query 失敗を意味しない。`refresh` が既存結果を再利用した場合も正常処理 | MUST | 21.6 章 |
| REQ-CLI-05 | 標準出力: 通常=人間向け、`--json`=構造化、診断上の実行時エラー=標準エラー。JSON 出力に装飾・進捗・ANSI カラーを混入させない。**`res refresh --json` の各カテゴリ結果には `action` フィールド（`executed`/`reused_fresh`/`skipped_in_progress`/`failed`）を含め、再計測・再利用・スキップ・失敗を機械可読に区別する**（レビュー指摘 6） | MUST | 21.7 章 + R6 |
| REQ-CLI-06 | `--json` 出力は共通エンベロープ（`schema_version`/`environment`/`generated_at`/`data`/`findings`/`issues`）を持つ。個々の観測結果は metric/resource_key/value/unit/observed_at/availability/freshness/quality を持つ。JSON スキーマと診断コードは外部利用者が依存する公開契約として管理し、破壊的変更にはスキーマバージョン更新を必要とする。SQLite 内部テーブルを公開 API としない。外部ツールの DB 直接読み取りは互換性を保証する正式接続方式としない | MUST | 22 章 |

### 5.3 診断出力例

容量不足・ポート・SSH・時系列の出力は、第3稿 23 章の例が満たすべき性質を規定する:
具体的確認対象（実パス・分類・測定値・観測時刻）が分かること、カテゴリ合計のみで
再探索を求めないこと、プロセス停止・ポート解放の安全性を判断しないこと、接続結果の
鮮度と次回確認予定を区別すること、サンプル平均と時間加重平均を混同せず集計方法を
明記すること、観測欠落を明示すること。

---

## 6. Agent Plugin

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-PLG-01 | 対応ランタイムでセッション開始時にエージェント向け環境情報を自動提供。CLI 探索・実行を指示するだけの実装は不合格 | MUST | 24, 26 章 |
| REQ-PLG-02 | 長時間セッションで適切な Hook 経由の情報更新を可能にする。初期設定は 15 分の最低通知確認間隔。非同期通知非対応ランタイムは次に利用可能な Hook で確認。常に正確な時刻での通知を主張しない | MUST | 26 章 |
| REQ-PLG-03 | セッション開始時に短い環境要約を提供。正常時に全メトリクス・詳細プロセス一覧を注入しない。状態変化がない限り同一通知を繰り返さない。正常を理由に初回環境認識機能を削除しない | MUST | 26 章 |
| REQ-PLG-04 | 問題の存在・具体的観測値・必要な確認対象を短く提供。抽象的警告に留めない | MUST | 26 章 |
| REQ-PLG-05 | 通知に重要な観測情報の鮮度を反映。古い値を最新状態として提示しない。Collector 利用不能時に正常通知を生成しない | MUST | 26 章 |
| REQ-PLG-06 | 通知重複防止に必要最小限の情報（最終確認時刻・最終通知した主要診断コードと重要度・内容識別値）を扱ってよい。ランタイム提供のセッション状態を優先。**Hook 間で状態保持が必要な場合、一時状態の保存先は OS 標準テンポラリ領域または `<data-dir>/ephemeral/` に限定し、書き込み時に TTL（初期値 24 時間）超過の他セッション古いファイルを回収する。通知重複防止専用でありエージェント登録・実行管理・タスク履歴に使用しない。永続的エージェント管理 DB を作成しない。セッション状態を保持できないランタイムでは毎回通知せず利用 Hook を限定する**（レビュー指摘 7） | MUST | 26 章 + R7 |
| REQ-PLG-07 | 通知条件: 初回環境情報・新規重要診断・重要度上昇・重要問題解消・状態利用不能・継続重大問題の再通知間隔到達。小さな変動で毎回通知しない。重大問題再通知間隔の初期値は 60 分 | MUST | 26 章 |
| REQ-PLG-08 | 通知予算: 通常開始時おおむね 80 トークン以内、通常異常おおむね 150、重大複数問題最大 300 トークン相当。実トークン数はモデル依存のため文字数/UTF-8 バイト数の上限も設ける。件数制限を設け詳細は CLI 参照。パス省略時も識別可能性を維持 | MUST | 26 章 |
| REQ-PLG-09 | 全 Hook でシステム計測を行わない MUST NOT。通知確認期限未到達でも頻繁 Hook で毎回 CLI 起動する構成を避ける。Hook プロセス起動自体を避けられない場合は累積コストを評価。通知頻度を抑制できない Hook 方式は採用しない | MUST | 26 章 |
| REQ-PLG-10 | Plugin 非存在・失敗・CLI 未発見・DB 読込不可でも既存開発コマンドを停止させない MUST NOT。Plugin の終了コードを外部コマンド実行可否判定に使用しない | MUST | 26 章 |

ランタイム互換性: skill-graph の現行設計・配布方式を参考にするが、実装を調査せず互換と仮定しない。
対象候補は Claude Code / Codex / Cursor / OpenCode / その他実利用ランタイム。Phase 0 で利用中
ランタイムとバージョンを特定し互換性表（Session start / Session resume / Context compaction /
Periodic opportunity / Context injection / Hook trust / Execution cost）を作成する。
対応しない機能を架空アダプターで実装済み扱いしない MUST NOT（出典: 第3稿 25 章）。

---

## 7. 設定・導入・運用

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-CFG-01 | 初期設定形式は TOML。設定スキーマ案は第3稿 27 章の構造（`schema_version`、`[identity]`、`[collection.*]`、`[storage]`、`[thresholds.*]`、`[notification]`、`[[inventory.roots]]`、`[[ssh.hosts]]`）に従う。ディレクトリ・SSH ホストの例は実機設定に合わせ変更。配布物の標準設定で実在する特定個人環境のパス・ホスト名を無条件有効化しない | MUST | 27 章 |
| REQ-CFG-02 | 不正設定は明示的に報告し黙って既定値へ置き換えない。秘密鍵・パスワード・トークンを設定に保存しない。OS 固有パス展開規則を定義。設定値とデータスキーマのバージョンを管理。プロジェクトごとの設定ファイルを必須としない。設定変更で Collector 対象が変化した場合、古い結果を現在の有効対象と混同しない | MUST | 28 章 |
| REQ-OPS-01 | `res setup` は設定・データ領域初期化、DB 初期化、OS スケジューラー登録、設定検証、導入状態表示を行う。複数回実行でスケジューラー登録が重複しない。実行時に他開発ツールの設定を無断変更しない。**Windows Task Scheduler 登録時はコンソールウィンドウが表示されない実行方式を確認する**（レビュー指摘 8。対話セッションで console サブシステム exe を起動すると既定でコンソールが割り当てられる。S4U/非表示設定等の検証を Phase 0・Phase 6 で行う） | MUST | 29 章 + R8 |
| REQ-OPS-02 | `res doctor` は CLI バージョン・SQLite バージョン・設定妥当性・DB 利用可否・スケジューラー登録有無・最終計測時刻・計測エラー・状態保存容量・有効カテゴリを確認。`doctor` 実行だけで設定変更・復旧処理を開始しない | MUST | 29 章 |
| REQ-OPS-03 | `res uninstall` は本ツールが登録した定期実行設定を解除。状態 DB・設定ファイルは既定で保持し、データ削除は明示オプション。他ツール・ユーザー作成のスケジューラー登録・設定を削除しない | MUST | 29 章 |

OS 標準の仕組みを優先: macOS=launchd、Windows=Task Scheduler、Linux=systemd user
timer、WSL=利用可能な Linux 側スケジューラー。WSL で systemd 非有効時に対応済みと
仮定しない MUST NOT（出典: 第3稿 29 章）。

---

## 8. Resource Efficiency Skill

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-SKL-01 | 一般的リソース効率化知識は aude-skills 配置を第一候補（仮称 `resource-efficiency`）。既存 Skill の責務と採用中 aude-skills バージョンを調査したうえで新規追加か既存統合か決定。Resource Utility 固有操作方法は本プロジェクト側ドキュメントを正本とする。Skill は Resource Utility 導入を前提としない | MUST | 30 章 |
| REQ-SKL-02 | 目的: リソース削減自体ではなく、必要な価値・品質・再現性・変更保全を維持した効率的構成の選択観点を提供。Design/Operate/Recover/Complete の全段階を対象 | MUST | 31 章 |
| REQ-SKL-03 | 必須知識領域: ビルド成果物（cargo clean 条件・target 管理・sccache・キャッシュ共有/ロック・再生成コスト・不要フルビルド削減・target 無条件共有回避）、Git worktree（変更保全・リモート反映・未コミット/未追跡確認・成果物保護・使用中識別・安全削除・Worktrunk 等）、開発ツール（キャッシュ再利用・依存重複削減・mise 未使用整理・使用中ツールチェーン保護・互換性維持の設定改善）、計算・時間（適切な並列数・タイムアウト・起動/総実行期限の区別・無意味な再試行回避・重複検証削減・最小十分検証・リリース検証集約）、接続性（OpenSSH 設定・接続期限・再利用・反復試行抑制・ポート所有者確認・不要サーバー整理・大容量転送削減）、生成物・メディア（画像形式選択・原本/配信分離・プロキシ・コーデック/解像度・ログ圧縮/ローテーション・証跡保持期間） | MUST | 32 章 |
| REQ-SKL-04 | 構造: 単一 Skill＋必要な分野別参照を第一候補（`resource-efficiency/SKILL.md` + `references/`）。aude-skills 既存構成・責務・発火精度を調査し、関連知識が既存 Skill にあれば重複記述を避ける。複数 Skill 常時読込必須の構造にしない。**改善手法の記述契約: 解決する問題・適用条件・保護対象・利用する既存ツール・実行方法・副作用/再生成コスト・効果確認方法・適用禁止条件を明示。コマンド名列挙だけの Skill は不合格** | MUST | 33〜34 章 |

---

## 9. 技術構成・安全性・性能

### 9.1 技術構成

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-TECH-01 | 採用技術: Rust、CLI=clap、serde、SQLite（rusqlite 第一候補）、設定=TOML、システム情報=sysinfo＋必要な OS 固有 API、ディスク走査=既存ライブラリ/ユーティリティ比較、ポート=既存 Rust ライブラリ/OS 標準機能、SSH=OpenSSH、ローカル排他=OS 標準ファイルロック等、定期実行=OS 標準スケジューラー、Plugin=対象ランタイム標準機構。非同期ランタイムは初期必須依存としない。並行化は標準ライブラリ・限定的並列で十分か先に検討 | MUST | 35 章 |
| REQ-TECH-02 | 既存ユーティリティ再利用候補: sysinfo、dua/dust、OS 標準 du、netstat2 等ライブラリ、lsof、ss、Windows 標準ネットワーク API、OpenSSH、Worktrunk、Cargo/パッケージマネージャー既存機能。再利用は依存追加自体を目的としない。対象 OS 対応・正確性・必要権限・実行時間・累積リソース消費・配布容易性・出力安定性・ライセンス・保守状況で選択。外部コマンドのテキストパースが不安定なら既存ライブラリ/OS API を使う。既存ツールをラップした別名コマンド集合にしない。独自価値は観測共有・正規化・限定時系列・診断・エージェント通知に置く | MUST | 36 章 |
| REQ-TECH-03 | コード構成は責務分離（`src/` 配下 cli/application/domain/storage/collectors/platform/diagnostics/rendering/configuration/scheduler は概念例）。初期実装は単一 crate を優先。複数 crate 分割・内部プラグイン基盤・汎用抽象化は実際の境界と必要性確認まで導入しない | SHOULD | 37 章 |

### 9.2 安全性・非侵襲性

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-SEC-01 | 初期リリースの通常機能は観測・保存・診断・通知。外部環境への変更操作は対象外。ファイル/dir 自動削除・外部プロセス停止・worktree 自動削除・Git commit/push 自動実行・開発ツール設定変更・SSH 設定/認証情報変更を禁止。本ツール自身の設定・観測 DB・スケジューラー登録は管理対象として変更可。初期リリース後に改善操作を追加する場合は操作固有の保全条件と受入契約を定義。汎用削除・修復エンジンを先行開発しない MUST NOT | MUST | 39 章 |
| REQ-SEC-02 | 通常の観測 DB にパスワード・API キー・アクセストークン・秘密鍵・プロセス環境変数・完全コマンドライン・SSH 認証情報・通信内容を保存しない。ファイルパス・ホスト名等の診断必要情報は保存可だが外部公開前提でないことを明記。Plugin からモデルへの通知はエージェントサービスへ送信され得るため必要最小限の情報とし、除外対象・パス表示制御を設定可能にする | MUST | 40 章 |
| REQ-SEC-03 | ファイル名・dir 名・プロセス名・SSH エラー等の外部由来データを命令として扱わない。制御文字・改行・ANSI エスケープで CLI 出力・Agent Context が破損しないようにする。エージェント提供時はデータと指示を区別できる形式に整形 | MUST | 41 章 |
| REQ-SEC-04 | Collector 停止・DB 破損・データ期限切れ・Plugin 異常終了・CLI アンインストール・SSH プローブ失敗・非対応 OS 情報取得失敗は既存開発環境の停止につながってはならない MUST NOT | MUST | 42 章 |

### 9.3 性能・運用予算

| ID | 要求 | 規範 | 出典 |
| --- | --- | --- | --- |
| REQ-PERF-01 | 初期設計・検証目標: 通常ローカル Query p95 50ms 以内、Context 生成 p95 100ms 以内、System Collector p95 1 秒以内・実行期限 3 秒、主 DB 通常 16 MiB 以内・データ領域総容量通常 32 MiB 以内、詳細走査の Hook 起因実行 0 回、SSH プローブの Hook 起因実行 0 回、定期計測重複実行 0 回、マシン間状態同期通信 0 回、常駐プロセス 0 個。OS 差が大きい場合は Phase 0 で妥当な予算を設定。測定なしに緩和しない。WSL からの Windows exe 起動・SSH 越し Query は通常ローカル Query と分けて計測 | MUST | 43 章 |
| REQ-PERF-02 | 単一コマンド時間だけでなく累積コストを 24 時間または代表稼働期間で測定: Collector/Query/Plugin 起動回数・CPU 時間・disk I/O 量・通信量・SSH プローブ回数・最大メモリ・DB 容量・通知回数・通知トークン量 | MUST | 44 章 |
| REQ-PERF-03 | エージェント数 0/1/5/10/20 で、同一デバイス・周期・設定下の通常定期計測回数がエージェント数に依存しない MUST。「計測回数 O(1)」と「プロダクト全体負荷 O(1)」を混同しない | MUST | 45 章 |

---

## 10. 受入条件

`AT-xx` は初期リリースの必須受入条件（出典: 第3稿 54 章、レビュー指摘による修正を含む）。

| ID | Given / When / Then（要約） |
| --- | --- |
| AT-01 | エージェント非起動で OS スケジューラー観測実行 → SQLite に新規観測記録 |
| AT-02 | 正常な観測 DB が存在し `res status` を 100 回実行 → 新規システム計測 0 回。**加えて: 最後の Collector が正常終了し `-wal`/`-shm` が存在しない状態の DB に対し Query（`res status`）がエラーなく正常終了すること**（R1） |
| AT-03 | 20 利用者が並列 Query → 観測回数増加なし・一貫結果 |
| AT-04 | 読み取り処理中に Collector が新観測コミット → 読み取り Tx 内結果が途中で変化しない |
| AT-05 | 時間のかかる Inventory 走査中に System Collector 完了 → Inventory 完了を待たず System 結果を保存。**加えて: Inventory 大量更新（500 件＋履歴削除）と System 書き込みが同時タイミングで発生しても `SQLITE_BUSY` で失敗せず両方コミットされること**（R2） |
| AT-06 | 古い観測結果が新しい結果より後に保存されようとする → 最新状態が古い値へ巻き戻らない。**`started_at` が古いバッチが後からコミットされた場合、`collection_state.latest_observation_id` および Query の最新結果が古い値へ巻き戻らないこと**（R4） |
| AT-07 | 同一カテゴリ Collector 稼働中に定期実行と複数手動更新が重なる → 同一対象への重複計測が開始されない |
| AT-08 | データが鮮度期限超過 → Query/Plugin 参照で stale 表示・新規計測は開始されない |
| AT-09 | 過去の成功データ存在時に最新観測失敗 → 過去値と最新失敗状態を区別取得 |
| AT-10 | OS が一部メトリクス取得不能 → unsupported/unavailable 表示・ゼロ偽装なし |
| AT-11 | 既知大容量ビルド成果物複数存在時に Inventory 結果取得 → 容量上位の実パス・分類・測定値を表示 |
| AT-12 | Inventory が実行期限/権限エラー到達 → 部分結果が完全な最新インベントリとして扱われない |
| AT-13 | 複数時点のストレージ/メモリ観測存在時に `--since` 指定 → 期間内観測値と適切な集計結果 |
| AT-14 | 既知プロセスが TCP ポート LISTEN 中 → Runtime Collector 観測後 `res ports --port` でポートと取得可能な所有者情報を確認 |
| AT-15 | SSH 接続先が応答しない → 定期プローブが規定期限内に終了し失敗状態と次回確認時刻を記録 |
| AT-16 | SSH が認証失敗/ホスト鍵エラー → 定期プローブで対話入力・無制限再試行・ホスト鍵自動承認が発生しない |
| AT-17 | Windows/WSL で異なる容量情報存在時に各環境状態取得 → 物理ホスト容量とゲスト容量が混同されず正本参照元が明確。**加えて: Windows 側 `res.exe` が未導入または異常終了しても WSL 側 `res status` が失敗せず `HOST_CAPACITY_UNKNOWN` を含む結果を返すこと**（R5） |
| AT-18 | 対応 Agent Plugin 導入済みでエージェントセッション開始 → CLI を要求しなくても状態要約を受け取る |
| AT-19 | 状態不変で多数 Hook イベント発火 → 同一内容通知が無制限に繰り返されない |
| AT-20 | セッション開始後にディスク状態が warning→critical 変化 → 次の通知機会で重要度変化と確認対象を通知 |
| AT-21 | 保存済み状態存在時に Plugin が通知生成 → Collector 実行・ファイル走査・SSH プローブが発生しない |
| AT-22 | 保持期限超過の観測履歴存在時に定期メンテナンス → 古いデータ回収・保存容量が無制限増加しない。**加えて: 長期間のセッション繰り返し後、Plugin 通知重複防止用一時ファイルが TTL 経過後に回収され無制限に蓄積しないこと**（R7） |
| AT-23 | Collector が DB 更新中に異常終了 → 次回起動と Query で未コミット部分結果が公開されず、DB が利用可能か明確なエラーを返す |
| AT-24 | DB 書き込み容量不足時に観測保存 → データ取得・保存失敗が明確に報告され無制限再試行しない。**加えて: `SQLITE_FULL` で Collector が失敗した後も直前の成功スナップショットに対する `res status`/`res context` が正常に読み取れること**（R3） |
| AT-25 | プロセスや SSH 設定に秘密情報存在時に観測・保存・通知 → 秘密情報が DB や Agent Context に含まれない |
| AT-26 | Resource Utility 停止/アンインストール状態で既存開発コマンド実行 → 従来と同じ実行経路で動作 |
| AT-27 | `res setup` 実行済みで再度 `res setup` → スケジューラー登録・計測回数が重複しない |
| AT-28 | 容量不足や不要と思われるプロセス検出時に Collector/Query/Plugin 通常動作 → 外部ファイル削除・外部プロセス停止・Git 操作が実行されない |
| AT-29 | 具体的な大容量パスとプロジェクト状況をエージェントへ与えリソース効率化 Skill 利用 → 必要な保全確認を行い適切な改善方法を選択 |
| AT-30 | 代表的デバイス利用状況と複数エージェント環境で一定期間稼働 → 定められた観測・通知・容量予算を満たす |
| AT-31 | （R1 由来・AT-02 内包ではなく独立確認用）Collector 正常終了直後（`-wal`/`-shm` 非存在）の DB に対し Query 接続が `query_only` で開き、読み取り成功・書き込み試行が拒否されること |
| AT-32 | （R6 由来）最小再計測間隔内に `res refresh --json` 実行 → 終了コード 0 かつ `action: reused_fresh` が返り新規計測が行われない。他カテゴリの `action` 値も仕様どおり区別されること |

補足の受入項目（AT とは別枠・検証チェック項目）:

- 診断ユニットテスト: 観測間隔に大きな欠落がある 3 サンプル（全て 85% 以上）では
  `CPU_SUSTAINED_HIGH` が発火しないこと（R9）
- Phase 6 Windows 実機検証: 定期実行時にコンソールウィンドウが表示されないこと（R8）

---

## 11. 実装フェーズ（出典: 第3稿 46〜53 章）

実装開始条件: 第三者レビュー完了と重大指摘解消（本書で完了）、プロダクト定義・非目標確定、
技術的未確認事項の検証計画化（Phase 0 証跡 `docs/verification/phase0/`）、採用
aude-skills のバージョン・固定 SHA 特定（v0.14.1 / `2ac7951`）、skill-graph 現行設計調査、
対象リポジトリと開発・リリース運用確定、正式名称決定（`res` で確定済み）。

| Phase | 内容 | 終了条件 |
| --- | --- | --- |
| 0 Feasibility | 実環境調査・SQLite・Collector・WSL・Plugin・Inventory 検証 | 主要技術選定が根拠付きで確定し実装不能要件が隠蔽されていない |
| 1 Core Storage & System | CLI 基本構造・設定/環境識別・SQLite 初期化/マイグレーション・観測バッチ/数値メトリクス・System Collector・`status`/`disk` 基本/`cpu`/`memory`/`refresh system`/履歴参照/鮮度/重複防止 | システム状態が正確に記録され更新処理と複数参照処理が独立成立 |
| 2 Autonomous Collection & Plugin | OS スケジューラー統合・`setup`/`uninstall`/`doctor`/`context`・対応ランタイム Plugin・初回/周期通知・重複排除 | エージェント非存在でも計測継続。エージェントが CLI を明示利用しなくても状態受領。Hook 起因の追加計測なし。初期実用垂直スライス成立 |
| 3 Actionable Storage Diagnosis | Inventory Collector・設定ルート・容量上位対象・既知成果物分類・走査負荷制限・部分結果管理・`disk` 詳細診断 | 容量不足に対し実際に調査すべき具体パスを取得。全体走査の繰り返しなしに改善候補認識 |
| 4 Runtime & Connectivity | Runtime Collector・プロセス/ポート診断・ネットワーク観測・Connectivity Collector・SSH 非対話プローブ・バックオフ・Windows/WSL 正本参照 | 指定ポート利用状況・主要プロセス・ネットワーク・SSH 状態を保存済みデータから取得。リモート同期・外部実行制御不要 |
| 5 Resource Efficiency | aude-skills 側の Skill 整備（他 Phase と並行可） | 具体的リソース問題に対し品質・安全性・変更保全を維持した改善方法を選択可能 |
| 6 Release Verification | 全必須機能統合・リリース候補確定後に包括評価 | 全対象 OS 動作・実機計測精度・長時間運用・複数エージェント・同時更新/参照・Windows/WSL・Plugin 実通知・累積消費・実問題解決能力・導入/アンインストール。未実施のリリース検証を成功扱いしない |

通常の ticket PR では変更範囲に応じた静的解析・局所テスト・契約テストを実施し、
各 Issue で全 OS 実機検証やフルリリース検証を繰り返さない（出典: 第3稿 53 章）。

---

## 12. 実用性評価（出典: 第3稿 55〜57 章）

導入前後の同等開発負荷を A: 現環境 / B: 既存ツール設定改善後 / C: Resource Utility 追加 /
D: Plugin 自動通知追加 / E: resource-efficiency Skill 追加 の構成で比較し、各構成の効果を
可能な範囲で分離する。既存設定改善の効果を `res` の効果と誤認しない。

成功判定 9 条件: エージェント独立計測・環境単位正本・重複計測抑制・自動状態受領・
具体的問題箇所の特定・状況応じた効率化・既存環境への依存/実行制約不増・本ツール自身の
累積消費が十分小さい・実際の調査/障害対応/人間介入コスト改善。

`res` は実行制御基盤ではないため OOM・容量枯渇の完全防止を保証しない。
防止を主張する場合は実環境評価による効果提示を必要とする。
