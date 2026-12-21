# #158 共有の private /tmp のディレクトリで、macOS の ACL を拒否する

要件は `doc/requirements/issue-158-requirements.md`。土台は #153 の helper（`crates/rrx/src/private_tmp.rs`）。

## 決定

### 1. ACL を読む小さな crate を足す

`crates/rrx` は workspace の `unsafe_code = "forbid"` を継ぐので、ACL を読む FFI を置けない。unsafe を許す既存の crate は、プロセスの発見（`rrx-process-tracker`）と、起動の境界の記述子の整理（`rrx-spawn-hygiene`）で、どちらも目的が違う。そこで、新しい crate `rrx-fs-acl` を足す。

- 公開する関数は 1 つ：`has_extended_acl(path: &Path) -> io::Result<bool>`。リンクをたどらない。
- macOS では `acl_get_link_np(path, ACL_TYPE_EXTENDED)` を呼ぶ。
  - NULL で `errno` が `ENOENT` なら、`symlink_metadata` でパスがあるかを確かめる。あれば ACL が無い（`Ok(false)`）。無ければ `NotFound` を返す。
  - 項目が 1 つでもあれば `Ok(true)`。項目 0 の ACL は `Ok(false)`。項目は `acl_get_entry(ACL_FIRST_ENTRY)` で調べる。
  - ほかの失敗は、その `errno` のエラーを返す。
  - 得た ACL は必ず `acl_free` で返す。
- それ以外の OS では `Ok(false)` を返す（FFI を持たない）。
- 宣言は SDK の `sys/acl.h` に合わせて crate の中に書く（`libc` が持つかどうかに依らない）。unsafe は macOS の module 1 つに閉じ、crate は `unsafe_code = "deny"` とする。依存は `libc` だけ。
- ACL の項目の意味（allow か deny か、誰に何を許すか）は解釈しない。1 つでもあれば拒否する。

### 2. helper の 3 か所で確かめる

`private_tmp.rs` の次の 3 つの確認に、«拡張 ACL が無い» を足す。

| 関数 | 対象 | 拒否したときの扱い |
|---|---|---|
| `verify_lookup_directory` | `/tmp` までに名前を探すディレクトリ | 何も作らずに `PermissionDenied`（今の拒否と同じ文言の定数を使う） |
| `verify_reached_directory` | たどり着いた共有のディレクトリ | 同上 |
| `verify` | 作ったディレクトリ | `PrepareError::Protect` になり、作ったディレクトリを消す（今の経路のまま） |

ACL を読めないとき（`has_extended_acl` がエラー）も、その確認の失敗として拒否する。

## 却下した案

- 拡張属性 `com.apple.system.Security` を `getxattr` で読む（unsafe が要らない）：この会話の sandbox の中では、ACL の有無に関係なく `Operation not permitted` になった。sandbox の外で読めるかは確かめていない。どちらにしても、OS が非公開の名前の読み取りを制限しうるので、公開の API に頼る。
- `ls -le` を起動して出力を読む：プロセスを起動し、表示の形式に頼る。
- 既存の `rrx-spawn-hygiene` に関数を足す：crate の目的（起動の境界の記述子）と合わない。

## 残るリスク

- 確かめた後に root が ACL を付ける・mount を差し替える：root の操作として受け入れる。
- 名前を探すディレクトリ・たどり着いたディレクトリの ACL の拒否は、root の持ち物のディレクトリに ACL を付けられないので、試験で個別に作れない。判定の関数の試験と、確認を外す変異で守る。

## 影響範囲分析

