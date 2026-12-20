# Issue #170 target_token の切り出しと経路ごとの拒否の試験の要件

## 目的

#168 は `TargetToken::from_str` と `Deserialize` が 64 文字の小文字 16 進だけを受け付けることを単体試験で守った。その手前と後ろの規則は、まだ試験が無い。

- WebSocket の `/ws/pane` は、URL のクエリから `target_token` を切り出す（`ws.rs` の `upgrade`）。同じ名前の重複・`%xx`・空の値・名前の綴りの違い・値の終わりの扱いを守る試験が無い。
- 形の崩れたトークンをブラウザに返す拒否は、経路ごとに違う。WebSocket のクエリは認証の後に `refused`（`target_stale`）と close（`view_unavailable`）、WebSocket の `grant_request` は `refused`（`invalid_input`）で接続が続く、HTTP の Focus は 400 の `invalid_request`。どれも試験が無い。ブラウザ（`cockpit.js`）は close の理由を画面に出し、grant を要求している最中に `delivery_id` が整数でない `refused` を受けると、要求を取り下げて理由を表示する。理由の文字列と、サーバーが `delivery_id` の欄を null で送ることは、サーバーの応答の契約である。
- 認証されていない相手に、トークンの誤りを認証の結果より先に知らせないこと、認証の前に端末の側（`resolve_pane`・Ghostty）へ処理を届かせないことを守る試験が無い。
- WebSocket の最初のメッセージの認証に失敗したときの応答は、配列・未知の欄・期限切れ・URL のトークンを試験している。知らないトークン・失効したトークン・JSON でない本文・バイナリのメッセージは試験が無く、close の理由（`auth_required`）はどの試験も確かめていない。

この Issue は、上の規則を今の振る舞いのまま試験で固定する。製品のコードは変えない。

## 対象

- `crates/rrx/src/cockpit/server/ws.rs` の `upgrade`（クエリの切り出し）、`run`（最初のメッセージの認証と view の開始）、`read_loop`（`grant_request`）。
- `crates/rrx/src/cockpit/server/http.rs` の `route`（Bearer の認証の後に Focus の JSON を読む順）と `execute` の Focus。
- 試験の追加と、試験の補助（試験用の端末の偽物 `Fake`・`fixture`）の小さな拡張。

## 対象外

- `TargetToken` の文字の判定そのもの（#168 で守った）。この Issue は経路ごとに代表の崩れた値をいくつか使う。
- トークンの作り方と解決の中身（アダプタの digest・`resolve_pane` の実装）、Ghostty の Focus の間隔の制限、ほかの API の経路。
- HTTP の要求の頭と本文の転送そのものの検査（大きすぎる本文・壊れた本文・本文の時間切れ・接続の期限）。これらは認証の結果より前に応答しうるが、Focus の JSON の中身とは関係しない。
- 接続の期限（accept からの期限・追い出し）で close を送らずに終わる場合。既存の `t_limits_*` が守っている。
- 振る舞いの変更。試験を書いていて直すべき欠陥が見つかったら、試験で固定せずに別の Issue にする。

## 受け入れ条件

1. WebSocket のクエリ：期限内に正しく認証した接続で、クエリが次のどれかなら、最初の応答が `refused`（`reason` は `target_stale`、`delivery_id` の欄があって null）で、続いて close（code 1008、理由 `view_unavailable`）が来る。`ready` は来ず、端末の側の `resolve_pane` も呼ばれない（target が無いので解決しない）。
   - `target_token` が無い（クエリが無い、`target_token` だけで `=` が無い、名前の大文字小文字が違う、名前の前に文字が付く、名前が `%xx` で書かれている）
   - 値が空
   - 同じ名前が 2 回ある（正しい値の 2 回、正しい値と空の値、空の値と正しい値）
   - 値が `%xx` で書かれている（正しいトークンの 1 文字を `%xx` にしたもの）
   - 値の後ろに `%20`・`+`・`=` と文字が付く、値が大文字
2. 同じ作りで、`?target_token=<正しい値>`、前後にほかの名前の組が付いたもの（`?a=1&target_token=<正しい値>&b=2`）、`=` の無い同じ名前の組や綴りの違う名前の組が別に付いたもの（`?target_token=<正しい値>&target_token`、`?Target_Token=<端末が解決しない別の正しい形の値>&target_token=<正しい値>`）は `ready` に届き、`resolve_pane` が 1 回呼ばれる（1 の対照。綴りの違う名前の組に別の値を置き、その組の値を取る誤りも拒否として表れるようにする）。
3. 期限内に最初のメッセージを受けて認証に失敗した接続には、クエリの target が崩れていても正しくても、`refused` などのメッセージを送らずに close（code 1008、理由 `auth_required`）だけが来る。端末の側の `resolve_pane` は呼ばれない。失敗の形は、知らないトークン（形は正しい）、明示に取り消した（`revoke`）発行済みのトークン、JSON でない本文、発行済みの有効なトークンを持つ認証のオブジェクトをバイナリのメッセージで送ったもの。失敗の後も同じトークンをテキストで送れば認証が通ることを対照にする（バイナリを拒む理由が形であることを示す）。期限切れのトークンは既存の単体試験 `t_auth_launch_idle_and_absolute_expiration` が守る。
4. `grant_request`：開いた view で、`target_token` が崩れた `grant_request`（長さ違い・大文字・16 進でない文字・前後の空白・数値・null・欄の欠落）には `refused`（`reason` は `invalid_input`、`delivery_id` の欄があって null）が返り、接続は続く。拒否の前に得ていた grant は拒否の後も残り、その `grant_id` の `input` が端末に届く。その後の正しい `grant_request` は `grant`（`grant_id` を持つ）に届く。形は正しいが view のものでないトークンには、端末がそのトークンを解決できても `refused`（`target_stale`、`delivery_id` は null）が返る（崩れたトークンとの区別）。
5. HTTP の Focus：認証した要求で、制限内に読み終えた本文の `target_token` が崩れていれば（長さ違い・大文字・16 進でない文字・前後の空白・数値・null・欄の欠落）、400 `{"error":"invalid_request"}` で、端末の側（Ghostty）を呼ばない。Bearer が無い・正しくない要求は、制限内に読み終えた本文が崩れていても（上の崩れた形のどれでも）正しくても 401 `{"error":"unauthorized"}` で、端末の側を呼ばない（本文そのものは認証の前に制限内で読むが、`Focus` としての解釈は認証の後）。
6. 1・3・4・5 の各試験は、対応する規則を製品のコードから外す変異で落ちる。

## 制約

- 試験は cockpit の server の既存の試験モジュールに置き、既存の補助（`LiveServer`・`memory_handler`・`memory_view`・`fixture`）を使う。macOS と Linux の両方で動く。
- 実装は #168 のマージの後に、main を取り込んでから行う（同じ `tests.rs` を変えるため）。
- 秘密・実リソースを使わない。
