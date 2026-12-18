# Issue #154 残る EOF 観測期限

要件は [Issue #154 要件定義](../requirements/issue-154-requirements.md)。

## 判断

- `poll_read` に単調時計 `Instant` の絶対期限を渡す。`inheritance_observation` の ready 用は stdout を取り出して読み取りを始める直前、EOF 用は ready と `before` を確かめた後の `drop(write)` の直後に、それぞれ 2 秒を足して決める。EOF 用の期限を読み取りスレッドに渡すため、スレッドの起動・実行開始までの待ちや読み取り端の非ブロッキング設定も期限に含まれる。2 秒の定数は両方の呼び出し元で共用する。ready の待ちや `before` の確認にかかった時間は EOF の期限に含めない。
- #149 と同様に、読み取りに成功した直後の時刻で `>= deadline` を判定する。`poll_read` のループ先頭と poll の後のキャンセル・期限確認は維持する。`Ok(0)` と `Ok(n)` の処理の前に、期限に達していれば `ReadOutcome::LateRead { purpose }` を返す。期限内なら従来どおり `Eof`、`ReadyClosed`、`Ready`、`ReadyMismatch`、`UnexpectedData` または次の読み取りへ進む。`Interrupted` とその他の I/O エラーの扱いを維持する。`WouldBlock` は従来どおり `attempted_read = true` とする。
- 明示的に遅い読み取り成功を区別するのは、#89 の観測結果の分類（[P4 の設計](issue-89-p4-design.md) の EOF observation contract）を守るため。読み取りが成功しても、期限後の観測からは期限時点で書き込み端が開いていたか判断できない。EOF の `LateRead` は既存の `eof_valid` で拒否されて `NoResult` になる。ready の `LateRead` は、他の観測が正常なら既存の `ready != ReadOutcome::Ready` の条件で `Setup` になる。ready の前提を確立できなかった場合の既存の分類を保つため、`classify_inheritance` は変更しない。読み取り試行を伴う通常の `Deadline { purpose: Eof, attempted_read: true }` の分類は維持する。poll だけの満了、読み取りを始める前の失効、エラー、キャンセル、チャネルと join の不一致を `DelayedEof` にしない。`receive_reader`、子の生存確認、内側と外側の所有者の回収・分類順は従来どおり。
- `b4_stdin_eof` のマーカー待ちを同ファイルの `wait_for_stdin_eof(path, deadline)` に取り出す。`h.started().await` が戻った直後に `tokio::time::Instant::now() + Duration::from_secs(10)` を決める（起動準備の間は数えない）。各回の `path.exists()` の直後に `now >= deadline` なら失敗、期限内に存在したなら成功、それ以外なら既存の 10 ms の間隔で期限まで待つ（`sleep_until` の時刻は期限以下にする）。外側の `timeout` をこのループで代える。失敗時はこれまでと同じく `request_stop`、`wait`、`h.close` を済ませてから panic する。成功時の子の終了・出力・stdin の内容の検査を保つ。実際の stdin の閉鎖は製品側の監視タスク内で行われるため、ここで数えるのは起動成功後のマーカー観測時間である。

## 採用しなかった案

- poll の直後の確認だけを使う案。非ブロッキングの `read` でも、その前後でスレッドが止まれば期限後に成功を観測するため、#149 と同じ問題が残る。
- EOF 用の期限をスレッドの中で設定する案。親の書き込み端を閉じてから読み取りを始めるまでに経過した時間が抜ける。ready の前や子を起動する前に共通期限を設定する案では、逆に EOF を観測できる状態を作るための準備時間まで数えてしまう。purpose ごとに一度だけ期限を決める。
- 期限後の `Ok(0)` をそのまま `Deadline { attempted_read: true, .. }` とする案。`classify_inheritance` はこの型を遅い EOF の証拠に使う。遅い成功を明示的な観測失敗として返すことで、変異の検出に誤って使われることを防ぐ。
- マーカー待ちで `timeout_at` に置き換えるだけの案。Tokio の `timeout` は内側の future が成功を返せば、期限の満了を検査する前に成功を返しうる。マーカーの有無を取得した後の判定が必要。

## 影響範囲分析

`crates/` 全体で `EOF`、`observe_eof`、`wait_for_eof`、`stdin-eof`、`read` / `read_to_end` / `read_exact` / `read_line` / `read_to_string`、`Ok(0)`、`BrokenPipe`、`PollFlags::HUP`、`Instant`、`deadline`、`timeout` とパイプ・ソケットの閉鎖を追跡した。行番号は基点 `68f0a63f` のもの。EOF を期限付きで受け入れる試験経路は次のとおり。

| 対象 | 期限後の受理 | 事象と期限の開始 |
|---|---|---|
| `crates/rrx-spawn-hygiene/src/tests/eof_observation.rs:154` の `poll_read`（EOF） | 有り。213 行の判定の後、223 行で読んだ EOF を 226–230 行で返す | 親の書き込み端を閉じる `controls.rs:232` より後、読み取りスレッド内の設定後（179 行）。開始が早すぎる欠陥は無いが、この間の遅れが期限に含まれない |
| 同じ `poll_read`（ready） | 有り。`ReadyClosed` と、最後のバイトを読んだ `Ready`（228、239–240 行）のいずれも読み取り後の確認が無い | stdout の観測時（`controls.rs:224` の呼び出し内、設定後の 179 行）。EOF 用の期限とは独立し、子の起動前から数えてはいない |
| `crates/rrx/src/state/execution/pipeline/tests/b4.rs:238` の `b4_stdin_eof` | 有り。243–248 行の `timeout` の内側が先にマーカーの存在を返すと、期限後でも `Ok(())` になりうる | `h.started().await`（241 行）の後。起動成功後のマーカー観測の開始点は正しい |
| `crates/rrx/tests/adapter.rs:565` の `read_descendant` と 569 行の `read_descendant_until` | 無し。572 行で全ての `Ok` を確認する | #149 の読み取り補助の入口。停止（351 行）、リーダーの解放（716 行）、ランタイムの破棄（896 行）の後に呼ばれ、事象の準備前には始まらない |

変更する補助と呼び出し元、結果・設定の消費者は次のとおり。

| 対象 | 参照と影響 |
|---|---|
| `crates/rrx-spawn-hygiene/src/tests/eof_observation.rs` の `poll_read`（154 行）、既存の 2 秒（179 行） | `crates/rrx-spawn-hygiene/src/tests/controls.rs` の `inheritance_observation` の ready（224 行）と EOF（246 行）が全呼び出し元。両方に期限を渡す。50 ms の poll（196 行）とキャンセル・I/O の処理を共用する |
| `inheritance_observation`（`controls.rs:161`） | `inheritance`（155 行）から呼ばれ、`worker`（426 行）で結果を出す。`worker_input`（`eof_observation.rs:504`）から C1 / C2a / C2f と `CONTROLS` の全 fault / normal 対照を受ける。`controls.rs:518`、522、541 行の `c1`、`c2a`、`c2f` と `eof_observation.rs:530` の `observation_failures_have_normal_worker_pairs` がこれらの実 worker を検査する。C1 / C2f は macOS のみ |
| `ReadOutcome`（`eof_observation.rs:41`）、`ReaderExit`（74 行）、`TransportOutcome`（86 行） | `controls.rs:246–257` の送信・join 用の値、258 行の `receive_reader`（`eof_observation.rs:254`）、268 行の `classify_inheritance`（同 295 行）が消費する。`LateRead` にも既存の値の比較・転送・join の一致条件と分類を適用する。`classify_inheritance` のもう一つの呼び出し元は同 589 行の `incomplete_or_conflicting_reader_evidence_is_no_result` |
| `Fault`（`eof_observation.rs:106`）、`CONTROLS`（382 行） | 遅れて開始する読み取りの回帰用 fault を同 504 行の `worker_input` と 530 行の正常対照付き worker 試験が受け取る。`controls.rs:232–239` の親側で読み取りスレッドの起動を遅らせる。既存の `ReadyDeadline`、`InactiveDeadline` などの意味を保つ |
| `b4_stdin_eof`（`crates/rrx/src/state/execution/pipeline/tests/b4.rs:238`） | 新しいマーカー待ちの呼び出し元はこの試験と回帰テスト。`Harness::started`（147 行）、`launch`（123 行）、`close`（153 行）は他の多くの試験でも使われるため変更しない。マーカーを作るのは `crates/rrx/tests/support/pipeline_cli.c:65–66` で、`getchar()` が EOF を返した後である。他のファイル出力とマーカーの意味を変えない |
| `read_descendant_until`（`crates/rrx/tests/adapter.rs:569`） | 565 行の補助と 600、622 行の回帰テストが呼ぶ。565 行の補助の全呼び出し元は上表の 3 試験。2 秒の定数（630 行）は 566 行の期限と `launch_redirected_descendant` の 680 行のソケット設定で共用される。#149 の実装・開始点・テストを維持する |

関連して見つかった次の経路には、今回の変更対象となる EOF 観測の期限が無いか、製品コードの契約を検査している。

- `eof_observation.rs:254` の `receive_reader` は 50 ms ごとに受信し、スレッドが終わった場合にもう一度チャネルを確認する。50 ms は受信の周期で、EOF の絶対期限ではない。EOF の時刻判定は生産側の `poll_read` が担う。外側の 20 秒の worker 期限（`crates/rrx-spawn-hygiene/src/tests/owner.rs:124`）は worker 全体の起動前から数える別の期限である。
- `crates/rrx/src/adapter/inspection.rs:208` の試験専用 `Stream::drain` は製品の `drain_recorded`（212 行）の 1 回の読み取りを呼ぶ。785 行の試験は出力の上限を検査する。製品の `drain_recorded` は 238 行で EOF の事実を記録するが、試験専用 `complete`（301 行）からも呼ばれる `complete_recorded`（309 行）は両方の読み取りと終了状態の確認後、332 行で期限を確認してから成功を返す。796 行の retained writer 試験もこの製品の期限を検査する。製品側の診断上の EOF の記録は変更しない。
- `crates/rrx/src/cli/transport.rs:252` の `read_to_end` は 250 行で書き込み端を閉じた in-memory duplex から残りのデータを読む。期限が無い。`crates/rrx/src/cli/daemon/tests.rs:289` の EOF（315 行）は応答無しを作るための fixture で、判定は `StopOutcome` である。
- `crates/rrx/tests/project_api.rs:535` の出力パイプを開いた子孫の試験は #149 の調査のとおり、EOF の時刻でなく子の回収と応答を検査する。`crates/rrx/src/codex/session.rs:5669` の synthetic child の `socket.next()` の 3 秒は応答保持モードの fallback で、EOF の受理を検査するものではない。
- `crates/rrx-spawn-hygiene/src/tests/api_wiring.rs:187` などの通常ファイルの読み取りには EOF 観測期限が無い。
- `crates/rrx-spawn-hygiene/src/tests/controls.rs:343–358` の stdio 対照は stdout と stderr を `read_to_string` で EOF まで読む。読み取りの期限が無いため対象外とする。
- `crates/rrx-process-tracker/src/macos/host.rs:158`、235、275 行の `read_line` は子の出力から PID や ready を読む。読み取りの期限が無いため対象外とする。
- `crates/rrx/src/execution/pipeline/custody/tests.rs:139–142` の `read_line` と `crates/rrx/tests/daemon_native.rs:489–490` の `lines()` は子の出力から PID などを読む。読み取りの期限が無いため対象外とする。

製品の公開契約やマスター設計書の更新箇所は無し。#89 の分類契約と #149 の観測期限の契約は維持する。

## テスト方針

- `poll_read` のループを、時計と 1 バイトの読み取りを引数で差し替えられる同ファイル内の補助に置き、通常は `Instant::now` と `File::read` を使う。試験専用モジュールの中だけの差し替えとする。空のパイプを作り書き込み端を閉じ、実際に EOF を読む。試験の時計はループの入口と poll の後では期限前を返し、読み取りが成功した時点で同じスレッドから期限ちょうどに進める（`Cell` で時刻を保持する）。読み取り前の判定を通った後の `Ok(0)` を `LateRead` とすることを検査する。purpose を EOF と ready の両方で試し、ready の最終バイトを同じように期限後に読んだ場合も検査する。時計を進めない正常対照では `Eof` または `Ready` になる。睡眠や別スレッドの実行時刻には依存しない。
- 遅い観測の結果を分類器に渡す試験を追加する。正常な group・ready・生存確認・一致する受信と join のもとで EOF が `LateRead` の場合に `NoResult` を検査する。同じ試験の正の対照で `Deadline { purpose: Eof, attempted_read: true }` が `DelayedEof` になることを検査し、正常の EOF は既存の worker 対照で確かめる。
- `CONTROLS` に EOF reader の開始遅れの fault と normal の組を加える。`controls.rs` の親側で `drop(write)` の直後に期限を取得し、fault の場合だけ `std::thread::spawn` の前にその期限に達するまで単調時計を確認しながら待つ。期限は更新せず、そのまま読み取りスレッドを経て `poll_read` に渡す。書き込み端が継承されない正常な worker と同じ条件で、`Deadline { purpose: Eof, attempted_read: false }` と `NoResult`、完全な回収、mutant kill に数えられないことを既存の `observation_failures_have_normal_worker_pairs` で確かめる。新 fault では回収後に `P4C EOF reader start delayed transport={transport:?}` の行も出し、専用の witness `P4C EOF reader start delayed transport=Received(Deadline { purpose: Eof, attempted_read: false })` で `EOF_INACTIVE_DEADLINE` と区別する。normal では `Eof` と `Pass` を検査する。ready や閉鎖前の生存確認の前に EOF 用の期限を設定する経路が無いことは、`poll_read` の 2 つの実呼び出し元を読んで確認する。
- マーカー待ちの回帰テストは `#[tokio::test(start_paused = true)]` と既存の一時ディレクトリを使う。起動準備や製品タスクは起動しない。観測開始時に期限を決め、期限前にマーカーが存在する場合に成功すること、マーカーの生成を期限ちょうど又は期限後まで遅らせた場合に失敗することを確かめる。同じ絶対期限を渡し、期限後に初めて補助が実行される場合も含める。実際の `b4_stdin_eof` で起動後の期限設定、通常の終了・入力内容、失敗時の回収の経路を確認する。

## 変異の計画

| ID | 変異 | 試験と期待結果 |
|---|---|---|
| 154-D1 | `Ok` の読み取り後の期限判定を削る（又は読み取り前に移す） | 時計を進めるパイプの回帰テストに `Eof` / `ReadyClosed` / `Ready` が返り失敗する |
| 154-D3 | `classify_inheritance` で EOF の `LateRead` を `DelayedEof` にする | 遅い観測の分類の試験が `DelayedEof` を受けて失敗する |
| 154-D4 | EOF 用の渡された期限を `poll_read` 内の `Instant::now() + 2 秒` に戻す | `observation_failures_have_normal_worker_pairs` の開始を遅らせる fault の worker が `Eof` と `Pass` を返し、期待する `NoResult` と異なって失敗する。読み取り側の新しい期限内に EOF が観測できる負荷で実行する |
| 154-D4b | EOF 用の期限を読み取りスレッドの入口で作る（親側の待機はそのまま、スレッドの入口で `Instant::now() + 2 秒` を作って `poll_read` に渡す） | `observation_failures_have_normal_worker_pairs` の開始を遅らせる fault の worker が 154-D4 と同様に `Eof` と `Pass` を返し、期待する `NoResult` と異なって失敗する |
| 154-D5 | マーカーの存在を期限判定より先に成功として返す | 期限切れでマーカーが存在する回帰テストが成功を受けて失敗する |
| 154-D6 | マーカー待ちの入口で 10 秒の期限を作り直す | 期限後に初めて補助を実行する回帰テストが成功を受けて失敗する |

ready の `LateRead` は既存の `Setup` の経路で扱うため、154-D3 は EOF の分類だけを対象とする。

変異を一つずつ入れて該当する試験を実行し、狙った結果の不一致で失敗したことを記録して元に戻す。通常の回帰テストは、`cargo test --locked -p rrx-spawn-hygiene -- --test-threads=1` を macOS で、`cargo test --locked -p rrx --lib state::execution::pipeline::tests::b4:: -- --test-threads=1` も macOS で確認する。Linux は全件確認で `rrx-spawn-hygiene` を並列に実行する。`b4` のモジュールは macOS 専用なので、マーカー待ちの回帰テストは Linux では実行されない。期限の回帰テストが試験プロセス自身の中で作るパイプは、別の試験の子へ継承されないよう `std::io::pipe` で作る。Linux では作成と同時に CLOEXEC が付く。macOS では作成の後に付くので僅かな隙間があるが、規定の検証は試験を 1 つずつ流すため競合しない。最終の全件確認は `CLAUDE.md` の `scripts/local-ci.sh` に従い、結果は `doc/verification/issue-154.md` に書く。本設計時点では実行していない。

## 既知の限界

- 判定するのは読み取り又はマーカー確認の直後の観測時刻である。パイプが実際に閉じた時刻、マーカーが実際に生成された時刻、スレッドが期限までに必ず戻ることまでは保証しない。親の書き込み端の閉鎖と直後の時刻取得の間にも僅かな差がありうる。マーカーの観測開始より前に製品側が stdin を閉じていた場合は、観測開始後の期限で判定する。
- poll の 50 ms の待ちやスレッドの再開が期限を越えることはありうる。既存の外側の回収期限を維持する。期限を過ぎた観測は、その前に EOF が到着していた場合も失敗になる。
- 実 worker の試験では、期限に達するまで開始を遅らせる fault の正しい結果は実行順に依存しないが、通常対照や 154-D4・154-D4b の変異は既存の 2 秒・外側の 20 秒の中で実行できることが前提である。負荷による別の失敗で変異を検出したことにしない。
- EOF 用の期限を ready や閉鎖前の生存確認より前に設定する、又はマーカー用の期限を `Harness::new` より前に設定するなど、準備時間も数える変異は試験では検出しない。`poll_read` の 2 つの実呼び出し元と `b4_stdin_eof` 内の期限設定を読んで、観測を始める事象の後に期限を設定していることを確認する。
