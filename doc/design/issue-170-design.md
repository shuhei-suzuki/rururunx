# Issue #170 target_token の切り出しと経路ごとの拒否の試験の設計

## 現状

| 経路 | 規則（今のコード） | 今の試験 |
| --- | --- | --- |
| WebSocket のクエリ（`ws.rs` の `upgrade`） | クエリを `&` で分け、`target_token=` で始まる組だけを取る。値は復号せずに `parse` に渡す。取れた組がちょうど 1 つで、`parse` が受け付けたときだけ target になる。それ以外は target が無い | 正しい値の 1 つだけ（`t_auth_query_ignored_over_tcp` などが間接に通す） |
| WebSocket の view の開始（`run`） | 最初のメッセージの認証が先。失敗（期限切れ・JSON でない・配列・未知の欄・知らないトークン・テキスト以外）は close 1008 `auth_required` だけを送る（大きすぎるときは 1009 `message_too_large`）。成功した後に、target が無ければ `refused`（`target_stale`、`delivery_id` null）と close 1008 `view_unavailable` | 配列・未知の欄（`t_sep_websocket_authentication_is_an_exact_json_object`）、期限切れ（`t_auth_websocket_first_message_deadline`）、URL のトークン（`t_auth_query_ignored_over_tcp`）。どれも close の code だけを見て、理由を見ない。target が無いときの応答は試験が無い |
| `grant_request`（`read_loop`） | `ClientMessage` として読めないメッセージは `refused`（`invalid_input`、`delivery_id` null）で、接続は続く。読めたトークンが view のものでなければ `grant` が `target_stale` | 配列の形（`t_sep_websocket_messages_are_exact_json_objects`）。崩れたトークンは試験が無い |
| HTTP の Focus（`route`・`execute`） | Bearer の認証と本文の読み取りの後、セッションが生きていなければ 401 `unauthorized`。その後 `execute` で本文を `Focus` として読み、読めなければ 400 `invalid_request` | 正しいトークンの経路と、ほかのセッションのトークン（409 `target_stale`）。崩れた本文は試験が無い |

ブラウザ（`crates/rrx/src/cockpit/assets/cockpit.js`）は close の理由を画面に出し、`invalid_input` を grant を保つ理由の集合（`GRANT_KEPT`）に入れている。理由の文字列は、ブラウザとの契約である。

## 変更

`crates/rrx/src/cockpit/server/tests.rs` に 4 つの試験を足す。補助は既存のもの（`fixture`・`new_token`・`LiveServer`・`memory_handler`・`memory_view`・`server`・`api`・`dispatch`・`body`・`next_ws`・`ws_json`・`send_ws_json`・`reply_of`）を使う。close の code と理由を両方確かめる小さな補助 `assert_close_reason(message, code, reason)` を 1 つ足す（既存の `assert_close` は変えない）。

崩れたトークンの代表は、正しい値 `fake.target`（`Display` の 64 文字）から作る。

- 63 文字（末尾を 1 文字落とす）、65 文字（`0` を 1 文字足す）
- 大文字（全体を `to_ascii_uppercase`）。正しい値が `a`–`f` を含むことを試験の中で確かめてから使う
- 16 進でない文字（先頭を `g` に替える）
- 前後の空白（先頭に空白を 1 つ）

### T1 `t_target_token_query_extraction_over_tcp`（受け入れ条件 1・2）

`LiveServer` を `fixture()` の状態で立て、ケースごとに新しい接続で `/ws/pane<query>` を開き、input 可のトークンで認証する。

- 拒むケース（受け入れ条件 1）：最初のメッセージが `refused` で `reason` が `target_stale`、`delivery_id` が null。次のメッセージが close 1008 `view_unavailable`。
  - クエリなし（`""`）、`?target_token`（`=` なし）、`?Target_Token=<正>`、`?xtarget_token=<正>`
  - `?target_token=`
  - `?target_token=<正>&target_token=<正>`、`?target_token=<正>&target_token=`
  - `?target_token=%xx<正の 2 文字目以降>`（先頭の 1 文字を、その ASCII の値の 2 桁の 16 進で `%xx` にしたもの。例：`a` なら `%61`）
  - `?target_token=<正>%20`、`?target_token=<正>+`、`?target_token=<大文字>`
- 届くケース（受け入れ条件 2）：`?target_token=<正>`、`?a=1&target_token=<正>&b=2` は最初のメッセージが `ready`。

拒むケースのラベルはクエリの文字列にし、失敗したときにどのケースかが分かるようにする。

### T2 `t_auth_failure_sends_only_auth_required_over_tcp`（受け入れ条件 3）

`LiveServer` で、クエリが正しいもの（`?target_token=<正>`）と崩れたもの（`?target_token=`）のそれぞれに、次の 3 つの最初のメッセージを送る。どの組み合わせでも、次に来るのは close 1008 `auth_required` で、その前にテキストのメッセージは来ない（`next_ws` の最初の 1 件が close であることで確かめる）。

- 形は正しいが発行していないトークンの `{"type":"auth","token":...}`（発行したトークンと同じ長さの別の値）
- JSON でない本文（`not json`）
- バイナリのメッセージ（認証のオブジェクトを JSON にしたバイト）

対照として、同じクエリの崩れた接続に発行したトークンで認証すると `refused`（`target_stale`）が来ることを T1 が示す。T2 は認証の失敗だけを変えた対になる。

