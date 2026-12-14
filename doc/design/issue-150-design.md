# Issue #150 設計 — RuntimeOwner の開き直し試験の安定化

要件は [Issue #150 要件定義](../requirements/issue-150-requirements.md) を参照する。調査の基準は `25f901d4`。

## 1. 方針

`execution/owner.rs` の `lock_state_root` は `owner.lock` に排他的な非待機の `flock` をかけ、記述子の `CLOEXEC` を確認する。ロックは開いたファイル記述に結び付く。並行試験の fork などで子が記述子を引き継ぐと、親が最後の `Arc<RuntimeOwner>` を手放しても子の exec までロックが残りうる。Linux で観測された一度の失敗は、この競合で説明できる。落ちた `ef4_terminal_managed_session_is_skipped` は、owner を落とす前に `Runtime` の弱参照が切れ、`Arc::strong_count(&owner)` が 1 であることを確かめている。そのため、プロセス内の参照がロックを持っていた可能性は除ける。Linux では spawn-hygiene が `pre_exec` を足さないので、子はプロセスの複製から exec までの短い間だけ記述子を持つ。負荷が高いと、この間が延びうる。

`execution/owner.rs` に `#[cfg(test)] pub(crate) fn reopen_owner_for_test` を置く。呼び出し元が渡す同期クロージャで `open` または `open_mode` を実行し、試験のモードと呼び出しスレッドを保つ。再試行の上限は cleanup 試験の既存値である 2 秒、間隔は 10 ms とする。内部の `retry_owner_open` が `anyhow::Error::downcast_ref` で `rustix::io::Errno::WOULDBLOCK` を判定する。成功とそれ以外のエラーを直ちに返す。単調時計で期限を測り、残り時間を上限に待機する。期限に達した場合は、その時点で保持しているエラー（直近の拒否）を返す。そのとき、即時の拒否と区別できるように、試行の回数と経過時間を標準エラーに 1 行出す。エラーそのものは変えない。期限は再試行を抑えるためのもので、進行中の `open` を中断するものではない。

`state/execution/pipeline/tests/b6/host/r5fix.rs` の `b6_f5_daemon_minimal_environment` は、owner を落とした後に `cli::daemon::probe_lock` でロックが空いたことを 1 回だけ確かめていた。同じ競合で `Busy` になりうるので、`Busy` の間だけ 10 ms ごとに最大 2 秒やり直し、`Free` を要求する。`Error` はやり直さない。`probe_lock` を呼ぶほかの試験（`cli/daemon/tests.rs` と同じファイルの後半）は、すでに `Free` になるまで待っている。

旧 Runtime と owner の解放を確認する既存の手順を保ったうえで補助を呼ぶ。二重取得を拒否する検査は、owner を保持して直接 `open` を呼ぶ。epoch fence の故障注入やモード非静止の判定はロックの取得後に実行されるため、旧 owner を解放済みの試験では、その判定まで到達するために補助を使う。

## 2. 変更箇所と影響範囲分析

`git grep -n -E 'RuntimeOwner[[:space:]]*::[[:space:]]*open(_mode)?[[:space:]]*\(' -- '*.rs'` で直接の呼び出しを洗い出し、fixture、`drop`、後続の取得を照合した。下表のパスは `crates/rrx/src/` からの相対パス、行番号は変更前。

| 変更箇所 | 旧 owner の解放と後続の取得 |
| --- | --- |
| `execution/owner.rs:538`、`execution/owner/b3_tests.rs:105` | owner を落とした後に同じ状態を取得し、epoch の増分を確認する。 |
| `execution/cleanup.rs:452` | cleanup worker が強参照を持たないことを確認した後に取得する。既存の再試行を共通化する。 |
| `runtime/installation/tests/epoch_fence.rs:367,565,739` | `bound_and_stopped` または各試験内で旧 owner を解放した後、新しい epoch の Session を検査する。 |
| `runtime/installation/tests/epoch_fence.rs:614,651` | EF3 の 614 は旧 owner の解放後に故障注入し、epoch の書き込み拒否を検査する。651 は同じ状態で故障注入を外して再取得する。両方でロック競合だけを再試行し、permit の観測とロールバックの検査を保つ。 |
| `runtime/tests.rs:619` | `ControlFixture::restart` が旧 Runtime と owner の解放を待って同じ DB を開く。 |
| `execution/results/tests/retained_tests.rs:90`、`execution/results/tests/retained_tests/routing_tests.rs:58` | owner の解放後に同じ状態から取得する。routing では親が owner を落とし、再実行した試験の子が同じ状態を開く。 |
| `execution/pipeline/qualification/tests.rs:472` | 同じパイプライン状態の新しい epoch で旧 Q の観測を使えないことを検査する。 |
| `runtime/installation/tests/b3.rs:48` | 旧 owner を解放し、ネイティブの driver または phase によるモード切替の拒否を検査する。 |
| `state/execution/pipeline/tests.rs:1647`、`state/execution/pipeline/tests/b9.rs:1435,2019`、`state/execution/pipeline/tests/b6/host/r1fix2.rs:300` | 同じパイプライン状態を引き継ぎ、古い書き込みの拒否、起動時の照合、または回復を検査する。 |
| `state/execution/pipeline/tests/b3.rs:8,232,418,485,512,548,581` | `legacy_store` が owner を落とした状態、または試験内で owner を解放した状態を再取得する。モード切替の拒否、native での回復、新しい epoch での Q を検査する。cookie の検査は `ExecutionModeNotQuiescent` の reason が `cookie_discovery_not_quiescent` であることを確認する。 |
| `state/execution/pipeline/tests/portable.rs:80` | owner 解放後の新しい epoch が、古い epoch の観測の追加を拒否することを検査する。 |

- `runtime/tests.rs:357` は新しい一時 DB の初回取得。846 は `migrate_legacy` が旧実行ルートを削除し、別の DB を配置した後の初回取得。旧ロックと同じ inode を再取得しない。他の新規 fixture と、`execution/pipeline/qualification/tests.rs:1040` の別 DB での取得も直接 `open` / `open_mode` を使う。
- `execution/owner.rs:532` の alias と二重取得の拒否は、旧 owner が生きた状態で検査する。この経路に待機を入れると、試験が確かめる即時拒否の条件が変わる。`cli/service.rs:92` の daemon 起動と `cli/project.rs:57` のオフライン書き込みは製品経路。
- 統合試験 `crates/rrx/tests/` の直接呼び出しは `managed_docker.rs:116` と `managed_tools.rs:111`。`support/legacy.rs` が fixture のサービスの終了を待ち、旧実行ルートを削除してから DB を置き換えるため、どちらも新しいロックを初めて取得する。`daemon.rs` の再起動は別プロセスの daemon の終了とロック解放を観測してから CLI を起動する。`project_api.rs` の直接 flock は `owner busy` を確認するためのもの。
- 補助と 2 秒・10 ms の値は単体試験でのみ使う。成功時に待機は発生しない。製品の取得、排他、API、DB スキーマ、設定、依存関係への変更はない。マスター設計書では [`agent-execution.md`](master/agent-execution.md#process-launch-boundary) に `open_mode`、排他ロック下での起動検査、Runtime の寿命中のロック保持の記述がある。補助に該当する記述は無し。

## 3. テスト方針と変異の計画

| 合格条件 | 試験と変異 |
| --- | --- |
| 試験が使う入口が、ロックの拒否の後に再試行し、成功を返す | `owner_reopen_retries_wouldblock` は入口 `reopen_owner_for_test` に、文脈付き `WOULDBLOCK` と、事前に開いた owner を順に返すクロージャを渡し、その owner が返ることを確かめる。本物のロックを使わないので、並行試験の子が残すロックの競合に左右されない。実際のロックの拒否の形は `owner_reopen_returns_lock_error_at_deadline` が、開き直しの epoch の増分は置き換えた各試験が確かめる。内部の再試行を外す変異（150-O1）と、入口の待機枠をゼロにする変異（150-O4）は、`unwrap` の失敗で落ちる。 |
| 他のエラーを返して停止する | `owner_reopen_returns_other_errors` で文脈付き `ACCESS` を一度だけ返す。errno の限定を外す変異（150-O2）は、2 回目の呼び出しで失敗する。 |
| 期限到達時にロック競合をそのまま返す | `owner_reopen_returns_lock_error_at_deadline` で実際の owner を保持し、待機枠をゼロにしてエラーの文脈と errno を検査する。期限判定を外す変異（150-O3）は、2 回目の呼び出しで失敗する。 |
| 期限到達時は直近の拒否を返し、それ以上 `open` しない | `owner_reopen_returns_the_latest_refusal_at_deadline` は、2 回目の試行の中で期限を越えるまで待ち、2 回目の拒否が返ることを確かめる。3 回目の試行は試験を落とす。スレッドが止まって 1 回目の後に期限を越えても、返るのは直近の拒否なので、正しい実装はどちらでも通る。 |

既知の限界：

- 待機を残り時間で打ち切る処理（`.min(remaining)`）を外しても、期限を最大 10 ms 越えて待つだけなので、どの試験も落ちない。
- `owner_reopen_returns_the_latest_refusal_at_deadline` は、1 回目の試行の後でスレッドが 200 ms 以上止まると、1 回の試行で終わる。その回は、最初の拒否を返す誤りを検出しない。検出が揺らぐだけで、正しい実装の合否は時刻に依らない。時計を差し替える仕組みは、この補助のためには足さない。
- daemon の試験の事前確認は、残り時間いっぱいまで待った直後にもう 1 回だけ `probe_lock` を呼ぶ。そのため、2 秒をわずかに越えて `Free` を受け入れることがある。待つ時間の上限を守る試験ではないので、そのままとする。
- 補助は、旧 owner がプロセス内で解放済みであることを確かめない。別スレッドが持つ `Arc` が 2 秒以内に外れる回帰は、補助を使う箇所では見えにくい。custody を確かめてから呼んでいない箇所があるため、#155 で扱う。

Linux の並列ライブラリ試験で、補助試験、owner（`owner/b3_tests.rs` を含む）、cleanup、epoch fence、Runtime の restart、retained result（routing の子を含む）、portable の epoch 検査を確認する。macOS の `--test-threads=1` では、これらに加えて macOS 固有の pipeline の資格確認と引継ぎを確認する。変異はそれぞれ単独で入れ、対応する試験が意図したアサーションで落ちることを確認したら元の実装へ戻す。全件確認はリポジトリ既定の `scripts/local-ci.sh` を使い、結果を検証工程で記録する。
