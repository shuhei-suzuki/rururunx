# Issue #170 target_token の切り出しと経路ごとの拒否の試験の設計

## 現状

| 経路 | 規則（今のコード） | 今の試験 |
| --- | --- | --- |
| WebSocket のクエリ（`ws.rs` の `upgrade`） | 生のクエリを `&` で分け、`target_token=` で始まる組だけを取る。名前も値も復号しない。値は組の残り全部で、`=` でも切らない。取れた組がちょうど 1 つで、`parse` が受け付けたときだけ target になる。それ以外は target が無い。`=` の無い組と、名前の綴りが違う組は数えない | 正しい値の 1 つだけ（`t_auth_query_ignored_over_tcp`・`t_limits_tcp_preauth_headers_body_and_fragmented_websocket` などが間接に通し、`ready` に届くことも見ている） |
| WebSocket の view の開始（`run`） | 最初のメッセージの認証が先で、target の解決（`resolve_pane`）と view の開始は認証の後。期限内に最初のメッセージを受けて認証に失敗した（JSON でない・配列・未知の欄・知らないトークン・失効したトークン・テキスト以外）ときは close 1008 `auth_required` だけを送る（大きすぎるときは 1009 `message_too_large`）。accept からの期限か追い出しが先なら、close を送らずに終わる（`budget.ended()`）。認証に成功した後、target が無ければ `refused`（`target_stale`、`delivery_id` null）と close 1008 `view_unavailable` を順に送る | 配列・未知の欄（`t_sep_websocket_authentication_is_an_exact_json_object`）、期限切れ（`t_auth_websocket_first_message_deadline`）、URL のトークン（`t_auth_query_ignored_over_tcp`）、close を送らない期限（`t_limits_tcp_preauth_deadline_counts_from_accept`）。認証の失敗の close は code だけを見て、理由を見ない。target が無いときの応答は試験が無い |
| `grant_request`（`read_loop`） | `ClientMessage` として読めないメッセージは `refused`（`invalid_input`、`delivery_id` null）で、接続は続く。読めたトークンが view のものでなければ `grant` が `target_stale` | 配列の形（`t_sep_websocket_messages_are_exact_json_objects`。読めないメッセージが `invalid_input` で、その後も grant が出ることを見ている）。崩れたトークンは試験が無い |
| HTTP の Focus（`route`・`execute`） | 頭の検査、Bearer の認証、本文の読み取り（制限・時間切れの検査を含む）の後、セッションが生きていなければ 401 `unauthorized`。その後 `execute` で本文を `Focus` として読み、読めなければ 400 `invalid_request`。読めたときだけ間隔の制限と端末の側（`ghostty_focus`）に進む | 正しいトークンが端末の側に届く経路と、ほかのセッションのトークン（409 `target_stale`）。崩れた本文は試験が無い |

ブラウザ（`crates/rrx/src/cockpit/assets/cockpit.js`）は close の理由を画面に出す（`endPane`）。`refused` の `delivery_id` が整数でなく、grant を要求している最中なら、要求を取り下げて «Input was not allowed (理由)» を出す（`refused` の関数）。ブラウザは null と欄の欠落を同じ分岐で扱うが、サーバーは `delivery_id` を null として送る（`ServerMessage::Refused` の `Option<u64>`）。理由の文字列と、`delivery_id` の欄を null で送ることを、サーバーの応答の契約として固定する。

## 変更

`crates/rrx/src/cockpit/server/tests.rs` に 4 つの試験と、補助の小さな拡張を足す。

### 補助

- `fixture_with_target(target: TargetToken, also: Option<TargetToken>)`：今の `fixture()` の中身をこの関数に移し、`fixture()` は `fixture_with_target(TargetToken([1; 32]), None)` を返す。既存の試験の状態は変わらない。この Issue の試験は `ROUTE_TARGET`＝`TargetToken([0x1a; 32])`（`1a` の繰り返し。数字と英字の両方を含む）を使う。`ROUTE_OTHER`＝`TargetToken([0x2b; 32])` は別の正しい形の値。
- `Fake` に `resolves: AtomicUsize` を足し、`resolve_pane` の先頭で 1 足す。`also` は `target` のほかに同じ pane へ解決する target（T3 だけが `Some(ROUTE_OTHER)` を使う）。`Fake` を作るのは `fixture` だけなので、ほかの作り手は無い。
- `ws_json` は、次のメッセージがテキストであることを確かめてから JSON を読む（ページは文字列以外のメッセージを捨てるので、バイナリの応答は届かないのと同じ）。既存の試験の呼び出しも同じ検査を受ける。
- `assert_close_reason(message, code, reason, label)`：close の code と理由を両方確かめる。失敗の表示に `label`（ケースの名前）を添える。既存の `assert_close` は変えない。
- `refused_null(reply, reason, label)`：`reply["type"] == "refused"`、`reply["reason"] == reason`、`reply.get("delivery_id") == Some(&Value::Null)`（欄の欠落と null を区別する）を確かめる。

