# Issue #168 TargetToken の不正な入力を拒む試験の要件

## 目的

ブラウザから届く端末の対象トークン（`TargetToken`）の文字列を、`TargetToken::from_str` が 64 文字の小文字 16 進だけ受け付け、それ以外を `Refusal::TargetStale` で拒むことを、直接の単体試験で守る。今は WebSocket と画面の試験が正しいトークンを間接に通すだけで、長さ違い・大文字・16 進でない文字・ASCII でない文字を拒むことを確かめる試験が無い。

## 対象

- `crates/rrx/src/cockpit/server/mod.rs` の `TargetToken::from_str` と、それを使う `Deserialize`。
- 試験の追加だけ。製品のコードは変えない。

## 対象外

- トークンの作り方（tmux・Ghostty のアダプタの digest）と、トークンを解決する側（`resolve_pane` など）。
- WebSocket の `target` 引数（`ws.rs`）の経路の試験。同じ `parse` を呼ぶだけで、拒んだときの応答は既存の試験が確かめている。

## 受け入れ条件

1. 64 文字の小文字 16 進（0–9 と a–f を両方含む）を受け付け、`Display` で同じ文字列に戻る。
2. 正しいトークンから 1 点だけ変えた次の入力を、どれも `Err(Refusal::TargetStale)` で拒む: 63 文字、65 文字、空、1 文字を大文字にしたもの、1 文字を 16 進でない ASCII（`g`）にしたもの、2 文字を 2 バイトの ASCII でない文字 1 つに替えたもの（バイト長は 64 のまま）。
3. `serde_json` で文字列から `TargetToken` を読むとき、正しいトークンは同じ値になり、大文字を含むトークンはエラーになる。
4. 受け入れ条件 1–3 の試験は、対応する検査を製品のコードから外す変異で落ちる。

## 制約

試験は cockpit の server の既存の試験モジュールに置き、macOS と Linux の両方で動く（OS に依存しない）。秘密・実リソースを使わない。
