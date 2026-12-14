# Issue #139 Git private-pool 監査の設計

## 原因分析

先行する macOS のホスト全件実行の作業記録（非公開の 5 回）のうち 3 回で監査子が失敗した。リポジトリの記録で確かめられるのは、#141 の全件実行での 1 回と、#114 の監査の単独実行 5 回のうちの 2 回である。5 秒の期限を設定した `printf` と `exit 0` の操作が、成功を期待した箇所で `OwnershipMismatch / Git ownership preflight failed` を返した。このメッセージに達するには、観測、清掃、回収、出力取得が成功し、回収の `ExitStatus::success()` が偽である必要がある。期限切れと観測失敗は、その分岐に達する前にそれぞれ `Timeout` と `SessionLost` になる。記録から終了コードとシグナル終了の区別はできない。 [git_owner/tests.rs:4](../../crates/rrx/src/adapter/git_owner/tests.rs#L4) [git_owner.rs:1101](../../crates/rrx/src/adapter/git_owner.rs#L1101) [git_owner.rs:1170](../../crates/rrx/src/adapter/git_owner.rs#L1170) [git_owner.rs:1219](../../crates/rrx/src/adapter/git_owner.rs#L1219) [macOS の記録](../verification/issue-141.md)

**別のテストが子をシグナルする仮説。** Git のワーカーは `.process_group(0)` で起動し、直ちに保管した所有 `Child` からそのグループ番号を得る。`first_cleanup` は同じレコードで一度だけ実行され、ワーカーによる `Child::wait` より先にグループに `KILL` を送る。実行中のテストコンテキストは個別のプールを使う。`selected_owned_signal_result_parity_preserves_os_specific_unknown` は実際にそのグループをシグナルし、それから解決器へ渡す結果値を差し替える。macOS の `ProcessInspectionPlan` もワーカーから渡された同じ番号を使う。別グループへ移る fixture は自身が起動した anchor の番号を使い、後処理でその `Child` を直接終了させる。監査親が期限切れ時に扱うのは監査子自身のグループである。選択された経路に、回収済みの Git leader の番号を後からシグナル先に使う箇所や、ほかのテストの番号を採る箇所は見つからなかった。 [git_owner.rs:1354](../../crates/rrx/src/adapter/git_owner.rs#L1354) [git_owner.rs:1466](../../crates/rrx/src/adapter/git_owner.rs#L1466) [git_owner.rs:1404](../../crates/rrx/src/adapter/git_owner.rs#L1404) [git_owner.rs:1461](../../crates/rrx/src/adapter/git_owner.rs#L1461) [git_owner/tests.rs:151](../../crates/rrx/src/adapter/git_owner/tests.rs#L151) [git_owner/tests.rs:181](../../crates/rrx/src/adapter/git_owner/tests.rs#L181) [git_owner/tests.rs:873](../../crates/rrx/src/adapter/git_owner/tests.rs#L873) [inspection.rs:1268](../../crates/rrx/src/adapter/inspection.rs#L1268)

**観測の遅れで先に `KILL` する仮説。** `SIGCHLD` は再ポーリングのきっかけで、終了の証拠は対象 PID への `waitid(EXITED | NOWAIT | NOHANG)` の結果から得る。通常経路は `Some` を見てから清掃を依頼する。期限切れ、キャンセル、初期化失敗、所有の喪失では生きている子を清掃しうる。短いシェルがここで期限切れになった場合は、清掃と回収に成功しても観測エラーが優先される。記録された型から、観測の遅れによる通常の期限切れを除外できる。`waitid` が非終端状態を返した可能性や、観測したステータスと回収したステータスが一致しなかった可能性は、過去のログからは確認できない。 [git_owner.rs:534](../../crates/rrx/src/adapter/git_owner.rs#L534) [git_owner.rs:1100](../../crates/rrx/src/adapter/git_owner.rs#L1100) [git_owner.rs:1170](../../crates/rrx/src/adapter/git_owner.rs#L1170) [git_owner.rs:1273](../../crates/rrx/src/adapter/git_owner.rs#L1273) [git_owner.rs:1395](../../crates/rrx/src/adapter/git_owner.rs#L1395)

**負荷との関係。** ホスト側はテストボディを直列に実行するが、監査子は環境をクリアし、以前は `--test-threads` を指定せずに起動していた。一覧には 16 件の Git 操作を同時に起動する制御が複数あり、既定の並列度ではほかのテストボディのプロセス起動、観測、回収も重なる。確認できた要因は、負荷と相関する非成功ステータスと、親の並列度指定が子に伝わらない構成である。シェルを非成功で終了させた直接の原因、関与したテストの組、直列化の効果は未確認である。同じ macOS 上の小規模な libc `waitid` 確認では、入力待ちの直接子の `si_signo` は 0 で、正常終了 0 と意図的な終了 7 は回収結果に一致した。この確認は監査や実際の障害の再現には当たらない。 [CLAUDE.md:9](../../CLAUDE.md#L9) [git_owner/tests.rs:96](../../crates/rrx/src/adapter/git_owner/tests.rs#L96) [git_owner/tests.rs:250](../../crates/rrx/src/adapter/git_owner/tests.rs#L250) [git_owner/tests.rs:521](../../crates/rrx/src/adapter/git_owner/tests.rs#L521)

## 変更

macOS の監査子に `--test-threads=1` を明示し、監査のテストボディ同士の重なりを抑える。選択、除外、一覧件数、初期化と Drop 時の本番プール監査、各制御内の並行処理は維持する。Linux では既定の並列度で実行する。

監査中のみ、`OwnershipMismatch` のメッセージに、既存の `waitid` が返した `si_code`、終了コード、終了シグナルと、所有 `Child::wait` が返したステータスを付ける。成功や他の失敗の判定にこれらを使わない。観測と回収で同じ非成功が得られれば通常の清掃依頼より前に非成功が観測されている。観測が正常終了で回収がシグナル終了の場合は、観測から回収までの経路を調べる根拠になる。いずれの場合も、ステータス自体からシグナルの送信元は特定できない。

既存の `exit 7` の検査は、監査子の中では観測側の終了コード 7 と回収側の `exit status: 7` が診断に出ることを、監査の外では文面が従来どおりであることを確かめる。診断の片側が消えると監査子が失敗する。

監査親の待機は、成功した子を共有期限の後で初めて見た場合も失敗にする。回収済みの子にはシグナルを送らない。

## 影響範囲分析

| 変更点 | 呼び出し元と消費者 |
| --- | --- |
| 監査子の libtest 引数 | `destructive_private_controls_leave_fresh_production_pool_unchanged` の一覧取得子と監査実行子が同じ起動設定を使う。一覧と終了ステータスを親が照合し、ローカル検証は親の結果を集計する。選択先は Git owner のテスト群（scalar 制御を除外）、Grok reader のテスト群、Context の 4 件、macOS の adapter と Context の各 1 件。実行の重なりと所要時間に影響する。 [git_owner/tests.rs:59](../../crates/rrx/src/adapter/git_owner/tests.rs#L59) [git_owner/tests.rs:151](../../crates/rrx/src/adapter/git_owner/tests.rs#L151) |
| `PRIVATE_POOL_AUDIT_ENV` | 監査親が設定し、監査子の再帰防止、`assert_private_pool_isolation`、終了ステータスの診断が同じ環境変数を読む。 [git_owner/tests.rs:60](../../crates/rrx/src/adapter/git_owner/tests.rs#L60) [git_owner/tests.rs:102](../../crates/rrx/src/adapter/git_owner/tests.rs#L102) [git_owner.rs:241](../../crates/rrx/src/adapter/git_owner.rs#L241) [git_owner.rs:1223](../../crates/rrx/src/adapter/git_owner.rs#L1223) |
| `observe` の返値 | 直接の呼び出し元は `supervisor_work` のみ。監査用に数値を採った後、既存の観測成功・失敗へ戻す。`supervise`、ネイティブワーカー、清掃と回収、reader join は同じ順で進む。 [git_owner.rs:924](../../crates/rrx/src/adapter/git_owner.rs#L924) [git_owner.rs:1101](../../crates/rrx/src/adapter/git_owner.rs#L1101) |
| 監査中の `OwnershipMismatch` の診断 | `git_owner::run` の直接の入口は `git_owner/tests.rs` の `shell` と直接呼び出し、`adapter::bounded_git_raw_selected`、`adapter::bounded_git_raw_inner`。間接の消費者は Generic の所有権検証と scalar/raw ラッパー、Grok の検証・index digest、Context の `git_value_owned`、macOS の inspection plan を使う制御。エラー型と保持条件を維持し、監査時の診断テキストを拡張する。 [git_owner/tests.rs:4](../../crates/rrx/src/adapter/git_owner/tests.rs#L4) [git_owner/tests.rs:680](../../crates/rrx/src/adapter/git_owner/tests.rs#L680) [adapter.rs:1264](../../crates/rrx/src/adapter.rs#L1264) [adapter.rs:1413](../../crates/rrx/src/adapter.rs#L1413) [adapter.rs:1472](../../crates/rrx/src/adapter.rs#L1472) [adapter.rs:1536](../../crates/rrx/src/adapter.rs#L1536) [adapter.rs:1738](../../crates/rrx/src/adapter.rs#L1738) [ownership.rs:435](../../crates/rrx/src/adapter/grok/ownership.rs#L435) [grok/mod.rs:1560](../../crates/rrx/src/adapter/grok/mod.rs#L1560) [context.rs:566](../../crates/rrx/src/context.rs#L566) |

## ホスト検証と変異

1. macOS で通常時と、既知の失敗に近いホスト負荷下で次を実行する。同じ負荷条件で複数回比較し、対象 SHA、実行回数、各結果と監査子の経過時間を記録する。子の一覧の期待値は 45 件（44 実行、1 ignored）。Linux でも同じ親テストを実行し、42 件（41 実行、1 ignored）と `selected_owned_signal_result_parity_preserves_os_specific_unknown` の OS 固有分岐を確認する。最後にプロジェクトの通常のローカル検証を行う。

   ```sh
   cargo test --locked -p rrx --lib adapter::git_owner::tests::destructive_private_controls_leave_fresh_production_pool_unchanged -- --exact
   ```

2. 記録された失敗の切り分けでは、下記の各完全修飾名を上の `cargo test` のフィルターに使い、`--exact` で 1 件ずつ流す。最初の 5 件が記録された失敗で、残り 3 件は内部並行性と実シグナルを保つ制御。個別実行は親から起動される監査の代用にはならない。

   ```text
   adapter::git_owner::tests::binary_output_and_settled_error_clear_live_uncertainty
   adapter::git_owner::tests::active_ticket_poison_returns_unknown_without_releasing_its_record
   adapter::git_owner::tests::bookkeeping_poison_after_settlement_holds_slots_without_false_native_unknown
   adapter::git_owner::tests::actual_release_wake_after_expiry_keeps_waited_diagnostic_without_new_effects
   adapter::git_owner::tests::actual_worker_join_precedes_success_and_capacity_release
   adapter::git_owner::tests::sixteen_actual_owner_records_bound_all_four_job_lanes
   adapter::git_owner::tests::four_actual_git_operations_have_independent_native_and_reader_lanes
   adapter::git_owner::tests::selected_owned_signal_result_parity_preserves_os_specific_unknown
   ```

3. 次の変異を 1 つずつ適用し、親の `destructive_private_controls_leave_fresh_production_pool_unchanged` だけを実行する。各変異を戻し、復元後も同じ親テストを流す。

   | 変異 | 期待する観測 |
   | --- | --- |
   | macOS の `command.arg("--test-threads=1")` を外し、診断の追加を残す | 同じホスト負荷で以前のスケジューリングと比較できる。間欠的なので未再現の回は原因の立証や変異検出に数えない。 |
   | `git_owner::run` の `Some(test)` で private pool を選ぶ式を `production_pool()` に置き換え、テストフックを維持する | fresh な子の実際の失敗した起動が本番プールに 4 枠を保持し、`private controls changed production retained occupancy` で監査が失敗する。 |
   | 監査の `--skip` に `adapter::git_owner::tests::binary_output_and_settled_error_clear_live_uncertainty` を加える | `audit inventory changed` で一覧検査が失敗する。 |
   | 診断の観測側を `None` に置き換える（`observed_status` を使わない） | 監査子の `binary_output_and_settled_error_clear_live_uncertainty` が `, Some(7), ` を見つけられず失敗する。 |
   | 診断の回収側（`; reap={exit}`）を削る | 同じテストが `; reap=exit status: 7` で終わらないことで失敗する。 |

## 残る限界

ホスト負荷のすべてを隔離する構成ではない。監査子内の個別テストは引き続き複数の子を同時に起動できる。監査には一覧と実行で共有する 60 秒の期限があり、期限切れ時は所有する監査子グループへの清掃と回収を試みて失敗を報告する。カーネルや `Child::wait` が応答するまでの時間自体に上限を与える機構ではない。監査の合格は監査子内の本番プールの保持枠に関する証拠で、過去の失敗原因や OS 全体のプロセスの状態までは確定しない。

製品の経路で説明できる仮説が 1 つ残る。`observe` は `waitid(EXITED | NOWAIT | NOHANG)` の `Some` をそのまま終了として扱う（同じ形が `ProcessGroup::observe_exit` と、ほかの `waitid` の呼び出しにもある）。macOS が終了していない子に `Some` を返すことがあれば、所有者が生きている Git のグループに `KILL` を送り、回収はシグナル 9 になって同じ `OwnershipMismatch` になる。実行中の子に `None` が返ることは、パイプラインの B3 の試験が確かめている。負荷の下で例外が起きるかは確かめていない。直列化がこの経路の再現をどれだけ減らすかは測っていない。既定の並列度で診断付きの比較を行う作業は #156 に分ける。監査で再発すれば、診断の観測時の `si_code` と終了状態を回収時の状態と比べて、仮説を絞り込める。ただし観測した時点で子が生きていたか、`KILL` を誰が送ったかを、診断だけで独立に確かめることはできない。

`supervisor_work` の `tokio::select!` は、観測とキャンセルが同時に準備できたときに分岐を無作為に選ぶ。キャンセルで `KILL` した子を観測側が先に拾うと、自前のキャンセルが `OwnershipMismatch`（回収はシグナル 9）として公開された結果に残りうる。通常のキャンセルは `CallGuard` の破棄で起き、元の呼び出しはすでに結果を待っていない。試験が直接キャンセルして待ち続ける場合は、その公開された結果が返る。この経路は変更前からあり、診断を読むときの注意として残す。
