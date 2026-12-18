# Issue #155 設計 — 開き直しを再試行する前の旧 owner の解放確認

要件は [Issue #155 要件定義](../requirements/issue-155-requirements.md) を参照する。調査の基準は `68f0a63f`。

## 1. 方針

`#[cfg(test)]` の `reopen_owner_for_test` に `&Weak<RuntimeOwner>` を必須引数として足す。呼び出し元は、開き直す状態ルートを実際に持っていた `Arc<RuntimeOwner>` から `Arc::downgrade` で弱参照を取る。`reopen_owner_for_test` は `assert_owner_released_for_test` を呼んでから `retry_owner_open` を呼ぶ。試験専用の `assert_owner_released_for_test` は `Weak::strong_count(weak) == 0` を `assert!` で確認する。`strong_count` は強参照を作らずに数を調べられる。`upgrade` で作った強参照が最後の 1 本になると、その解放時に確認の中で owner の `Drop` が走り、ロックの解放や DB を閉じる処理が起きる。強参照が残っていれば、旧 owner が残っていることを示すメッセージで直ちに失敗する。取得クロージャは一度も呼ばれない。強参照がゼロになった同じ `Arc` は復活しないので、確認は入口の 1 回で足りる。

既存の shutdown や解放待ちは呼び出し元で行う。`retry_owner_open` は `WOULDBLOCK` の場合だけ、残り時間と 10 ms の短い方だけ待つ。2 秒の期限に達したら次の取得を始めず、直近のエラーを返す。他のエラーは直ちに返す。

routing 試験の旧 owner は親にある。親は `drop(owner)` の直後に、旧 owner の弱参照を使って `assert_owner_released_for_test` を呼び、成功してから子を起動する。親と `reopen_owner_for_test` は同じ関数で解放を確認するため、失敗時のメッセージも共通になる。子のプロセスは旧 owner を一度も持っていないため、`reopen_owner_for_test(&Weak::new(), || RuntimeOwner::open(Path::new(&state)))` を呼ぶ。この呼び出しのコメントで、親が起動前に行う解放確認を指す。子は引き続き別プロセスで環境変数を受け取り、保持結果を検証する。

## 2. 採らなかった案

- `drop(owner)` や直前の `Arc::strong_count` で済ませると、実際に開き直す時点で強参照がゼロになったことを共通の入口で確認できない。`Weak<Runtime>` だけでは、別に残った `Arc<RuntimeOwner>` も観測できない。
- ロックの取得結果から解放を推定すると、プロセス内の強参照と fork で残った記述子を区別できない。旧 owner の参照が消えるまで共通の補助で待つ案も、今回検出したい解放漏れを隠す。
- `Option<Weak<RuntimeOwner>>` で弱参照の省略を許す案は、通常の開き直しでも確認を省ける入口を作る。空の弱参照を渡すのは、親で確認を済ませ、旧 owner を一度も持たない routing の子に限る。子も共通の入口を使う。

## 3. 影響範囲分析

`git grep -n reopen_owner_for_test` で呼び出し 26 箇所を確認した。下表のパスは `crates/rrx/src/` からの相対パスで、行番号は変更前。

| 呼び出し元 | 旧 owner の確認方法と影響 |
| --- | --- |
| `execution/cleanup.rs:448` | 既存の `weak` を渡す。worker が旧 owner を持ち続けないことを試験自体で確かめるため、`execution/cleanup.rs:447` の明示の解放確認を残す。worker を動かしたまま `drop(owner)` 直後に確認し、epoch の増加を確かめた後で worker を止める。 |
| `execution/owner.rs:565` | 再試行の単体試験。先に開いて解放する旧 owner と、成功時に返す owner を別々の一時ディレクトリ（別の状態ルート）で開く。文脈付き `WOULDBLOCK` と成功をクロージャで返すので、実際のロック競合に依存しない。 |
| `execution/owner.rs:655` | `drop(owner)` の前に弱参照を取る。owner を保持した状態で行う DB alias と二重取得の拒否は直接 `open` で調べ、最後の開き直しで epoch の増分を調べる。 |
| `execution/owner/b3_tests.rs:105` | `drop(owner)` の前に弱参照を取る。ManagedNative の既定モードと開き直し後の epoch の増分を調べる。 |
| `execution/pipeline/qualification/tests.rs:473` | `drop(owner)` の前に弱参照を取る。同じパスを `CliPipeline` で開き、新しい epoch で旧 Q を使えないことを調べる。 |
| `execution/results/tests/retained_tests.rs:90` | `drop(owner)` の前に弱参照を取る。`results` と `attempts` を先に解放し、同じ DB の保持結果を調べる。 |
| `execution/results/tests/retained_tests/routing_tests.rs:58` | 親の `:35` で旧 owner の解放を確認する。旧 owner を持ったことのない子は `reopen_owner_for_test(&Weak::new(), ...)` を呼び、コメントで親の確認を指す。`GIT_COMMON_DIR` を渡す方法と、子が欠けた元の Git オブジェクトを検証する順序を保つ。 |
| `runtime/installation/tests/b3.rs:49` | 解放待ちに使う `retained` を渡す。driver または phase が残る場合に `ExecutionModeNotQuiescent` が返り、行と inventory が変わらないことを調べる。 |
| `runtime/installation/tests/epoch_fence.rs:370` | `bound_and_stopped` から旧 owner の弱参照を受け取る。旧 Session の状態を採取した後の取得で fence の結果を調べる。 |
| `runtime/installation/tests/epoch_fence.rs:568` | 2 回目の取得の直前に落とす owner から弱参照を取る。既存の Runtime と owner の待ちを経て、`Lost` が再び fence されることを調べる。 |
| `runtime/installation/tests/epoch_fence.rs:617` | `bound_and_stopped` が返す弱参照を故障注入ごとに渡す。`NoPermit` と `WrongOld` は新しい owner を返さず、書き込みの拒否とロールバックを調べる。 |
| `runtime/installation/tests/epoch_fence.rs:654` | `:617` と同じ弱参照を渡す。失敗した取得では次の owner を得ていないため、故障を外した後も確認する旧 owner は同じ。成功時の fence を調べる。 |
| `runtime/installation/tests/epoch_fence.rs:742` | `drop(owner)` の前に弱参照を取る。既存の Runtime と owner の待ちを経て、終端の Session が変わらないことを調べる。 |
| `runtime/tests.rs:621` | `ControlFixture::restart` が解放待ちに使う owner 側の `released` を渡す。旧 Runtime を先に解放し、同じ DB を新しい epoch で開いて Unix socket の組を作り直す。 |
| `state/execution/pipeline/tests.rs:1649` | 解放待ちに使う `released` を渡す。`CliPipeline` を引き継いだ後、古い書き込みが拒否されることを調べる。 |
| `state/execution/pipeline/tests/b3.rs:8` | `LegacyFixture` から移行後の旧 owner の弱参照を取る。`:30`、`:53`、`:96` を通る Unit・lease・effect の試験は共通の `refuses_pipeline` で確認し、拒否の型と inventory を調べる。 |
| `state/execution/pipeline/tests/b3.rs:234` | `f.ingress` と `f.owner` を落とした後の待ちに使う `retained` を渡す。native 起動時の非静止による拒否を調べる。 |
| `state/execution/pipeline/tests/b3.rs:421` | `drop(owner)` の前に弱参照を取る。native の枯渇で pipeline 起動が拒否され、epoch と inventory が変わらないことを調べる。 |
| `state/execution/pipeline/tests/b3.rs:489` | `LegacyFixture` の弱参照を渡す。cookie を持つ子を起動したまま取得を試し、回収後に `cookie_discovery_not_quiescent` を調べる。旧 owner は fixture の準備で解放済み。 |
| `state/execution/pipeline/tests/b3.rs:524` | `LegacyFixture` の弱参照を渡す。cookie を壊した後の native での開き直しと epoch の増分を調べる。 |
| `state/execution/pipeline/tests/b3.rs:561` | 解放待ちに使う `old` を渡す。新しい epoch の Q が揃うまで claim できないことを調べる。 |
| `state/execution/pipeline/tests/b3.rs:596` | 解放待ちに使う `old` を渡す。新しい epoch の Q が揃うまで内部 launch が拒否されることを調べる。 |
| `state/execution/pipeline/tests/b6/host/r1fix2.rs:299` | Runtime と ingress を落とした後の待ちに使う `old` を渡す。`CliPipeline` を開いた後の qualification と放棄した Goal の cleanup を調べる。 |
| `state/execution/pipeline/tests/b9.rs:1437` | IPC タスク側の解放待ちに使う `released` を渡す。引継ぎ後の古い launch probe の照合を調べる。 |
| `state/execution/pipeline/tests/b9.rs:2026` | 解放待ちに使う `released` を渡す。`CliPipeline` の引継ぎと回復を調べる。 |
| `state/execution/pipeline/tests/portable.rs:81` | `drop(owner)` の前に弱参照を取る。新しい epoch で古い owner による観測追加が拒否されることを調べる。 |

`execution/owner.rs:655`、`execution/owner/b3_tests.rs:105`、`execution/pipeline/qualification/tests.rs:473`、`execution/results/tests/retained_tests.rs:90`、`state/execution/pipeline/tests/b3.rs:421`、`state/execution/pipeline/tests/portable.rs:81` は、今は待たずに `drop(owner)` の後で開き直す。新しい確認で失敗したら、強参照の解放漏れを直す。別の処理が正当に参照を持ち、解放を待つ必要がある場合は、`runtime/tests.rs:611` からの処理と同じように、期限付きの custody 待ちを呼び出し元に足す。共通の補助では custody を待たない。

`epoch_fence.rs:182` の `stopped_with` は旧 owner を落とす `:303` の前に弱参照を取り、戻り値に加える。`:164` の `bound_and_stopped` がそのまま返す。`:319` の対照試験は追加の値を読み捨て、古い epoch で終端を書いた結果を引き続き調べる。既存の custody 待ち、Session の検査、故障注入の順序を保つ。

`runtime/tests.rs:1078` で `LegacyFixture` に移行後の owner の弱参照を入れる。このフィールドは、それを読む B3 試験に合わせて macOS の試験でコンパイルする。`legacy_store_with_siblings` は `:959` で強参照数を確認し、owner を落としてから `Store` を返す。弱参照は `round2.rs:1021,1026` の fixture を通って B3 に届く。既存の戻り値の形で渡せるため、`round2.rs:1074,1084` と `tests/fix2.rs:537` の `Store` を調べる試験に追加の配線は要らない。`runtime/tests.rs:1970` の `LegacyFixture` の分解は `..` で追加フィールドを読み捨てる。弱参照を持つ fixture が増えても、ロックや `RuntimeOwner` 本体の寿命は延びない。

`retry_owner_open` の直接呼び出しは `execution/owner.rs:509` の補助と、`:574`、`:597`、`:613` の再試行処理自体を検査する試験。再試行の間隔、期限、エラーの扱いはこの内部関数に置く。`state/execution/pipeline/tests/b6/host/r5fix.rs:468` からの daemon 起動前の `probe_lock` は、既に弱参照を使って解放を待ってから行っている。変更は試験用の引数、fixture と入口に限る。マスター設計書の [`agent-execution.md`](master/agent-execution.md#process-launch-boundary) は製品の owner 取得を説明しており、今回の試験の手順はこの設計書に記録する。

## 4. テスト方針と変異の計画

| 試験 | 検査と変異 |
| --- | --- |
| `owner_reopen_rejects_live_owner_before_open`（追加） | 旧 owner から弱参照と強参照の複製を取り、元の `Arc` を落とす。取得クロージャを呼ぶと別のメッセージで失敗させ、補助の解放確認のメッセージで失敗することを `#[should_panic(expected = ...)]` で確かめる。確認を削るか最初の取得より後ろに移す変異では、クロージャの失敗になり試験が落ちる。複製は呼び出し中も生かしておく。 |
| `owner_reopen_retries_wouldblock`（更新） | 旧 owner と成功時に返す owner を別々の一時ディレクトリで開く。旧 owner を解放してその弱参照を渡し、文脈付き `WOULDBLOCK`、成功の順で返す。成功として返した `Arc` が補助の結果と一致することを確かめる。補助で再試行を外して初回の結果を返す変異では `unwrap` が失敗する。 |
| `retained_inspection_ambient_common_directory_cannot_substitute_complete_backup`（親の確認を追加） | 通常の解放後に子が起動し、従来の保持結果の検査を通ることを確かめる。変異では旧 owner の強参照を親の確認まで残す。親が子の起動前に解放確認の補助のメッセージで panic し、再試行の 2 秒の期限を待たずに失敗した場合だけ、変異を検出できたとする。複製だけを確認直前に落とす対照では先へ進める。 |
| `owner_reopen_returns_other_errors`（既存） | `ACCESS` の文脈と errno をそのまま返す。errno の限定を外す変異では 2 回目の取得で落ちる。 |
| `owner_reopen_returns_lock_error_at_deadline`（既存） | owner を保持したまま、待機枠ゼロで実際のロックエラーを返す。期限の判定を外す変異では 2 回目の取得で落ちる。 |
| `owner_reopen_returns_the_latest_refusal_at_deadline`（既存） | 期限で直近の拒否を返す。最初の拒否を返す変異は 2 回目に到達する実行で落ちる。 |

実装時は変異を一つずつ入れて、表に示した箇所で落ちたことを確かめて元に戻す。Linux の並列ライブラリ試験と macOS の既存のローカル手順で、表の試験と影響範囲に挙げた呼び出し元を確認する。macOS では pipeline の Q、モード切替の拒否と引継ぎも確認する。

## 5. 既知の限界

- `Weak::strong_count` で確認できるのは、元の `Arc` の強参照がゼロになったことまで。別スレッドでの破棄処理がまだ終わっていない場合や、fork した子に記述子が残る場合は、実際の取得が一時的に拒否されうる。
- `Weak<RuntimeOwner>` を持つ背景のタスク（native の version helper など）が、確認の瞬間に一時的に強参照へ上げていると、その間は確認が失敗する。実際の実行で起きたら、呼び出し元の待ちを延ばす。補助の中では待たない。
- 弱参照と取得先との対応は呼び出し元が保証する。空の弱参照や別の owner の弱参照を渡すと、その取り違えを共通の補助では検出できない。routing の子は親が確認を済ませてから起動する構成に依存する。
- 最初の試行後にスレッドが 200 ms 以上止まった場合、直近の拒否を返す既存試験は 1 回で終わり、最初の拒否を返す変異を検出できないことがある。
