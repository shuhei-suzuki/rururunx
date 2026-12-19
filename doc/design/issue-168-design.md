# Issue #168 TargetToken の不正な入力を拒む試験の設計

## 現状

`TargetToken` は 32 バイトの digest で、ブラウザへは 64 文字の小文字 16 進で渡る（`Display`・`Serialize`）。戻りは `FromStr` で、長さが 64 バイトでないか、0–9・a–f 以外のバイトを 1 つでも含めば `Refusal::TargetStale` を返す。検査はバイト単位で、`str::len` もバイト長である。`Deserialize` は文字列を読んで `parse` し、失敗を serde のエラーにする。 [server/mod.rs:69](../../crates/rrx/src/cockpit/server/mod.rs#L69) [server/mod.rs:112](../../crates/rrx/src/cockpit/server/mod.rs#L112)

ブラウザからトークンが届く経路は 3 つあり、`TargetToken` の層で拒んだ後の応答はそれぞれ違う。

| 経路 | トークンを読む時点 | 読み方 | 応答が出る前提 | 形の崩れたトークンへの応答 | 形は正しいが知らないトークン |
| --- | --- | --- | --- | --- | --- |
| WebSocket の `target_token` クエリ | アップグレードの時点で、認証の前（手前の検査は同じ origin と、認証済みの接続でないことだけ） | `parse::<TargetToken>().ok()` の後、`ok_or(Refusal::TargetStale)` | 最初のメッセージの認証が通った後 | `refused`（`target_stale`、`delivery_id` は null）の後に close（Policy、`view_unavailable`） | `resolve_pane`・`open_view` の拒否を同じ形で返す |
| HTTP の Focus の本文 | 認証済みの要求を処理する時点 | `http::object`（`serde_json::from_slice`）で、普通の struct の中の `Deserialize` | 認証済みの要求 | 400 `invalid_request` | `ghostty_focus` の拒否（`target_stale` なら 409） |
| WebSocket の `grant_request` | view が開いた後のメッセージを処理する時点 | `http::object` で、内部タグの enum `ClientMessage` の中の `Deserialize` | view が開いた後 | `refused`（`invalid_input`、`delivery_id` は null）。接続は続く | `grant` の拒否を `refused`（`delivery_id` は null）で返し、接続は続く |

WebSocket のクエリでは、認証されていない相手の入力が `TargetToken::from_str` に届く。`from_str` は長さと文字を見て、最大 32 バイトを書くだけで、状態を持たない。最初のメッセージの認証に失敗したときの応答は、次のとおり。

- 最初のメッセージが大きすぎるときは、close（Size、`message_too_large`）を返す。
- 期限切れや接続の予算の終了のときは、close を送らずに終わる。
- それ以外は、close（Policy、`auth_required`）を返す。

[ws.rs:73](../../crates/rrx/src/cockpit/server/ws.rs#L73) [ws.rs:81](../../crates/rrx/src/cockpit/server/ws.rs#L81) [ws.rs:241](../../crates/rrx/src/cockpit/server/ws.rs#L241) [ws.rs:250](../../crates/rrx/src/cockpit/server/ws.rs#L250) [ws.rs:259](../../crates/rrx/src/cockpit/server/ws.rs#L259) [ws.rs:263](../../crates/rrx/src/cockpit/server/ws.rs#L263) [ws.rs:327](../../crates/rrx/src/cockpit/server/ws.rs#L327) [ws.rs:361](../../crates/rrx/src/cockpit/server/ws.rs#L361) [http.rs:93](../../crates/rrx/src/cockpit/server/http.rs#L93) [http.rs:242](../../crates/rrx/src/cockpit/server/http.rs#L242) [http.rs:342](../../crates/rrx/src/cockpit/server/http.rs#L342) [http.rs:455](../../crates/rrx/src/cockpit/server/http.rs#L455)

既存の試験は正しいトークンをこれらの経路で通すだけで、拒む側の入力を直接は与えていない。この Issue は `TargetToken` の層だけを試験する。クエリの切り出しの規則（重複・`%xx`・空の値）と経路ごとの応答は #170 で扱う。

## 変更

`crates/rrx/src/cockpit/server/tests.rs` に、補助 3 つと同期の試験 2 つを足す。製品のコードは変えない。

基準は周期の無い 32 バイトの値（`i * 37 + 11` の下位 8 ビット、`i` は 0–31）と、その 64 文字の小文字 16 進の文字列で、試験の中に別々の定数として書く（文字列は 0–9・a–f の 16 文字をすべて含む）。

補助 `target_token_cases` は、ラベル・文字列・受け付けるかどうかの組を返す。どの組も基準から 1 点だけ変えたもので、手前の別の条件で拒まれていないことは基準の成功で分かる。

- 長さ: 基準を繰り返した文字列の先頭 0–130 バイトと 320 バイト。受け付けるのは 64 だけ（62・66 などの偶数長、空、`u8` に収まらない長さを含む）。
- 文字: 基準の各位置（0–63）の 1 バイトを、元と違う ASCII の各値（0–127）に替えたもの。受け付けるのは `0`–`9` と `a`–`f` だけ。先頭・末尾、上位・下位のニブル、数字と英字の範囲の境界（`/`・`:`・`` ` ``・`g`・大文字）を含む。
- ASCII でない文字: 各位置（0–62）の 2 バイトを `é`、または ASCII でない数字 `١`（U+0661）1 つに替えたもの（どちらも UTF-8 で 2 バイト、バイト長は 64 のまま）。
- 前後の空白: 前に空白・タブ、後ろに空白・タブ・改行・CRLF を付けたもの。
- 数字だけ・英字だけ: 全部 `0`、全部 `f`（受け付ける）。

補助 `target_token_case` は、製品のコードの呼び出しを `std::panic::catch_unwind` で包み、panic したときもラベルを付けて失敗させる（試験の profile は unwind で、整数の桁あふれの検査が有効）。どちらの試験も、製品のコードの呼び出しはすべてこれで包む。補助 `escaped_json_string` は、文字列のすべての UTF-16 の単位を `\uXXXX` で書いた JSON の文字列を作る。

1. `target_token_parses_only_64_lowercase_hex`
   - 基準の文字列が基準の値になり、`Display` で同じ文字列に戻る。
   - 表の各組を `parse` し、受け付ける組は `Display` で同じ文字列に戻り、拒む組は `Err(Refusal::TargetStale)` になる。失敗の文にはラベル（位置・バイト値）を入れる。
2. `target_token_deserialize_uses_the_same_check`
   - 基準の文字列を JSON の値から読むと基準の値になる。
   - 表の各組を、JSON の値から（`serde_json::from_value`）と、JSON の本文から（`serde_json::to_vec` で書いて `serde_json::from_slice`）の両方で読み、受け付けるかどうかが表と一致する。受け付けたときだけ、その組を `parse` して値が等しいことを確かめる（`Deserialize` を先に呼ぶ）。
   - すべての文字をエスケープで書いた基準は基準の値になり、大文字にしてエスケープで書いたものは拒む。
   - 文字列でない JSON（`null`・真偽値・数・32 バイトの値の配列・基準の文字列の ASCII のバイトの配列・文字列 1 つの配列・オブジェクト）は、JSON の値からと本文からのどちらでもエラーになる。

本文からの読み方は、HTTP の Focus（普通の struct）の中の読み方と同じ deserializer を通る。WebSocket の `grant_request` は内部タグの enum なので、serde は本文をいったん内部の値（`Content`）に読み、そこから `TargetToken::deserialize` を呼ぶ。この経路は単独の `from_slice` と別の deserializer で、この試験は通さない。今の `Deserialize`（`String::deserialize`）が呼ぶ visitor の種類（所有の文字列・借用の文字列・配列など）は、値からと本文からの 2 通りの読み方で覆われる。経路を通した試験は #170 で扱う。

## 影響範囲分析

| 変更点 | 影響 |
| --- | --- |
| `server/tests.rs` への試験 2 つと補助 3 つの追加 | 試験だけ。`TargetToken`・`Refusal` は `use super::*` で見える。新しい名前（`TOKEN_VALUE`・`TOKEN_TEXT`・`target_token_cases`・`target_token_case`・`escaped_json_string`）はほかで使われていない。既存の試験の補助（`fake_identity` など）は変えない。macOS と Linux の両方でこのモジュールは build される（OS の分岐なし）。 |
| 製品のコード | 変更なし。`FromStr`・`Display`・`Deserialize` の呼び出し元（`ws.rs`、`authority.rs`、`http.rs`、各アダプタ）の挙動は変わらない。 |

定数・環境変数・入力データの一覧・パスの長さに当たる変更は無い。

## 変異

台本は、変異を入れる前に 2 つの試験が通ることを確かめる。そのあと各変異を 1 つずつ入れて 2 つの試験だけを流し、ファイルを元のバイト列に戻す。最後の変異の後にもう一度 2 つの試験を流して通ることを確かめ、戻したファイルの SHA-256 が元と一致することを確かめる。変異ごとの復元の後には試験を流さない（戻すのはバイト列の書き戻しで、最後の照合で確かめる）。

予想した試験が予想した組と理由（下の表）で落ちれば、検出とする。コンパイルの失敗や試験が流れなかった回は、検出に数えない。表の形の試験は最初の失敗で止まる。組は次の順に試すので、最初に落ちる組は下の表のとおりになる。

1. 長さ（昇順）
2. 文字（位置の昇順、その中でバイト値の昇順）
3. ASCII でない文字
4. 前後の空白
5. 数字だけ・英字だけ

試験 2 は各組を、JSON の値から読んだ後に JSON の本文から読む。落ちた組のラベルと、assertion か panic かを記録する。

| 変異（`server/mod.rs`） | 落ちるはずの試験・最初の組・理由 |
| --- | --- |
| 長さの検査を外す | 1・2: 長さ 0（空が受け付けられる。assertion） |
| 長さの検査を「空でなく偶数長」に緩める | 1・2: 長さ 2（assertion） |
| 長さを `u8` に切り詰めて比べる | 1・2: 長さ 320（assertion） |
| 文字の検査を先頭 63 バイトだけにする（`take(63)`） | 1・2: 位置 63 のバイト 0x00（復号の `n - b'a'` が桁あふれして panic） |
| 許す英字を `a`–`g` に広げる | 1・2: 位置 0 の `g`（受け付けられる。assertion） |
| 許す文字を `is_ascii_hexdigit()` に広げる | 1・2: 位置 0 の `A`（復号で桁あふれして panic） |
| 16 進の文字の検査を外す（長さだけ見る） | 1・2: 位置 0 のバイト 0x00（復号で桁あふれして panic） |
| 文字の検査を `chars()` と `is_numeric()` にする | 1・2: 位置 0 の `١`（assertion） |
| a–f の値で `+ 10` を外す | 1・2: 基準の値が合わない（assertion） |
| 復号でバイトの順を逆にする（`digest.iter_mut().rev()`） | 1・2: 基準の値が合わない（assertion） |
| 全部 0 の値を拒む | 1・2: 全部 `0`（assertion） |
| `Deserialize` で `text.trim().parse()` にする | 2: 前の空白（JSON の値から。assertion） |
| `Deserialize` で前後のタブを削る | 2: 前のタブ（JSON の値から。assertion） |
| `Deserialize` で末尾の CRLF を削る | 2: 末尾の CRLF（JSON の値から。assertion） |
| `Deserialize` で `parse` の失敗を `TargetToken([0; 32])` にする | 2: 長さ 0（assertion） |
| `Deserialize` で `String::deserialize` の失敗を 64 個の `0` の文字列にする | 2: 文字列でない JSON の `null`（assertion） |
| `Deserialize` で復号の後に先頭バイトを `& 0x7f` にする | 2: 位置 0 のバイト `8`（値が `parse` と合わない。assertion） |
| `Deserialize` を Visitor にし、`visit_str` では前後の空白を削り、`visit_string` では削らない | 2: 前の空白（JSON の本文から。JSON の値からは通る。assertion） |
| `Deserialize` を Visitor にし、数の配列も UTF-8 の文字列として読む | 2: 基準の文字列の ASCII のバイトの配列（JSON の値から。assertion） |

`str::len` を `chars().count()` にする変異は、16 進の検査が ASCII でないバイトを必ず拒むので観測できない（等価な変異）。この試験では扱わない。

## 試験の実行

```sh
cargo test --locked -p rrx --lib -- cockpit::server::tests::target_token_
```

最後にプロジェクトの `scripts/local-ci.sh` を流す。#125 とまとめて全件確認する場合は、この試験を含むまとめたブランチの clean な HEAD で 1 回流し、その SHA と結果を `doc/verification/` の記録に書く（別のブランチや別の SHA の結果は使わない）。
