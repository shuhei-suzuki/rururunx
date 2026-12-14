# Issue #149 子孫ソケットの EOF 観測期限

要件は [Issue #149 要件定義](../requirements/issue-149-requirements.md)。

## 判断

- `read_descendant` の入口で単調時計 `Instant` の現在時刻に `DESCENDANT_READ_TIMEOUT`（2 秒）を足し、`read_descendant_until` に渡す。読み取りが `Ok` を返した直後に `Instant::now() >= deadline` を検査し、成立すれば `TimedOut` を返す。期限前ならバイト数をそのまま返し、3 つの呼び出し元は引き続き `0` を EOF として要求する。期限ちょうどを失効とするのは、残り時間が 0 の場合に `EINTR` の再試行を打ち切る既存の判定と揃えるため。
- 接続時に設定した `SO_RCVTIMEO` の 2 秒は、カーネルでの個々の受信待ちに適用される。観測期限は補助関数の入口から数えるため、初回読み取りが始まるまでの差や、再設定が `EINVAL` になって元の待ち時間が使われる場合に、両者の満了時刻はずれうる。読み取り後の判定で遅い成功を拒否する。補助関数自体が期限までに必ず戻ることや、相手が接続を閉じた時刻までは保証しない。
- 初回読み取りの前に受信タイムアウトを再設定すると、すでに相手が閉じた接続を macOS で読む経路に `EINVAL` が再び入りうる。設定は接続時と `EINTR` 後のままにする。`EINTR` 後は残り時間があれば再設定し、`InvalidInput`（`EINVAL`）の場合は既存どおり読み進める。その他の設定エラーと、`WouldBlock`・`TimedOut` を含む `EINTR` 以外の読み取りエラーは、そのまま呼び出し元へ返す。
- `EINTR` の後は、受信タイムアウトの再設定を済ませた直後にもう一度期限を確かめ、過ぎていれば読み取りに入らずに `TimedOut` を返す。期限が切れた後に読み取りを始めて、補助関数が期限より長く待つことを避ける。
- 既存の観測開始点と 2 秒の余裕を維持し、成功経路の追加処理は読み取り直後の時刻取得と比較だけにする。停止とランタイム終了の試験はそれぞれの処理が戻ってから読み、自然終了の試験はリーダーの解放直後に読み始める。読み取りを実行するスレッドの再開が期限以降にずれ込めば、先に届いていた EOF でも失敗しうる。これは観測期限の一部とし、猶予を足さない。実機での揺らぎは既存の 3 試験で確認する。

## テスト方針

- `descendant_eof_after_a_passed_deadline_times_out` は `UnixStream::pair()` を作り、現在時刻を期限として取得した後、同じスレッドで相手を閉じて `read_descendant_until` を呼ぶ。空のソケットで EOF をすぐ読める状態を作り、`TimedOut` を検査する。相手を閉じる順序と単調時計で期限に達したことを保証するため、睡眠・別スレッド・シグナルの注入は不要。
- `descendant_eof_arriving_after_the_deadline_is_rejected` は、期限を 200 ms 先に決めてから、相手を閉じるスレッドを起動する。このスレッドは単調時計が期限に達するまで待ってから相手を閉じるので、EOF は必ず期限の後に観測される。試験が確かめるのは «期限の後の成功を受け入れない» こと（結果が `Err` であること）だけで、エラーの種類は確かめない。閉じるスレッドが受信タイムアウト（10 秒）を超えて遅れると読み取りは `WouldBlock` で終わるが、それも期限の後の成功ではないので、正しい実装はスレッドの実行順や負荷に関わらず通る。種類まで固定すると実行順に左右されるため、`TimedOut` の種類は前の試験（スレッドを使わない）で確かめる。期限の判定を読み取りの前だけに移す変異（149-D2）は、読み取りを期限の前に始めた場合に `Ok(0)` を返して落ちる。期限を決めてから読み取りを始めるまでに 200 ms 以上止まると、その変異でも読み取りの前に `TimedOut` になり見逃しうる。これは変異の検出の揺らぎで、正しい実装の判定には影響しない。変異の実行の結果は検証の記録に残す。
- 期限ちょうどの境界（`>=` と `>` の違い）は試験で固定しない。期限を取得してから比較するまでに単調時計は必ず進むため、境界だけを狙う観察点が無い。`>=` は `EINTR` の再試行を打ち切る既存の `is_zero()` の判定と揃えた実装上の判断とする。
- 通常の 2 秒の経路は既存の 3 試験で確認する。macOS と Linux で `cargo test --locked -p rrx --test adapter -- --test-threads=1` を実行する。特に macOS では停止済みの相手から EOF を読む経路を確認する。実行の結果は [検証の記録](../verification/issue-149.md) に書く。

## 変異の計画

| ID | 変異 | 試験と期待結果 |
|---|---|---|
| 149-D1 | `read_descendant_until` から `Ok` に対する期限判定の match アームだけを削る | 2 つの回帰テストが `Ok(0)` を受けて失敗する（`unwrap_err()` の panic `called Result::unwrap_err() on an Ok value`） |
| 149-D2 | 期限の判定を読み取りの後から読み取りの前へ移す | `descendant_eof_arriving_after_the_deadline_is_rejected` が `Ok(0)` を受けて同じ panic で失敗する |
| 149-D3 | `EINTR` の後の再確認を外す | 実行しない。`EINTR` を決まった時点で起こす手段が無い。外しても、読み取り後の判定が期限の後の成功を拒否する性質は保たれる。変わるのは、期限が切れた後に読み取りを始めて待つ時間が延びうることと、その追加の読み取りが `EINTR` 以外のエラー（例えば `WouldBlock`）を返せば、そのエラーが `TimedOut` の代わりにそのまま返ることだけで、コードを読んで確かめる |

D1 と D2 は単独で入れ、対象の試験を `cargo test --locked -p rrx --test adapter <試験名> -- --exact` で流し、狙った panic の文面で落ちたことを記録してから元に戻す。

## 影響範囲分析

`rg` で `read_descendant`、`DESCENDANT_READ_TIMEOUT`、`launch_redirected_descendant`、`set_read_timeout`、`SO_RCVTIMEO`、`EOF`、`descendant` を追跡した。下記の行番号は基点 `25f901d4` のもの。

| 対象 | 参照と影響 |
|---|---|
| `read_descendant` | `crates/rrx/tests/adapter.rs` の停止（351 行）、自然終了（671 行）、ランタイム終了（851 行）の 3 試験。いずれも読み取りの成功を EOF の判定に使う。新しい `read_descendant_until` はこの補助関数と 2 つの回帰テストだけから呼ぶ。自然終了の試験では、リーダーを解放する FIFO への書き込みの失敗を、socket の読み取りの失敗と分けて報告する |
| `DESCENDANT_READ_TIMEOUT` | 同ファイルの `read_descendant`（567 行）と `launch_redirected_descendant`（637 行）。同じ 2 秒を観測期限と最初のソケット設定に使う。起動補助の呼び出し元も上記 3 試験だけ |
| `crates/rrx-spawn-hygiene/src/tests/eof_observation.rs` の `poll_read`（154 行） | 類似箇所。継承されたパイプの EOF を非ブロッキングで観測する。ポーリング後、読み取り直前に期限を確認するため、観測時刻を厳密に判定するなら読み取り後の確認も検討できる。別クレートの期限・キャンセル・観測結果の契約と併せて扱う別 Issue 候補 |
| `crates/rrx/tests/project_api.rs` の `c_s3d4_list_own_timeout_is_unavailable_and_reaped_before_response`（535 行） | 子孫が出力パイプを開いた状態で、応答までに Git の子プロセスが回収されることを確認する。判定に使うのは子プロセスの生存状態と応答で、EOF の観測期限は設けていない |

製品のクリーンアップ処理・公開契約にはこのテスト補助の呼び出し元がない。マスター設計書の更新箇所は無し。`doc/design/master/agent-adapter.md` と `doc/design/master/agent-execution.md` の関連記述は製品のクリーンアップを扱っている。
