# Issue #168 TargetToken の不正な入力を拒む試験の設計

## 現状

`TargetToken` は 32 バイトの digest で、ブラウザへは 64 文字の小文字 16 進で渡る（`Display`・`Serialize`）。戻りは `FromStr` で、長さが 64 バイトでないか、0–9・a–f 以外のバイトを 1 つでも含めば `Refusal::TargetStale` を返す。検査はバイト単位で、`str::len` もバイト長である。`Deserialize` は文字列を読んで `parse` し、失敗を serde のエラーにする。 [server/mod.rs:69](../../crates/rrx/src/cockpit/server/mod.rs#L69) [server/mod.rs:112](../../crates/rrx/src/cockpit/server/mod.rs#L112)

既存の試験は正しいトークンを WebSocket の `target` 引数（`ws.rs` の `parse::<TargetToken>().ok()`）と JSON の本文で通すだけで、拒む側の入力を直接は与えていない。 [ws.rs:81](../../crates/rrx/src/cockpit/server/ws.rs#L81)

## 変更

`crates/rrx/src/cockpit/server/tests.rs` に同期の試験を 2 つ足す。製品のコードは変えない。

1. `target_token_parses_only_64_lowercase_hex`
   - 正しい基準の文字列 `"0123456789abcdef"` を 4 回並べたもの（64 文字、数字と a–f を両方含む）を `parse` し、`Display` で同じ文字列に戻ることと、各バイトの値（先頭 `0x01`・`0x23`・…・`0xef`）を確かめる。
   - 基準から 1 点だけ変えた入力を表にし、どれも `Err(Refusal::TargetStale)` になることを、入力の名前つきで確かめる: `short`（先頭 63 文字）、`long`（末尾に `0`）、`empty`、`upper`（`a` を 1 つ `A` に）、`non_hex`（1 文字を `g` に）、`non_ascii`（末尾 2 文字を `é` 1 つに。バイト長は 64）。
   - どの拒否も、基準（通る例）との違いは名前の 1 点だけなので、手前の別の条件で拒まれていないことは基準の成功で分かる。
2. `target_token_deserialize_uses_the_same_check`
   - `serde_json::from_value::<TargetToken>(json!(基準))` が 1 の値と等しいこと。
   - 大文字を 1 つ含む文字列がエラーになること。

## 影響範囲分析

| 変更点 | 影響 |
| --- | --- |
| `server/tests.rs` への試験 2 つの追加 | 試験だけ。`TargetToken`・`Refusal` は `use super::*` で見える。既存の試験の補助（`fake_identity` など）は変えない。macOS と Linux の両方でこのモジュールは build される（OS の分岐なし）。 |
| 製品のコード | 変更なし。`FromStr`・`Display`・`Deserialize` の呼び出し元（`ws.rs`、`authority.rs`、`http.rs`、各アダプタ）の挙動は変わらない。 |

定数・環境変数・入力データの一覧・パスの長さに当たる変更は無い。

## 変異

各変異を 1 つずつ入れ、2 つの試験だけを流して落ちることを確かめ、元に戻す。

| 変異（`server/mod.rs`） | 落ちるはずの試験と箇所 |
| --- | --- |
| 長さの検査 `text.len() != digest.len() * 2` を外す | 1 の `short`（31 バイトで通ってしまう）、`long` |
| 許す文字を `b.is_ascii_hexdigit()` に広げる | 1 の `upper`、2 の大文字 |
| 16 進の文字の検査を外す（長さだけ見る） | 1 の `non_hex`・`non_ascii` |
| a–f の値を `n - b'a'`（+10 を外す） | 1 の値と `Display` の戻り |
| `Deserialize` で `parse` の失敗を `TargetToken([0; 32])` にする | 2 の大文字 |

`str::len` を `chars().count()` にする変異は、16 進の検査が ASCII でないバイトを必ず拒むので観測できない（等価な変異）。この試験では扱わない。

## 試験の実行

```sh
cargo test --locked -p rrx --lib -- cockpit::server::tests::target_token_
```

最後にプロジェクトの `scripts/local-ci.sh` を流す（#125 の全件確認とまとめる場合は、まとめたブランチで 1 回）。
