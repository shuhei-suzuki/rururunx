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

`create_ipc_directory` は、失敗のときに決まった文言の後ろに原因を付ける。準備は `prepare_private_directory` を呼ぶ。本番のビルドでは、これは `private_tmp::prepare` の別名（`use … as`）である。試験のビルドだけは、同じ名前の関数が、そのスレッドで次の 1 回の準備を指定した失敗にできる。これで試験は `create_ipc_directory` そのものを呼び、共有の `/tmp` を変えずに失敗の経路を通る。

- 種類は今と同じ `ErrorKind::LaunchFailure`。
- 文言は `<決まった文言>: <原因>` とし、原因は `anyhow` の連鎖を `{:#}` で 1 行に並べたもの（`create private directory in /tmp: <OS や helper の拒否>` の形）。
- 決まった文言（`private native IPC directory unavailable`・`cannot protect native IPC directory`）は前に残す。文言の先頭で失敗を見分ける読み手がいても壊れない。

原因の文言に入るのは、`private_tmp` の文脈、OS のエラー、`tempfile` のエラーである。`tempfile` は作成の失敗に、作ろうとした `/tmp/rrx-…` の乱数の名前を付けうる。秘密や利用者の内容は入らない。runtime の IPC ディレクトリ（`execution/owner.rs`）は、同じ `PrepareError` の原因を既に文脈ごと返しており、出す範囲は広がらない。

### 到達できる経路

今の通常の起動（`start`・`start_structured`・`resume`）は、`Availability::require()` で `UnsupportedCapability` を返し、IPC ディレクトリの準備には進まない（マスター設計書 `agent-adapter.md` の Codex の節）。この変換に届くのは、試験用の構成と、将来 native の起動を有効にしたときである。受け入れ条件はこの変換の振る舞いとして満たし、公開の起動経路からの確認は native の起動を有効にする作業に含める。

## 却下した案

- **`PrepareError` を `ErrorKind` の新しい種類に分ける**：呼び出し元に、種類で分岐する読み手が無い。種類を増やすと、種類の一覧を数える試験と、保存した種類を読む側の互換を確かめる必要が出る。受け入れ条件は文言に原因が残ることなので、文言だけを変える。
- **原因を別の欄に持たせる**：`AdapterError` は種類と文言の 2 つだけで、欄を足すと全ての作り手と読み手に波及する。
- **変換だけを別の関数にして試験する**、**準備の関数を引数に取る関数を挟み、`create_ipc_directory` はそれに `private_tmp::prepare` を渡すだけにする**：どちらも、試験が通るのは間に挟んだ関数で、`create_ipc_directory` が原因を捨てる実装に戻っても試験が通る。同じ種類の指摘（本番の入口を試験が通らない）が 2 巡続いたので、挟む関数をやめ、試験が `create_ipc_directory` そのものを呼ぶ形に単純化した。試験で通らないのは、本番のビルドの別名の 1 行（`use private_tmp::prepare as prepare_private_directory`）だけである。

## 影響範囲分析

- **変更対象**：`create_ipc_directory` と、新しい `prepare_private_directory`（本番は `private_tmp::prepare` の別名、試験のビルドは失敗を差し込める関数）、試験のモジュールのスレッドごとの 2 つの値。
- **呼び出し元**：`transport.rs` の `supervisor_fixture`（試験用）、`NativeServer` の起動、既存の試験 `native_ipc_directory_is_owner_only`。どれも失敗をそのまま `?` で返すか、成功だけを見るので、文言が長くなっても挙動は変わらない。
- **文言の届く先**：失敗は `Cause::Failed(kind, message)` に入って起動元へ返り、初回の起動の失敗ではメモリ上の `SessionStatus.failure` にも入る。失敗の状態の保存・公開も失敗した場合は、そちらのエラーが優先して起動元へ返る（今と同じ）。準備の失敗より先にキャンセルが確定していた場合は、キャンセルが起動元へ返り、この失敗は後から起きた失敗として種類だけが残る（今と同じ）。長さの上限は無い。`preparation.rs` が 1024 文字で切るのは、`SessionLost` で `owned cleanup unverified:` から始まる後片付けの詳細だけで、この失敗には当たらない。原因の連鎖は、決まった文脈・OS のエラー・`/tmp` の下の名前でできているので、数百文字に収まる。準備の終わりの監査（`codex.preparation.finished`）に入るのは、Session の ID・区分・種類の名前・真偽値・不確かさの理由（決まった文言）で、この失敗の文言は入らない。Store に保存するのは `Session` で、この文言は保存しない。
- **文言の読み手**：`grep` で `private native IPC directory unavailable`・`cannot protect native IPC directory` を `crates/` と `doc/` から探すと、作る側と新しい試験だけで、文言で分岐する読み手も、文言を固定するほかの試験も無い。
- **種類**：`LaunchFailure` のままなので、種類で分岐する処理（再試行・監査）は変わらない。
- **同じ形の箇所**：`transport.rs` には、原因を捨てて決まった文言を返す `map_err(|_| …)` が 14 か所ある。IPC ディレクトリに関わるのは、準備の直後の `canonicalize` の失敗（`invalid native IPC directory`）である。これは `prepare` の `Create`・`Protect` ではなく、受け入れ条件の外なので、今回は変えない。ほかは socket・子のプロセス・ピアの確認の失敗で、決まった文言で区分する作りである。
- **マスター設計書**：Codex の IPC ディレクトリの失敗の文言を書いた節は無い（`doc/design/master/` を `IPC`・`socket` で探した）。変更しない。

## 試験

- `ipc_directory_failure_keeps_the_cause`：次の準備を `PrepareError::Create`（接頭辞 `rrx-`）と `PrepareError::Protect`（接頭辞 `rrx-test-`）の失敗にして、`create_ipc_directory` を呼ぶ。原因は文脈（`cause context`）と根（`root cause`）の 2 段の連鎖にする。次を確かめる。
  - 準備が、渡した接頭辞で呼ばれる（2 つの場合で接頭辞を変えている）。
  - 種類が `LaunchFailure` である。
  - 文言が `<決まった文言>: cause context: root cause` と完全に一致する。
- 成功の側は、既存の試験 `native_ipc_directory_is_owner_only` が本物の `private_tmp::prepare` を通る。
- 変異（`.rrx/i157/check.sh`）
  - K1：`create_ipc_directory` が原因を捨てて決まった文言だけを返す（直す前の振る舞い）。
  - K2：`{:#}` を `{}` にして、いちばん外の文脈だけを残し、根の原因を捨てる。
  - K3：`Create` の文言を `Protect` の文言にする（2 つが同じ文言になる）。
  - K4：準備に、受け取った接頭辞ではなく本番の接頭辞 `rrx-` を決め打ちで渡す。
- 回帰：`codex::transport` の試験と clippy を流す。