- `malformed_token_texts`・`malformed_token_values`・`with_target_token`：下の崩れたトークンの代表を作り、JSON の本文に入れる（`None` は欄を省く）。
- `unissued_token(issued)`：発行したトークンの最後の桁だけを替えた、同じ長さの発行していないトークン。
- `close_client(client, label)`：close の送信から、サーバーが接続を終えるまで読むことまでを、`COCKPIT_HEADER_TIMEOUT` の内に行う。接続の終わり（ストリームの終わり、`ConnectionClosed`・`AlreadyClosed`、close の手順の無いリセット、相手が既に手放した接続の I/O のエラー（broken pipe・接続のリセットと中断・予期しない EOF）。handler は close を送るとすぐ戻るので、close への返信が閉じた接続に当たりうる）だけを成功とし、読み取りのほかのエラーと時間切れは `label` を添えて落ちる。close の送信の結果は捨て、その後の読み取りで判断する。接続の終わりを待つだけで、view の枠が空くこと（接続の終わりの後の `close_view`）までは待たない。

崩れたトークンの代表は、正しい値 `<正>`（`fake.target` の `Display` の 64 文字）から作る。

- 63 文字（末尾を 1 文字落とす）、65 文字（`0` を 1 文字足す）
- 大文字（全体を `to_ascii_uppercase`。`1a` の繰り返しなので値が変わることを試験の中で確かめる）
- 16 進でない文字（先頭を `g` に替える）
- 前後の空白（先頭に空白を 1 つ）

JSON の本文で送る経路（T3・T4）は、これに数値（`1`）・null・欄の欠落を加える。

### T1 `t_target_token_query_extraction_over_tcp`（受け入れ条件 1・2）

`LiveServer` を `fixture_with_target` の状態で立て、ケースごとに新しい接続で `/ws/pane<query>` を開き、input 可のトークンで認証する。各ケースの接続は、応答を確かめた後に閉じる。

- 拒むケース（受け入れ条件 1）：最初のメッセージで `refused_null(..., "target_stale")`。次のメッセージで `assert_close_reason(..., 1008, "view_unavailable")`。
  - 名前が無い・違う：`""`、`?target_token`、`?Target_Token=<正>`、`?xtarget_token=<正>`、`?%74arget_token=<正>`
  - 値が空：`?target_token=`
  - 重複：`?target_token=<正>&target_token=<正>`、`?target_token=<正>&target_token=`、`?target_token=&target_token=<正>`
  - 値の書き方：`?target_token=%31a<正の 3 文字目以降>`（先頭の `1` を `%31` にしたもの）、`?target_token=<正>%20`、`?target_token=<正>+`、`?target_token=<正>=x`、`?target_token=<大文字>`
- 届くケース（受け入れ条件 2）：`?target_token=<正>`、`?a=1&target_token=<正>&b=2`、`?target_token=<正>&target_token`、`?Target_Token=<ROUTE_OTHER>&target_token=<正>` は最初のメッセージが `ready`。最後のものは、綴りの違う名前の組に端末が解決しない別の値を置き、その組の値を取る誤りが拒否として表れるようにする。届くケースは拒むケースの対照（条件の 1 点だけを変えたもの）で、これを拒むように変えるのは受け入れ条件 2 の契約の変更として扱う。どれも view を開く。view の枠は接続の終わりの後の `close_view` で空くので、接続を閉じ終えても次のケースの前に枠が空いているとは限らない。届くケースは同時に開ける数 `COCKPIT_MAX_VIEWS`（4）以下に保ち、試験の中でも件数がこれを超えないことを確かめる。

拒むケースのラベルはクエリの文字列にし、失敗したときにどのケースかが分かるようにする。ケースごとに、接続を閉じ終えた後で `fake.resolves` の増分を確かめる。拒むケースは 0（target が無いので `resolve_pane` を呼ばない）、届くケースは 1。これで、切り出しに失敗したときに別の値を target にして `resolve_pane` に渡す形（その値が `Fake` で `target_stale` になって応答だけでは区別できない形）も区別する。届くケースの 1 は、T2 の 0 の対照にもなる。

