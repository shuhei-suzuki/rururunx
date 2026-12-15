# #153 private /tmp の親ディレクトリを確かめる

## 決定

共有の private /tmp の helper（`crates/rrx/src/private_tmp.rs`）は、ディレクトリを作る前に、親の `/tmp` が root の持ち物で sticky のディレクトリであることを確かめる。満たさなければ、何も作らずに `PermissionDenied` で失敗する（呼び出し元には `PrepareError::Create` として返る）。

helper は、作ったディレクトリの権限をパスで直し（`set_permissions`）、パスで確かめる（`symlink_metadata`）。root の持ち物で sticky の親の中では、作った項目の名前を変える・消す・置き換えることができるのは、項目の持ち主（実効の利用者）と root だけになる。そのため、パスで探し直しても、作った項目そのものに届く。親がこの条件を満たさないと、ほかの利用者が項目をリンクに置き換え、権限の修正を別の場所へ向けうる。

`/tmp` は `fs::metadata`（リンクをたどる）で確かめる。macOS の `/tmp` は root の持ち物の `/private/tmp` へのリンクで、リンク自体も root の持ち物なので、たどった先を確かめれば足りる。

## 却下した案

- リンクをたどらずに開いた記述子で直し、確かめる（`O_DIRECTORY | O_NOFOLLOW` で開いて `fchmod`・`fstat`）：umask で持ち主の読み取りの権限が外れたディレクトリ（mode 0300 など）は `O_RDONLY` で開けない。Linux の `O_PATH` の記述子には `fchmod` が使えない。直すべき場合に開けないので、受け入れ条件のもう一方の案（親が root の持ち物で sticky であることを確かめる）を採った。

## 影響範囲分析

- **変更対象**：`private_tmp.rs` の `create`（`create_in` を経由）と、新しい `verify_shared_parent`・`STICKY_BIT`。
- **影響を受ける箇所**：helper の呼び出し元は 3 つ（`cli/endpoint.rs:223` の制御の窓口、`execution/owner.rs:305` の Runtime の IPC、`codex/transport.rs:82` の Codex の IPC）。どれも `PrepareError::Create` を既に扱っているので、呼び出し元は変えない。
- **影響種別**：セキュリティ（ほかの利用者による置き換えの経路を閉じる）。互換性：通常の macOS と Linux（local-ci の Linux のコンテナの `/tmp` は mode 1777 の tmpfs）では、`/tmp` が条件を満たすので、挙動は変わらない。`/tmp` が条件を満たさない環境では、helper は作る前に失敗する。
- **マスター設計書**：`doc/design/master/architecture.md` の private /tmp の helper の段落に、親の条件を書いた。

## 試験

- `shared_parent_accepts_tmp_and_refuses_a_root_owned_non_sticky_directory`：実際の `/tmp` を受け入れ、root の持ち物で sticky でない `/` を拒否する（sticky の確認だけを外す変異を、持ち主の確認に隠れずに捕まえる）。
- `create_in_refuses_a_parent_that_is_not_root_owned_and_sticky`：自分の持ち物の一時ディレクトリを親にして、sticky でない（mode 0777）と拒否し、sticky でも root の持ち物でない（mode 1777）と拒否する（root で試験するときは、後者の確認を省く）。拒否した親は空のままである。
- 変異：`create_in` から確認を外す、持ち主の条件を外す、sticky の条件を外す。それぞれ試験が落ちることを確かめる。
