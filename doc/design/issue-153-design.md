# #153 private /tmp の親ディレクトリを確かめる

## 決定

共有の private /tmp の helper（`crates/rrx/src/private_tmp.rs`）は、ディレクトリを作る前に、親の `/tmp` について次を確かめる。満たさなければ、何も作らずに失敗する（呼び出し元には `PrepareError::Create` として返る）。

- `/tmp` を解決した先（`canonicalize`）が、root の持ち物で sticky のディレクトリである。
- `/tmp` というパスの上にあるディレクトリと、解決した先の上にあるディレクトリが、どれも root の持ち物で、group と other が書けない（書けるなら sticky）。macOS では `/` と `/private` が対象になる。

条件を満たさない場合は `PermissionDenied` を返す。`/tmp` や途中のディレクトリが無い場合や読めない場合は、`canonicalize`・`metadata` のエラー（`NotFound` など）をそのまま返す。

helper は、作ったディレクトリの権限をパスで直し（`set_permissions`）、パスで確かめる（`symlink_metadata`）。呼び出し元も、socket のパスで `bind` し、接続する側もパスで探す。root の持ち物で sticky の親の中では、作った項目の名前を変える・消す・置き換えることができるのは、項目の持ち主（実効の利用者）と root だけになる。親より上のディレクトリと、`/tmp` のリンクを置くディレクトリを、ほかの利用者が書けなければ、`/tmp` の行き先も差し替えられない。そのため、パスで探し直しても、作った項目そのものに届く。

## 前提と残るリスク

- **ACL**：確かめるのは持ち主と mode のビットだけで、ACL は見ない。macOS で `/tmp` に、削除を許す ACE を継承させる設定があると、上の性質は成り立たないおそれがある（実機では確かめていない）。ACL の無い `/tmp` を前提とする。この機械の `/private/tmp` には ACL が無いことを確かめた。実機での確認は #158 で行う。
- **root の操作**：確かめるときと作るときで、`/tmp` を別々に解決する。その間に root が mount で `/tmp` を差し替えると、確かめていない場所に作る。root の操作なので受け入れる。
- **試験を root で流す場合**：root は書き込みのビットを無視し、試験用のディレクトリも root の持ち物になる。そのため、持ち主の確認を外す変異と、確認を作成の後へ移す変異は、root では捕まらない。local-ci のホストと Linux のコンテナは root ではない利用者で流す。

## 却下した案

- リンクをたどらずに開いた記述子で直し、確かめる（親を記述子で開き、`mkdirat`・`fchmodat(AT_SYMLINK_NOFOLLOW)`・`fstatat` を使う）：作ったディレクトリの修正と確認は、これでパスの解決を避けられる。しかし呼び出し元は、socket の `bind`、接続する側の探索、後片付けで、どうしてもパスを使う。パスで探し直しても作った項目に届くには、いずれにせよ親と祖先の条件が要る。そのため、受け入れ条件のもう一方の案（親が root の持ち物で sticky であることを確かめる）を採った。

## 影響範囲分析

- **変更対象**：`private_tmp.rs` の `create`（`create_in` を経由）と、新しい `verify_shared_parent`・`verify_ancestor`・`refused`・`STICKY_BIT`・拒否の文言の定数。
- **影響を受ける箇所**：helper の呼び出し元は 3 つ（`cli/endpoint.rs:223` の制御の窓口、`execution/owner.rs:305` の Runtime の IPC、`codex/transport.rs:82` の Codex の IPC）。どれも `PrepareError::Create` を既に扱っているので、呼び出し元は変えない。作る場所は今までどおり `/tmp` で、socket のパスの長さは変わらない。
- **影響種別**：セキュリティ（ほかの利用者による置き換えの経路を閉じる）。互換性：通常の macOS（`/`・`/private` は root の持ち物で 755、`/private/tmp` は 1777）と Linux（local-ci の Linux のコンテナの `/tmp` は mode 1777 の tmpfs）では、条件を満たすので、挙動は変わらない。条件を満たさない環境では、helper は作る前に失敗する。
- **マスター設計書**：`doc/design/master/architecture.md` の private /tmp の helper の段落に、親と祖先の条件と前提を書いた。
- **別 Issue（#157）**：Codex の IPC は `PrepareError::Create` の原因を捨てて固定の文言を返すので、`/tmp` の条件で拒否したことが利用者に伝わらない。

## 試験

- `shared_parent_accepts_tmp_and_refuses_a_root_owned_non_sticky_directory`：実際の `/tmp` を受け入れ、root の持ち物で sticky でない `/` を拒否する（sticky の確認だけを外す変異を、持ち主の確認に隠れずに捕まえる）。
- `create_in_refuses_a_parent_that_is_not_root_owned_and_sticky`：自分の持ち物の、書き込めない一時ディレクトリを親にする。sticky でない（mode 0500）場合も、sticky でも root の持ち物でない（mode 1500）場合も、親の確認の文言で拒否する。作成を先に試すと別のエラーになるので、確認が作成より前にあることも確かめる。拒否した親は空のままである。
- `shared_parent_refuses_a_link_in_a_directory_not_owned_by_root`：自分の持ち物のディレクトリに置いた `/tmp` へのリンクを、祖先の確認の文言で拒否する。
- 変異：確認を外す、持ち主の条件を外す、sticky の条件を外す、祖先の確認を外す、確認を作成の後へ移す。それぞれ試験が落ちることを確かめる。