### T2 `t_auth_failure_sends_only_auth_required_over_tcp`（受け入れ条件 3）

`LiveServer` で、クエリが正しいもの（`?target_token=<正>`）と崩れたもの（`?target_token=`）のそれぞれに、次の最初のメッセージを送る。どの組み合わせでも、次に来るメッセージ（`next_ws` の 1 件目）が close で、`assert_close_reason(..., 1008, "auth_required")`。その前にテキストのメッセージは来ない。

- 形は正しいが発行していないトークンの `{"type":"auth","token":...}`（発行したトークンと同じ長さの別の値）
- JSON でない本文（`not json`）
- 発行済みの有効なトークンを持つ `{"type":"auth","token":...}` を `Message::Binary` で送ったもの（同じ JSON を `Message::Text` で送ると届くことは、T1 の届くケースが示す）
- 対照：上の 3 つの後に、発行済みのトークンを `Message::Text` で `?target_token=` に送ると、`refused_null(..., "target_stale")` と `view_unavailable` の close が来る（target が無いので解決しない）。失敗の後もセッションが有効で、バイナリを拒んだ理由が形であることを示す
- 明示に取り消した発行済みのトークン：対照の後に、`state.revoke(None)` で全セッションを取り消し、その前に発行しておいたトークンで認証する。取り消しはトークンの項目を消すので、発行していないトークンと同じ分岐を通る。項目が残ったままの期限切れは、既存の `t_auth_launch_idle_and_absolute_expiration` が守る

各接続は close を受けた後に `close_client` で閉じ終える。最後に `fake.resolves` が 0 であることを確かめる。T2 は T1 とは別の状態（別の `fixture_with_target`）を使う。

### T3 `t_grant_request_refuses_malformed_tokens_and_keeps_the_view`（受け入れ条件 4）

`fixture_with_target(ROUTE_TARGET, Some(ROUTE_OTHER))` の状態で、`memory_view(&state, fake.target, &token)` で input 可の view を開く。時間は止めて流す（`start_paused`）。3 で使う `memory_view` の frame は、拒否の往復の後も鮮度の期限（`COCKPIT_INPUT_FRAME_MAX_AGE`）の内に留まり、実時間の負荷に依らない。応答を待つ処理（`reply_of`・`spawned.recv`）は、frame が届き続けても終わるように、すべての呼び出しを `time::timeout(COCKPIT_HEADER_TIMEOUT, ...)` で囲む。

0. 正しい `grant_request` に `grant`（`grant_id` が UUID）。この grant を拒否の後まで持つ。
1. 崩れたトークンの代表（JSON の 8 つ）の `grant_request` を順に送る。どれも `refused_null(..., "invalid_input")`。
2. 形は正しいが view のものでないトークン `ROUTE_OTHER`（端末は解決できることを `fake.resolve_pane` で先に確かめる）の `grant_request` に `refused_null(..., "target_stale")`。
3. 0 の grant と `memory_view` の frame で `input` を送り、端末の側の開始（`spawned`）が来て、`AcceptedByTmux` で終えると `delivery`（`outcome` は `accepted_by_tmux`）が来る。開始を待つ間に `refused` が来たら、その理由を添えて落ちる。拒否の後も grant が残り、view が変わっていないことを示す。
4. 正しい `grant_request` に `grant`（`grant_id` が UUID）。接続が続くことを示す。
5. client を閉じ、handler の終了を期限つきで待つ。

### T4 `t_ghostty_focus_refuses_a_malformed_body_after_authentication`（受け入れ条件 5）

`fixture_with_target` の状態の `server` に `dispatch` で要求を送る（`start_paused`）。この状態の Focus は、正しい本文なら端末の側を 1 回呼んで `terminal_disabled`（503）で終わる。ケースの間に `time::advance(GHOSTTY_FOCUS_MIN_INTERVAL)` を挟み、間隔の制限の順に依らない形にする。

