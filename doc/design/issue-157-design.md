# #157 Codex の IPC ディレクトリを用意できないときに原因を残す

## 要件

- **目的**：Codex の native アダプタが IPC ディレクトリ（`/tmp` の下の owner-only のディレクトリ）を用意できなかったとき、報告する失敗に原因を残す。今は「作れない」「守れない」の 2 つの決まった文言だけを返し、原因（`/tmp` の持ち主や sticky の拒否、OS のエラーなど）を捨てている。
- **受け入れ条件**：用意できないときの失敗の文言に原因が含まれる。これを確かめる試験がある。
- **範囲**：`crates/rrx/src/codex/transport.rs` の `create_ipc_directory` の失敗の変換だけ。
- **範囲外**：`private_tmp` の確かめ方（#153・#158）、runtime の IPC ディレクトリ（`execution/owner.rs`。こちらは既に原因を `anyhow` の文脈に残している）、失敗の種類（`ErrorKind`）。

## 決定

`create_ipc_directory` の失敗の変換を `ipc_directory_failure(PrepareError) -> AdapterError` に分け、決まった文言の後ろに原因を付ける。

- 種類は今と同じ `ErrorKind::LaunchFailure`。
- 文言は `<決まった文言>: <原因>` とし、原因は `anyhow` の連鎖を `{:#}` で 1 行に並べたもの（`create private directory in /tmp: <OS や helper の拒否>` の形）。
- 決まった文言（`private native IPC directory unavailable`・`cannot protect native IPC directory`）は前に残す。文言の先頭で失敗を見分ける読み手がいても壊れない。

原因の文言に入るのは、`private_tmp` の文脈、OS のエラー、`tempfile` のエラーで、出てきうるパスは `/tmp` の下の作業用の名前だけである。秘密や利用者の内容は入らない。同じファイルの socket の `bind` の失敗も、既に OS のエラーの文言をそのまま返している。

## 却下した案

- **`PrepareError` を `ErrorKind` の新しい種類に分ける**：呼び出し元に、種類で分岐する読み手が無い。種類を増やすと、種類の一覧を数える試験と、保存した種類を読む側の互換を確かめる必要が出る。受け入れ条件は文言に原因が残ることなので、文言だけを変える。
- **原因を別の欄に持たせる**：`AdapterError` は種類と文言の 2 つだけで、欄を足すと全ての作り手と読み手に波及する。

## 影響範囲分析

- **変更対象**：`create_ipc_directory`（変換を新しい `ipc_directory_failure` に移す）。
- **呼び出し元**：`transport.rs` の `supervisor_fixture`（試験用）、`NativeServer` の起動、既存の試験 `native_ipc_directory_is_owner_only`。どれも失敗をそのまま `?` で返すか、成功だけを見るので、文言が長くなっても挙動は変わらない。
- **文言の読み手**：`grep` で `private native IPC directory unavailable`・`cannot protect native IPC directory` を探すと、作る側の 2 か所だけで、文言で分岐する読み手も、文言を固定する試験も無い。失敗の文言は `Cause::Failed` で持ち回り、`preparation.rs` は詳細を 1024 文字で切る。原因の連鎖は数百文字に収まる。
- **種類**：`LaunchFailure` のままなので、種類で分岐する処理（再試行・監査）は変わらない。
- **マスター設計書**：Codex の IPC ディレクトリの失敗の文言を書いた節は無い（`doc/design/master/` を `IPC`・`socket` で探した）。変更しない。

## 試験

- `ipc_directory_failure_keeps_the_cause`：`PrepareError::Create` と `PrepareError::Protect` に、それぞれ原因の連鎖（文脈と根の原因）を入れて変換し、次を確かめる。
  - 種類が `LaunchFailure` である。
  - 文言が `<決まった文言>: <文脈>: <根の原因>` と完全に一致する。
- 変異：原因を捨てる（今の実装に戻す）、連鎖の根だけを残す（`{}` にする）、`Create` と `Protect` の文言を入れ替える。どれも試験が落ちることを確かめる。
- 回帰：`codex::transport` の試験を流す。
