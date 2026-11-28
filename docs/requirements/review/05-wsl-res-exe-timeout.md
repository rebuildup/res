# R5: WSL2 から Windows 側 `res.exe` を呼ぶ際のタイムアウト・未導入時契約

- 重要度: Medium
- 出典: `input/device-resource-utility-review-v3.md` 指摘 5（該当箇所 WSL-02、WSL-03、43 章、AT-17）

## 指摘の要旨

WSL から `res.exe status --json` を呼ぶ方式は妥当だが、①Windows 側未導入、
②WSL の Windows Interop 無効、③Defender 等で起動遅延、の場合のタイムアウト値と
フォールバックが未定義。ハングや全体エラーで WSL 自身の状態すら取得できなく
なる恐れ。独立した短い実行期限（例: 1000ms）を設け、未導入・タイムアウト・
エラー時は `HOST_CAPACITY_UNKNOWN` を出力しつつ WSL 自身の状態取得は終了
コード 0 で正常終了させることを推奨。

## 一次情報による確認

- Phase 0 証跡 `docs/verification/phase0/P0-03-wsl-interop.md`: `wsl` 経由の
  Windows 実行ファイル起動は約 200ms のオーバーヘッドを実測。数百 ms〜数秒の
  遅延があり得るという指摘の前提と整合。
- `HOST_CAPACITY_UNKNOWN` は REQ-DIA-03 の初期診断コードに既存であり、
  REQ-DATA-11 の「取得不能を正常扱いしない」枠組みとも整合する。

## Disposition

**accepted**

独立タイムアウト＋`HOST_CAPACITY_UNKNOWN` フォールバックは既存の診断コード・
鮮度モデルにそのまま乗る設計で、技術的問題はない。

## 反映先

- `spec.md`: REQ-WSL-02（実行期限・フォールバック・終了コードの MUST を追記）
- `spec.md`: AT-17（`res.exe` 未導入/異常時の WSL 側結果を明記）