1. 発行したトークンの Bearer と、崩れたトークンの代表（JSON の 8 つ）の本文 → 400 `{"error":"invalid_request"}`。
2. Bearer なしと、発行していないトークンの Bearer のそれぞれに、崩れた本文（JSON の 8 つすべて）と正しい本文 → 401 `{"error":"unauthorized"}`。本文そのものは認証の前に制限内で読まれるが、`Focus` としての解釈は認証の後であることを、欄の欠落・型の違いを含む全部の形で確かめる。どの本文も JSON のオブジェクトなので、セッションの検査の前に JSON の構文だけを確かめる変異は、この範囲（崩れたトークンの形、受け入れ条件 5）の外で、検出しない。
3. ここまで `fake.ghostty_calls` が 0 のまま。
4. 対照：発行したトークンの Bearer と正しい本文 → 503 `{"error":"terminal_disabled"}` で、`fake.ghostty_calls` が 1。

## 既存の試験との重なり

- 正しいクエリで `ready` に届くこと、読めない `ClientMessage` が `invalid_input` になりその後も grant が出ること、正しいトークンが Ghostty に届くことは、既存の試験が一部を守っている。この Issue の試験では、それぞれ拒むケースの対照として置き、同じ試験の中で «拒んだのは対象の規則のため» を示す役にする。
- 既存の認証の失敗の試験（配列・未知の欄・期限切れ・URL のトークン）の close の理由は、この Issue では足さない。理由の文字列は T2 の 4 つの形で守り、同じ理由を別の試験で重ねて固定しない。

## 影響範囲分析

1. 変更対象：`crates/rrx/src/cockpit/server/tests.rs` の試験 4 つ、補助 2 つ（`assert_close_reason`・`refused_null`）、`fixture` の分割（`fixture_with_target`）、`Fake` の欄 `resolves`・`also`、既存の補助 `ws_json` のテキストの検査。製品のコード・公開の API・定数・環境変数は変えない。
2. 影響を受ける箇所：`fixture()` を使う既存の試験（`grep -n 'fixture()' crates/rrx/src/cockpit/server/tests.rs`）。`fixture()` は同じ target（`[1; 32]`）の状態を返し続けるので、振る舞いは変わらない。`Fake` を作るのは `fixture` の 1 か所だけ（`grep -n 'Fake {' crates/rrx/src/cockpit/server/tests.rs`）。`resolves` は数えるだけで、`resolve_pane` の結果を変えない。`also` は `fixture()` では `None` なので、既存の試験の解決は変わらない。`ws_json` を使う既存の試験（`grep -c 'ws_json(' crates/rrx/src/cockpit/server/tests.rs` で 33 か所）は、テキストのメッセージだけを受けるようになる。製品は応答をすべて `ws::message` でテキストとして送るので、既存の試験の結果は変わらない（`cockpit::server::tests` の全体を流して確かめる）。`tests/browser.rs` は `Fake` を作らない。新しい補助の名前は既存と重ならない。
3. 影響種別：機能・互換性の影響なし。試験の時間は、T1 の 18 接続、T2 の 9 接続、T3・T4 の数十の要求で、既存の TCP の試験と同じ程度。
4. 対応方針：#168 も同じ `tests.rs` に試験を足す。実装は #168 のマージの後に main を取り込んでから行う。
5. 未影響の根拠：製品のコードを変えないので、ほかの経路と Linux・macOS の差に影響しない。T1・T2 は既存の `t_auth_query_ignored_over_tcp` と同じく `LiveServer`（ループバックの待ち受け）を使う。
6. マスター設計書：製品の契約は変えない。master の `architecture.md` は «WebSocket は最初のメッセージで認証する» «pane の接続は 1 つの target token に結び付く» を書いており、この Issue の試験はその現状を確かめるだけなので、更新しない。

## 変異

試験を足した後、製品のコードに 1 つずつ変異を入れ、対応する試験が対象の検査で落ちることを確かめる（コンパイルでき、試験が動き、対象の assertion で落ちたことを記録する）。結果は `doc/verification/issue-170.md` に表で残す。

