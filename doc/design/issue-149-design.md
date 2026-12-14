# Issue #149 子孫ソケットの EOF 観測期限

要件は [Issue #149 要件定義](../requirements/issue-149-requirements.md)。

## 判断

- `read_descendant` の入口で単調時計 `Instant` の現在時刻に `DESCENDANT_READ_TIMEOUT`（2 秒）を足し、`read_descendant_until` に渡す。読み取りが `Ok` を返した直後に `Instant::now() >= deadline` を検査し、成立すれば `TimedOut` を返す。期限前ならバイト数をそのまま返し、3 つの呼び出し元は引き続き `0` を EOF として要求する。期限ちょうどを失効とするのは、残り時間が 0 の場合に `EINTR` の再試行を打ち切る既存の判定と揃えるため。
- 接続時に設定した `SO_RCVTIMEO` の 2 秒は、カーネルでの個々の受信待ちに適用される。観測期限は補助関数の入口から数えるため、初回読み取りが始まるまでの差や、再設定が `EINVAL` になって元の待ち時間が使われる場合に、両者の満了時刻はずれうる。読み取り後の判定で遅い成功を拒否する。補助関数自体が期限までに必ず戻ることや、相手が接続を閉じた時刻までは保証しない。
- 初回読み取りの前に受信タイムアウトを再設定すると、すでに相手が閉じた接続を macOS で読む経路に `EINVAL` が再び入りうる。設定は接続時と `EINTR` 後のままにする。`EINTR` 後は残り時間があれば再設定し、`InvalidInput`（`EINVAL`）の場合は既存どおり読み進める。その他の設定エラーと、`WouldBlock`・`TimedOut` を含む `EINTR` 以外の読み取りエラーは、そのまま呼び出し元へ返す。
- 既存の観測開始点と 2 秒の余裕を維持し、成功経路の追加処理は読み取り直後の時刻取得と比較だけにする。停止とランタイム終了の試験はそれぞれの処理が戻ってから読み、自然終了の試験はリーダーの解放直後に読み始める。読み取りを実行するスレッドの再開が期限以降にずれ込めば、先に届いていた EOF でも失敗しうる。これは観測期限の一部とし、猶予を足さない。実機での揺らぎは既存の 3 試験で確認する。

## テスト方針

- `descendant_eof_at_or_after_deadline_times_out` は `UnixStream::pair()` を作り、現在時刻を期限として取得した後、同じスレッドで相手を閉じて `read_descendant_until` を呼ぶ。空のソケットで EOF をすぐ読める状態を作り、`TimedOut` を検査する。相手を閉じる順序と単調時計で期限に達したことを保証するため、睡眠・別スレッド・シグナルの注入は不要。
- 通常の 2 秒の経路は既存の 3 試験で確認する。macOS と Linux で `cargo test --locked -p rrx --test adapter -- --test-threads=1` を実行する。特に macOS では停止済みの相手から EOF を読む経路を確認する。今回の執筆作業ではコンパイルとテストは未実施。

## 変異の計画

| ID | 変異 | 試験と期待結果 |
|---|---|---|
| 149-D1 | `read_descendant_until` から `Ok` に対する期限判定の match アームだけを削る | `descendant_eof_at_or_after_deadline_times_out` が `Ok(0)` を受けて失敗する。通常版の成功と変異版の失敗を確認し、判定を復元して再実行する |

単独実行は `cargo test --locked -p rrx --test adapter descendant_eof_at_or_after_deadline_times_out -- --exact` を使う。変異版はアサーションの失敗を確認する。

## 影響範囲分析

`rg` で `read_descendant`、`DESCENDANT_READ_TIMEOUT`、`launch_redirected_descendant`、`set_read_timeout`、`SO_RCVTIMEO`、`EOF`、`descendant` を追跡した。下記の行番号は基点 `25f901d4` のもの。

| 対象 | 参照と影響 |
|---|---|
| `read_descendant` | `crates/rrx/tests/adapter.rs` の停止（351 行）、自然終了（671 行）、ランタイム終了（851 行）の 3 試験。いずれも読み取りの成功を EOF の判定に使う。新しい `read_descendant_until` はこの補助関数と回帰テストだけから呼ぶ |
| `DESCENDANT_READ_TIMEOUT` | 同ファイルの `read_descendant`（567 行）と `launch_redirected_descendant`（637 行）。同じ 2 秒を観測期限と最初のソケット設定に使う。起動補助の呼び出し元も上記 3 試験だけ |
| `crates/rrx-spawn-hygiene/src/tests/eof_observation.rs` の `poll_read`（154 行） | 類似箇所。継承されたパイプの EOF を非ブロッキングで観測する。ポーリング後、読み取り直前に期限を確認するため、観測時刻を厳密に判定するなら読み取り後の確認も検討できる。別クレートの期限・キャンセル・観測結果の契約と併せて扱う別 Issue 候補 |
| `crates/rrx/tests/project_api.rs` の `c_s3d4_list_own_timeout_is_unavailable_and_reaped_before_response`（535 行） | 子孫が出力パイプを開いた状態で、応答までに Git の子プロセスが回収されることを確認する。判定に使うのは子プロセスの生存状態と応答で、EOF の観測期限は設けていない |

製品のクリーンアップ処理・公開契約にはこのテスト補助の呼び出し元がない。マスター設計書の更新箇所は無し。`doc/design/master/agent-adapter.md` と `doc/design/master/agent-execution.md` の関連記述は製品のクリーンアップを扱っている。
