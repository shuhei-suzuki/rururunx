# #157 Codex の IPC ディレクトリを用意できないときに原因を残す

## 要件

- **目的**：Codex の native アダプタが IPC ディレクトリ（`/tmp` の下の owner-only のディレクトリ）を用意できなかったとき、報告する失敗に原因を残す。今は「作れない」「守れない」の 2 つの決まった文言だけを返し、`private_tmp::prepare` が返す原因（OS のエラー、`tempfile` のエラー、作ったディレクトリの持ち主やモードの確認の拒否）を捨てている。
- **受け入れ条件**：`private_tmp::prepare` が `Create` か `Protect` で失敗したとき、`create_ipc_directory` が返す失敗の文言に、その原因の連鎖が含まれる。これを確かめる試験がある。
- **範囲**：`crates/rrx/src/codex/transport.rs` の `create_ipc_directory` の失敗の変換だけ。
- **範囲外**
  - `private_tmp` の確かめ方。親の `/tmp` の持ち主と sticky を確かめて拒否する処理は #153 で入り、その拒否もこの変換を通って原因として残る。ACL は #158。
  - runtime の IPC ディレクトリ（`execution/owner.rs`）。こちらは既に原因を `anyhow` の文脈に残している。
  - 失敗の種類（`ErrorKind`）。
  - `transport.rs` のほかの決まった文言の失敗（下の «同じ形の箇所»）。

## 決定

`create_ipc_directory` を、準備の関数を受け取る `create_ipc_directory_with(prefix, prepare)` の上に置き、本番では `private_tmp::prepare` を渡す。`create_ipc_directory_with` は、失敗のときに決まった文言の後ろに原因を付ける。

- 種類は今と同じ `ErrorKind::LaunchFailure`。
- 文言は `<決まった文言>: <原因>` とし、原因は `anyhow` の連鎖を `{:#}` で 1 行に並べたもの（`create private directory in /tmp: <OS や helper の拒否>` の形）。
- 決まった文言（`private native IPC directory unavailable`・`cannot protect native IPC directory`）は前に残す。文言の先頭で失敗を見分ける読み手がいても壊れない。

原因の文言に入るのは、`private_tmp` の文脈、OS のエラー、`tempfile` のエラーである。`tempfile` は作成の失敗に、作ろうとした `/tmp/rrx-…` の乱数の名前を付けうる。秘密や利用者の内容は入らない。runtime の IPC ディレクトリ（`execution/owner.rs`）は、同じ `PrepareError` の原因を既に文脈ごと返しており、出す範囲は広がらない。

### 到達できる経路

今の通常の起動（`start`・`start_structured`・`resume`）は、`Availability::require()` で `UnsupportedCapability` を返し、IPC ディレクトリの準備には進まない（マスター設計書 `agent-adapter.md` の Codex の節）。この変換に届くのは、試験用の構成と、将来 native の起動を有効にしたときである。受け入れ条件はこの変換の振る舞いとして満たし、公開の起動経路からの確認は native の起動を有効にする作業に含める。

## 却下した案

- **`PrepareError` を `ErrorKind` の新しい種類に分ける**：呼び出し元に、種類で分岐する読み手が無い。種類を増やすと、種類の一覧を数える試験と、保存した種類を読む側の互換を確かめる必要が出る。受け入れ条件は文言に原因が残ることなので、文言だけを変える。
- **原因を別の欄に持たせる**：`AdapterError` は種類と文言の 2 つだけで、欄を足すと全ての作り手と読み手に波及する。
- **変換だけを別の関数にして試験する**：変換の関数を直接試験すると、`create_ipc_directory` が変換を通さずに決まった文言を返す実装に戻っても試験が通る。準備の関数を差し替えられる 1 つの経路にまとめ、試験も本番も同じ変換を通るようにした。

## 影響範囲分析

- **変更対象**：`create_ipc_directory`（`create_ipc_directory_with` に任せる）と、新しい `create_ipc_directory_with`。
- **呼び出し元**：`transport.rs` の `supervisor_fixture`（試験用）、`NativeServer` の起動、既存の試験 `native_ipc_directory_is_owner_only`。どれも失敗をそのまま `?` で返すか、成功だけを見るので、文言が長くなっても挙動は変わらない。
- **文言の届く先**：失敗は `Cause::Failed(kind, message)` に入って起動元へ返り、初回の起動の失敗ではメモリ上の `SessionStatus.failure` にも入る。長さの上限は無い。`preparation.rs` が 1024 文字で切るのは、`SessionLost` で `owned cleanup unverified:` から始まる後片付けの詳細だけで、この失敗には当たらない。原因の連鎖は、決まった文脈・OS のエラー・`/tmp` の下の名前でできているので、数百文字に収まる。準備の終わりの監査（`codex.preparation.finished`）に入るのは区分・種類の名前・真偽値で、文言は入らない。Store に保存するのは `Session` で、この文言は保存しない。
- **文言の読み手**：`grep` で `private native IPC directory unavailable`・`cannot protect native IPC directory` を `crates/` と `doc/` から探すと、作る側と新しい試験だけで、文言で分岐する読み手も、文言を固定するほかの試験も無い。
- **種類**：`LaunchFailure` のままなので、種類で分岐する処理（再試行・監査）は変わらない。
- **同じ形の箇所**：`transport.rs` には、原因を捨てて決まった文言を返す `map_err(|_| …)` が 14 か所ある。IPC ディレクトリに関わるのは、準備の直後の `canonicalize` の失敗（`invalid native IPC directory`）である。これは `prepare` の `Create`・`Protect` ではなく、受け入れ条件の外なので、今回は変えない。ほかは socket・子のプロセス・ピアの確認の失敗で、決まった文言で区分する作りである。
- **マスター設計書**：Codex の IPC ディレクトリの失敗の文言を書いた節は無い（`doc/design/master/` を `IPC`・`socket` で探した）。変更しない。

## 試験

- `ipc_directory_failure_keeps_the_cause`：`create_ipc_directory_with` に、`PrepareError::Create` と `PrepareError::Protect` をそれぞれ返す準備の関数を渡す。原因は文脈（`cause context`）と根（`root cause`）の 2 段の連鎖にする。次を確かめる。
  - 準備の関数が、渡した接頭辞で呼ばれる。
  - 種類が `LaunchFailure` である。
  - 文言が `<決まった文言>: cause context: root cause` と完全に一致する。
- 本番の配線（`create_ipc_directory` が `private_tmp::prepare` を渡すこと）は、成功の側の既存の試験 `native_ipc_directory_is_owner_only` が通る。
- 変異（`.rrx/i157/check.sh`）
  - K1：原因を捨てて決まった文言だけを返す（直す前の振る舞い）。
  - K2：`{:#}` を `{}` にして、いちばん外の文脈だけを残し、根の原因を捨てる。
  - K3：`Create` の文言を `Protect` の文言にする（2 つが同じ文言になる）。
  - K4：準備の関数に、受け取った接頭辞ではなく決め打ちの別の接頭辞を渡す。
- 回帰：`codex::transport` の試験と clippy を流す。