| 変異 | 落ちる試験（ケース） |
| --- | --- |
| `upgrade` が重複の検査（`.filter(\|_\| targets.next().is_none())`）を外し、最初の組を使う | T1（`<正>&<正>`） |
| `upgrade` が最後の組を使い、前の重複を無視する | T1（`&<正>` 空の後に正） |
| `upgrade` が `parse` に失敗した組を読み飛ばし、次の組を使う | T1（空の後に正） |
| `upgrade` が切り出しに失敗したとき、`TargetToken([0; 32])` を target にする | T1（拒むケースの `resolves` の増分が 1 になる） |
| `upgrade` が値を `%xx` で復号してから `parse` する | T1（先頭の `%31`） |
| `upgrade` が値の末尾の `%20` を取り除いてから `parse` する | T1（`%20`） |
| `upgrade` が値の `+` を空白に替え、`trim` してから `parse` する | T1（`+`） |
| `upgrade` が値を最初の `=` で切る（`split_once('=')` の後ろを捨てる） | T1（`=x`） |
| `upgrade` が名前を `%xx` で復号してから比べる | T1（`%74arget_token`） |
| `upgrade` が名前を大文字小文字を区別せずに比べる | T1（`Target_Token=<正>` の拒否） |
| `upgrade` が `target_token=` を組の途中でも探す（`find` で切り出す） | T1（`xtarget_token`） |
| `upgrade` が `=` の無い `target_token` の組も重複として数える | T1（届くケースの `&target_token`） |
| `run` が target の検査を認証の前に置き、target が無ければ認証を待たずに `refused` を送る | T2 |
| `run` が `resolve_pane` を認証の前に呼び、結果を認証の後まで持つ | T2（`resolves` が 0 でない） |
| `run` の認証の失敗の close の code を別の値にする | T2 |
| `run` の認証の失敗の close の理由を別の文字列にする | T2 |
| `run` がバイナリのメッセージをテキストとして読む | T2（バイナリ） |
| `run` が target が無いとき close を送らない | T1 |
| `run` の `view_unavailable` の close の code を別の値にする | T1 |
| `run` の `view_unavailable` の close の理由を別の文字列にする | T1 |
| `run` が `refused` と close を逆の順に送る | T1 |
| `run` の `refused` の `reason` を `invalid_input` にする | T1 |
| `ServerMessage::Refused` の `delivery_id` を None のとき省く（`skip_serializing_if`） | T1・T3 |
| `read_loop` が読めないメッセージに `target_stale` を返す | T3 |
| `read_loop` が読めないメッセージで接続を閉じる（`return`） | T3（3 の `grant` が来ない） |
| `read_loop` が読めないメッセージに応答を送らない（`continue`） | T3（時間切れで落ちる） |
| `grant` が view のトークンとの比較を外す | T3（2） |
| `route` が、Bearer の認証に失敗した要求でも先に `Focus` の JSON を読み、読めなければ 400 を返す | T4（2 が 400 になる） |
| `Focus` の `target_token` を省けるようにする（`TargetToken` は `Default` を持たないので、`#[serde(default = "...")]` と固定の `TargetToken` を返す関数を足す） | T4（欄の欠落が 503 になる） |
| Focus が読めない本文に 409 `target_stale` を返す | T4（1） |
| Focus が読めない本文の 400 の `error` を別の文字列にする | T4（1） |
| `upgrade` が正しい名前の組があるとき、綴りの違う名前の組も含めて最初の組の値を使う | T1（届くケースの `Target_Token=<ROUTE_OTHER>&...`） |
| WebSocket の応答（`message`）をバイナリのメッセージで送る | T1（最初の `refused`） |
| `run` が認証の失敗のたびに全セッションを取り消す | T2（対照） |
| `grant_request` で、端末が解決できるトークンなら view の target として扱う | T3（2） |
| `grant` が view のものでないトークンを拒むときに、持っていた grant を消す | T3（3） |
| `Grant` の応答から `grant_id` を省く | T3（0） |
| `route` が、セッションの検査の前に Focus の本文の `target_token` が文字列かだけを確かめ、違えば 400 を返す | T4（2 の欄の欠落・数値・null） |

T4 の 3 の `ghostty_calls` は、拒んだ要求が端末の側に届いていないことを、応答とは別に確かめる。これだけで落ちる変異は置かない（本文を読めないときに端末の側を呼ぶ形は、呼ぶためのトークンが無く、自然な変異にならない）。

## 試験の実行

- `cargo test --locked -p rrx --lib -- cockpit::server::tests::t_target_token_query cockpit::server::tests::t_auth_failure_sends cockpit::server::tests::t_grant_request_refuses cockpit::server::tests::t_ghostty_focus_refuses` で 4 つを流す。T1・T2 は手元のポートで待ち受けるので、sandbox の中で待ち受けが拒まれたら、目印を付けて外で流す。
- `fixture` を分けるので、`cockpit::server::tests` の全体も一度流し、既存の試験が通ることを確かめる。
- 変異は worktree の Git に無視される場所の台本で 1 つずつ入れ、元に戻したことを SHA-256 で確かめる（#168 と同じ手順）。
- マージの前に `scripts/local-ci.sh` の全件確認を、窓口の枠の順に従って流す。