- **変更対象**：新しい crate `crates/rrx-fs-acl`（workspace の members、`Cargo.lock`）、`crates/rrx/Cargo.toml`（依存の追加）、`private_tmp.rs` の `verify_lookup_directory`・`verify_reached_directory`・`verify`。
- **影響を受ける箇所**：helper の呼び出し元は 3 つ（`cli/endpoint.rs` の制御の窓口、`execution/owner.rs` の Runtime の IPC、`codex/transport.rs` の Codex の IPC）。どれも `PrepareError` を既に扱っているので変えない。
- **影響種別**：セキュリティ（ほかの利用者に許す ACL の経路を閉じる）。互換性：ACL の無い通常の macOS と Linux では変わらない。管理者が `/tmp` に ACL を付けた環境では、helper は作る前に失敗する。
- **local-ci**：新しい crate は workspace の fmt・clippy・test に自動で入る。Linux の検証コンテナでは FFI の無い経路だけが動く。
- **マスター設計書**：`doc/design/master/architecture.md` の helper の段落の «ACL は無いものとする» を、«macOS では拡張 ACL があれば拒否する» に書き換える。

## 試験

| 試験 | 守る性質 | 落ちるべき変異 |
|---|---|---|
| `rrx-fs-acl`：自分の一時ディレクトリは `false`、`/bin/chmod +a` で ACL を付けると `true`、`chmod -N` で外すと `false`（macOS だけ） | 判定が ACL の有無に従う | 常に `false` を返す／常に `true` を返す |
| `rrx-fs-acl`：無いパスは `NotFound` | 無いことを «ACL が無い» と取り違えない | `ENOENT` をすべて `Ok(false)` にする |
| `rrx-fs-acl`：リンクの先に ACL があっても、リンク自体は `false` | リンクをたどらない | `acl_get_file` に替える |
| `private_tmp`：`verify` は、ACL を付けた自分のディレクトリを拒否する。外すと受け入れる | AC1 | `verify` の確認を外す |
| `private_tmp`：`prepare_with` で作った直後に ACL を付けると `PrepareError::Protect` になり、ディレクトリが残らない | AC1 | 同上 |
| `private_tmp`：既存の試験（実際の `/tmp` を受け入れる、など）がそのまま通る | AC3 | — |
| 名前を探すディレクトリ・たどり着いたディレクトリの確認を外す変異 | AC2 | 判定の関数の試験は通るので、この 2 つは «検出できない» と記録に書く |

ACL を付ける試験は `/bin/chmod +a` を起動する。macOS だけで動かし、Linux では `cfg` で外す。

## 状態：保留（2026-12-18、オーナーの判断）

実装しない。前提（`/tmp` とそこに至るディレクトリに ACL が無いこと）は、マスター設計書の今の記述のまま残す。

**理由**：この弱点が起きるのは、管理者が `/tmp` に ACL を付けた Mac だけである。ほかの利用者が実際に入れるかは、2 人目のアカウントが要るので確かめていない。重大度は Low で、ACL を読む FFI の crate を足す手間に見合わない。

**再開するときに直すこと**（Sol の設計レビュー 1 巡目、必須 7 件・任意 1 件）：

1. `acl_get_link_np` は、ACL が無いときと読み取りに失敗したときを見分けられない場合がある。`getattrlist` の `ATTR_CMN_EXTENDED_SECURITY` と返った属性のマスクで判定する。
2. ほかの利用者が実際に入れる・名前を変えられるかは、ACL の無い対照と同じ、持ち主でも root でもない利用者で実機で確かめる。予防として拒否する判断とは分けて記録する。
3. 名前を探すディレクトリとたどり着いたディレクトリの確認の配線は、ACL を読む関数を差し替えて、`Ok(true)` と `Err` の両方で試験する。
4. 作ったディレクトリの片付けは、`remove_dir` が失敗すると `TempDir` の後始末に任せ、失敗を知らせない。片付けの保証を要件に書き、本物の `protect` を通す試験にする。
5. `acl_get_entry` を使う場合は、空の ACL・`errno` の保存・`acl_free` の所有を明記する。
6. 試験の表に OS と前提を書く（無いパスの `NotFound` は macOS だけ）。
7. マスター設計書の Linux の前提を残し、macOS で拒否する範囲（`/`・`/private`、deny だけの ACL、照会の失敗）を書く。
8. （任意）ACL で拒否したことと照会の失敗の原因を、エラーに残す。

レビューの本文：`~/.cache/nonagon-review/rrx-i158-design-r1-sol/result.md`