### T3 `t_grant_request_refuses_malformed_tokens_and_keeps_the_view`（受け入れ条件 4）

`memory_view(&state, fake.target, &token)` で input 可の view を開く。

1. 崩れたトークンの代表（上の 5 つ）と、`target_token` が数値（`1`）・null・欄の欠落（`{"type":"grant_request"}`）の `grant_request` を順に送る。どれも `reply_of(..., "refused")` の `reason` が `invalid_input`、`delivery_id` が null。
2. 形は正しいが view のものでないトークン（`fake.target` の最後の 16 進の桁を別の桁に替えたもの）の `grant_request` に `refused`（`target_stale`）。
3. 正しい `grant_request` に `grant`。接続が続き、view が変わっていないことを示す。

### T4 `t_ghostty_focus_refuses_a_malformed_body_after_authentication`（受け入れ条件 5）

`fixture()` の状態の `server` に `dispatch` で要求を送る（`start_paused`）。この状態の Focus は、正しいトークンなら `terminal_disabled`（503）で終わる。

1. 対照：発行したトークンの Bearer と正しい本文 → 503 `{"error":"terminal_disabled"}`。
2. 発行したトークンの Bearer と、崩れたトークンの代表の本文 → 400 `{"error":"invalid_request"}`。Focus の間隔の制限は本文を読んだ後に掛かるので、崩れた本文は間隔を使わない。それでも、試験はケースの間で `time::advance(GHOSTTY_FOCUS_MIN_INTERVAL)` を挟み、間隔の制限の順に依らない形にする。
3. Bearer なしと、発行していないトークンの Bearer に、崩れた本文 → 401 `{"error":"unauthorized"}`。

## 影響範囲分析

1. 変更対象：`crates/rrx/src/cockpit/server/tests.rs` に試験 4 つと補助 1 つ。製品のコード・公開の API・定数・環境変数は変えない。
2. 影響を受ける箇所：同じファイルの既存の試験。新しい補助の名前は既存と重ならない（`grep -n 'fn assert_close' crates/rrx/src/cockpit/server/tests.rs` は `assert_close` だけ）。`LiveServer` は試験ごとにポート 0 で立てるので、ほかの試験とポートを共有しない。
3. 影響種別：機能・互換性の影響なし。試験の時間は、T1 の 13 接続、T2 の 6 接続、T3・T4 の数十の要求で、既存の TCP の試験と同じ程度。
4. 対応方針：#168 も同じ `tests.rs` に試験を足す。実装は #168 のマージの後に main を取り込んでから行う。
5. 未影響の根拠：製品のコードを変えないので、ほかの経路と Linux・macOS の差に影響しない。T1・T2 は既存の `t_auth_query_ignored_over_tcp` と同じく `LiveServer`（ループバックの待ち受け）を使う。
6. マスター設計書：製品の契約は変えない。master の `architecture.md` は «WebSocket は最初のメッセージで認証する» «pane の接続は 1 つの target token に結び付く» を書いており、この Issue の試験はその現状を確かめるだけなので、更新しない。

## 変異

試験を足した後、製品のコードに 1 つずつ変異を入れ、対応する試験が落ちることを確かめる。結果は `doc/verification/issue-170.md` に表で残す。

| 変異 | 落ちる試験 |
| --- | --- |
| `upgrade` が重複の検査（`.filter(\|_\| targets.next().is_none())`）を外す | T1（`<正>&<正>`） |
| `upgrade` が最初の組の値を使い、後ろの重複を無視する（最後の組を使う形も） | T1（`<正>&` 空） |
| `upgrade` が値を `%xx` で復号してから `parse` する | T1（先頭の `%xx`） |
| `upgrade` が値を `%xx` で復号し、`trim` してから `parse` する | T1（`%20`） |
| `upgrade` が値の `+` を空白に替え、`trim` してから `parse` する | T1（`+`） |
| `upgrade` が名前を大文字小文字を区別せずに比べる | T1（`Target_Token`） |
| `upgrade` が `target_token=` を組の途中でも探す（`find` で切り出す） | T1（`xtarget_token`） |
| `run` が target の検査を認証の前に置き、target が無ければ認証を待たずに `refused` を送る | T2 |
| `run` の認証の失敗の close の理由を別の文字列にする | T2 |
| `run` が target が無いとき close を送らない、又は `refused` の `reason` を `invalid_input` にする | T1 |
| `read_loop` が読めないメッセージに `target_stale` を返す | T3 |
| `read_loop` が読めないメッセージで接続を閉じる（`return`） | T3（3 の `grant` が来ない） |
| `grant` が view のトークンとの比較を外す | T3（2） |
| `route` が Bearer の検査を `execute` の後に移す（本文を先に読む） | T4（3 が 400 になる） |
| Focus が読めない本文に `target_stale`（409）を返す | T4（2） |

## 試験の実行

- `cargo test --locked -p rrx --lib -- cockpit::server::tests::t_target_token_query cockpit::server::tests::t_auth_failure_sends cockpit::server::tests::t_grant_request_refuses cockpit::server::tests::t_ghostty_focus_refuses` で 4 つを流す。T1・T2 は手元のポートで待ち受けるので、sandbox の中で待ち受けが拒まれたら、目印を付けて外で流す。
- 変異は worktree の Git に無視される場所の台本で 1 つずつ入れ、元に戻したことを SHA-256 で確かめる（#168 と同じ手順）。
- マージの前に `scripts/local-ci.sh` の全件確認を、窓口の枠の順に従って流す。
