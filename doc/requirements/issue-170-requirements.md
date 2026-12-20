# Issue #170 target_token の切り出しと経路ごとの拒否の試験の要件

## 目的

#168 は `TargetToken::from_str` と `Deserialize` が 64 文字の小文字 16 進だけを受け付けることを単体試験で守った。その手前と後ろの規則は、まだ試験が無い。

- WebSocket の `/ws/pane` は、URL のクエリから `target_token` を切り出す（`ws.rs` の `upgrade`）。同じ名前の重複・`%xx`・空の値・名前の綴りの違いをどう扱うかを守る試験が無い。
- 形の崩れたトークンをブラウザに返す拒否は、経路ごとに違う。WebSocket のクエリは認証の後に `refused`（`target_stale`）と close（`view_unavailable`）、WebSocket の `grant_request` は `refused`（`invalid_input`）で接続が続く、HTTP の Focus は 400 の `invalid_request`。どれも試験が無い。ブラウザ（`cockpit.js`）は close の理由を表示し、`invalid_input` を «grant を保つ» 理由として扱うので、この理由の文字列も契約である。
- 認証されていない相手に、トークンの誤りを認証の結果より先に知らせないこと（WebSocket は最初のメッセージの認証、HTTP は Bearer の認証が先）を守る試験が無い。
- WebSocket の最初のメッセージの認証に失敗したときの応答は、配列・未知の欄・期限切れ・URL のトークンを試験している。知らないトークン・JSON でない本文・バイナリのメッセージは試験が無く、close の理由（`auth_required`）はどの試験も確かめていない。

この Issue は、上の規則を今の振る舞いのまま試験で固定する。製品のコードは変えない。

## 対象

- `crates/rrx/src/cockpit/server/ws.rs` の `upgrade`（クエリの切り出し）、`run`（最初のメッセージの認証と view の開始）、`read_loop`（`grant_request`）。
- `crates/rrx/src/cockpit/server/http.rs` の `route`（Bearer の認証と本文の読み取りの順）と `execute` の Focus。
- 試験の追加だけ。

## 対象外

- `TargetToken` の文字の判定そのもの（#168 で守った）。この Issue は経路ごとに代表の崩れた値をいくつか使う。
- トークンの作り方と解決（アダプタの digest・`resolve_pane`）、Ghostty の Focus の間隔の制限、ほかの API の経路。
- 振る舞いの変更。試験を書いていて直すべき欠陥が見つかったら、試験で固定せずに別の Issue にする。

## 受け入れ条件

1. WebSocket のクエリ：正しく認証した接続で、クエリが次のどれかなら、最初の応答が `refused`（`reason` は `target_stale`、`delivery_id` は null）で、続いて close（code 1008、理由 `view_unavailable`）が来る。`ready` は来ない。
   - `target_token` が無い（クエリが無い、`target_token` だけで `=` が無い、名前の大文字小文字が違う、名前の前に文字が付く）
   - 値が空
   - 同じ名前が 2 回ある（同じ正しい値の 2 回、正しい値と空の値）
   - 値が `%xx` で書かれている（正しいトークンの 1 文字を `%xx` にしたもの）
   - 値の後ろに `%20`・`+` が付く、値が大文字
2. 同じ接続の作りで、`?target_token=<正しい値>` と、前後にほかの名前の組が付いたもの（`?a=1&target_token=<正しい値>&b=2`）は `ready` に届く（1 の対照）。
3. WebSocket の最初のメッセージの認証に失敗した接続には、クエリの target が崩れていても正しくても、`refused` などのメッセージを送らずに close（code 1008、理由 `auth_required`）だけが来る。失敗の形は、知らないトークン（形は正しい）、JSON でない本文、バイナリのメッセージ。
4. `grant_request`：開いた view で、`target_token` が崩れた `grant_request`（長さ違い・大文字・16 進でない文字・前後の空白・数値・null・欄の欠落）には `refused`（`reason` は `invalid_input`、`delivery_id` は null）が返り、接続は続く。その後の正しい `grant_request` は `grant` に届く。形は正しいが view のものでないトークンには `refused`（`target_stale`）が返る（崩れたトークンとの区別）。
5. HTTP の Focus：認証した要求で、本文の `target_token` が崩れていれば 400 `{"error":"invalid_request"}`。Bearer が無い・正しくない要求は、本文が崩れていても 401（`unauthorized`）。
6. 1・3・4・5 の各試験は、対応する規則を製品のコードから外す変異で落ちる。

## 制約

- 試験は cockpit の server の既存の試験モジュールに置き、既存の補助（`LiveServer`・`memory_handler`・`fixture`・Ghostty の fixture）を使う。macOS と Linux の両方で動く。
- 実装は #168 のマージの後に、main を取り込んでから行う（同じ `tests.rs` を変えるため）。
- 秘密・実リソースを使わない。
