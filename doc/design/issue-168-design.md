# Issue #168 TargetToken の不正な入力を拒む試験の設計

## 現状

`TargetToken` は 32 バイトの digest で、ブラウザへは 64 文字の小文字 16 進で渡る（`Display`・`Serialize`）。戻りは `FromStr` で、長さが 64 バイトでないか、0–9・a–f 以外のバイトを 1 つでも含めば `Refusal::TargetStale` を返す。検査はバイト単位で、`str::len` もバイト長である。`Deserialize` は文字列を読んで `parse` し、失敗を serde のエラーにする。 [server/mod.rs:69](../../crates/rrx/src/cockpit/server/mod.rs#L69) [server/mod.rs:112](../../crates/rrx/src/cockpit/server/mod.rs#L112)

既存の試験は正しいトークンを WebSocket の `target_token` クエリ（`ws.rs` の `parse::<TargetToken>().ok()`）と JSON の本文で通すだけで、拒む側の入力を直接は与えていない。 [ws.rs:81](../../crates/rrx/src/cockpit/server/ws.rs#L81)

## 変更

`crates/rrx/src/cockpit/server/tests.rs` に、入力の表を作る補助 1 つと同期の試験 2 つを足す。製品のコードは変えない。

基準は周期の無い 32 バイトの値（`i * 37 + 11` の下位 8 ビット、`i` は 0–31）と、その 64 文字の小文字 16 進の文字列で、試験の中に別々の定数として書く（文字列は 0–9・a–f の 16 文字をすべて含む）。

補助 `target_token_cases` は、ラベル・文字列・受け付けるかどうかの組を返す。どの組も基準から 1 点だけ変えたもので、手前の別の条件で拒まれていないことは基準の成功で分かる。

- 長さ: 基準を繰り返した文字列の先頭 0–130 バイト。受け付けるのは 64 だけ（62・66 などの偶数長と、空を含む）。
- 文字: 基準の各位置（0–63）の 1 バイトを ASCII の各値（0–127）に替えたもの。受け付けるのは `0`–`9` と `a`–`f` だけ。先頭・末尾、上位・下位のニブル、数字と英字の範囲の境界（`/`・`:`・`` ` ``・`g`・大文字）を含む。
- ASCII でない文字: 各位置（0–62）の 2 バイトを `é` 1 つに替えたもの（バイト長は 64 のまま）。
- 前後の空白: 基準の前に空白、後ろに空白・改行を付けたもの。

1. `target_token_parses_only_64_lowercase_hex`
   - 基準の文字列が基準の値になり、`Display` で同じ文字列に戻る。
   - 表の各組を `parse` し、受け付ける組は `Display` で同じ文字列に戻り、拒む組は `Err(Refusal::TargetStale)` になる。失敗の文にはラベル（位置・バイト値）を入れる。
2. `target_token_deserialize_uses_the_same_check`
   - 同じ表の各組を `serde_json::from_value::<TargetToken>` で読み、受け付けるかどうかが表と一致し、受け付けた組の値は `parse` の値と等しい。基準の文字列は基準の値になる。
   - 文字列でない JSON（`null`・真偽値・数・バイトの配列・オブジェクト）はエラーになる。

どちらの試験も、各組の `parse`・`from_value` を `std::panic::catch_unwind` で包み、製品のコードが panic したときもラベルを付けて失敗させる（試験の profile は unwind で、整数の桁あふれの検査が有効）。

## 影響範囲分析

| 変更点 | 影響 |
| --- | --- |
| `server/tests.rs` への試験 2 つの追加 | 試験だけ。`TargetToken`・`Refusal` は `use super::*` で見える。既存の試験の補助（`fake_identity` など）は変えない。macOS と Linux の両方でこのモジュールは build される（OS の分岐なし）。 |
| 製品のコード | 変更なし。`FromStr`・`Display`・`Deserialize` の呼び出し元（`ws.rs`、`authority.rs`、`http.rs`、各アダプタ）の挙動は変わらない。 |

定数・環境変数・入力データの一覧・パスの長さに当たる変更は無い。

## 変異

変異の前に 2 つの試験が通ることを確かめる。各変異を 1 つずつ入れて 2 つの試験だけを流し、予想した試験が予想した組と理由（下の表）で落ちることを確かめ、元に戻して再び通ることを確かめる。コンパイルの失敗や試験が流れなかった回は、検出に数えない。表の形の試験は最初の失敗で止まる。組は長さ（昇順）、文字（位置の昇順、その中でバイト値の昇順）、ASCII でない文字、前後の空白の順に試すので、最初に落ちる組は下の表のとおりになる。落ちた組のラベルと、assertion か panic かを記録する。

| 変異（`server/mod.rs`） | 落ちるはずの試験・最初の組・理由 |
| --- | --- |
| 長さの検査を外す | 1・2: 長さ 0（空が受け付けられる。assertion） |
| 長さの検査を「空でなく偶数長」に緩める | 1・2: 長さ 2（assertion） |
| 文字の検査を先頭 63 バイトだけにする（`take(63)`） | 1・2: 位置 63 のバイト 0x00（復号の `n - b'a'` が桁あふれして panic） |
| 許す英字を `a`–`g` に広げる | 1・2: 位置 0 の `g`（受け付けられる。assertion） |
| 許す文字を `is_ascii_hexdigit()` に広げる | 1・2: 位置 0 の `A`（復号で桁あふれして panic） |
| 16 進の文字の検査を外す（長さだけ見る） | 1・2: 位置 0 のバイト 0x00（復号で桁あふれして panic） |
| a–f の値で `+ 10` を外す | 1・2: 基準の値が合わない（assertion） |
| 復号でバイトの順を逆にする（`digest.iter_mut().rev()`） | 1・2: 基準の値が合わない（assertion） |
| `Deserialize` で `text.trim().parse()` にする | 2: 前の空白（assertion） |
| `Deserialize` で `parse` の失敗を `TargetToken([0; 32])` にする | 2: 長さ 0（assertion） |
| `Deserialize` で `String::deserialize` の失敗を 64 個の `0` の文字列にする | 2: 文字列でない JSON の `null`（assertion） |
| `Deserialize` で復号の後に先頭バイトを `& 0x7f` にする | 2: 先頭バイトが 0x80 以上の受け付ける組の値が `parse` と合わない（assertion） |

`str::len` を `chars().count()` にする変異は、16 進の検査が ASCII でないバイトを必ず拒むので観測できない（等価な変異）。この試験では扱わない。

## 試験の実行

```sh
cargo test --locked -p rrx --lib -- cockpit::server::tests::target_token_
```

最後にプロジェクトの `scripts/local-ci.sh` を流す。#125 とまとめて全件確認する場合は、この試験を含むまとめたブランチの clean な HEAD で 1 回流し、その SHA と結果を `doc/verification/` の記録に書く（別のブランチや別の SHA の結果は使わない）。
