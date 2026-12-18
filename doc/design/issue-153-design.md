# #153 private /tmp の親ディレクトリを確かめる

## 決定

共有の private /tmp の helper（`crates/rrx/src/private_tmp.rs`）は、ディレクトリを作る前に、親の `/tmp` を名前 1 つずつ自分でたどり（リンクもたどる。上限 32 個）、次を確かめる。満たさなければ、何も作らずに失敗する（呼び出し元には `PrepareError::Create` として返る）。

- 名前を探すディレクトリ（リンクをたどった先で探すものも含む）が、どれも root の持ち物で、group と other が書けない。sticky でも例外にしない。macOS では `/` と `/private` が対象になる。
- たどり着いたディレクトリが、root の持ち物で sticky である。
- 相対のパスと、パスやリンクの中の `..` は受け付けない。たどり方と OS の解決が食い違う余地を残さないためで、通常の `/tmp` には `..` は要らない。

条件を満たさない場合は `PermissionDenied` を返す。途中の項目が無い場合や読めない場合は、`symlink_metadata`・`read_link` のエラー（`NotFound` など）をそのまま返す。

helper は、作ったディレクトリの権限をパスで直し（`set_permissions`）、パスで確かめる（`symlink_metadata`）。呼び出し元も、socket のパスで `bind` し、接続する側もパスで探す。root の持ち物で sticky の親の中では、作った項目の名前を変える・消す・置き換えることができるのは、項目の持ち主（実効の利用者）と root だけになる。`/tmp` に至るまでに名前を探すディレクトリをほかの利用者が書けなければ、途中のリンクも含めて、`/tmp` の行き先は差し替えられない。そのため、パスで探し直しても、作った項目そのものに届く。

当初は `canonicalize` した先と、元のパス・解決した先の祖先を確かめ、祖先は sticky なら書けてもよいとしていた。第 2 巡のレビューで、解決の途中のリンクを置くディレクトリが確かめられないこと、sticky のディレクトリの中の項目はその持ち主が差し替えられることが指摘された。同じ種類の指摘（経路の確かめ漏れ）が 2 巡続いたので、点で直さず、「名前を探すディレクトリはすべて確かめる」という 1 つの規則のたどり方に単純化した。

## 前提と残るリスク

- **ACL**：確かめるのは持ち主と mode のビットだけで、ACL は見ない。macOS で `/tmp` や、そこに至るディレクトリ（`/`・`/private`）に ACL があると、上の性質は成り立たないおそれがある。たとえば、削除や項目の追加を許す ACE や、作ったディレクトリにほかの利用者の一覧・探索を許す継承の ACE である（実機では確かめていない）。`/tmp` とそこに至るディレクトリに、継承するものも含めて ACL が無いことを前提とする。この機械の `/private/tmp` には ACL が無いことを確かめた。実機での確認は #158 で行う。
- **root の操作**：確かめるときと作るときで、`/tmp` を別々に解決する。その間に root が mount で `/tmp` を差し替えると、確かめていない場所に作る。root の操作なので受け入れる。
- **試験を root で流す場合**：root は書き込みのビットを無視し、試験用のディレクトリも root の持ち物になる。そのため、持ち主の確認を外す変異と、確認を作成の後へ移す変異は、root では捕まらない。local-ci のホストと Linux のコンテナは root ではない利用者で流す。
- **試験の限界**：root ではない利用者には、root の持ち物のディレクトリにリンクを置けない。そのため、リンクをたどった先で名前を探すディレクトリの確かめと、絶対パスのリンクで `/` からたどり直す処理は、試験で個別には確かめられない。たどり方の試験（macOS の `/tmp → private/tmp` を受け入れる、自分のディレクトリに置いたリンクを拒否する）と、確かめの関数の単体の試験で守る。確認を作成の後に移し、作成の結果を持ったまま確認のエラーを返す実装も、試験では区別できない（作成のエラーを先に返す実装は捕まる）。

## 却下した案

- リンクをたどらずに開いた記述子で直し、確かめる（親を記述子で開き、`mkdirat`・`fchmodat(AT_SYMLINK_NOFOLLOW)`・`fstatat` を使う）：作ったディレクトリの修正と確認は、これでパスの解決を避けられる。しかし呼び出し元は、socket の `bind`、接続する側の探索、後片付けで、どうしてもパスを使う。パスで探し直しても作った項目に届くには、いずれにせよ、名前を探すディレクトリとたどり着いたディレクトリの条件が要る。そのため、受け入れ条件のもう一方の案（親が root の持ち物で sticky であることを確かめる）を採った。

## 影響範囲分析

- **変更対象**：`private_tmp.rs` の `create`（`create_in` を経由）と、新しい `verify_shared_parent`・`push_steps`・`verify_lookup_directory`・`verify_reached_directory`・`refused`・`STICKY_BIT`・`MAX_LINKS`・拒否の文言の定数。
- **影響を受ける箇所**：helper の呼び出し元は 3 つ（`cli/endpoint.rs:223` の制御の窓口、`execution/owner.rs:305` の Runtime の IPC、`codex/transport.rs:82` の Codex の IPC）。どれも `PrepareError::Create` を既に扱っているので、呼び出し元は変えない。作る場所は今までどおり `/tmp` で、socket のパスの長さは変わらない。
- **影響種別**：セキュリティ（ほかの利用者による置き換えの経路を閉じる）。互換性：通常の macOS（`/`・`/private` は root の持ち物で 755、`/private/tmp` は 1777）と Linux（local-ci の Linux のコンテナの `/tmp` は mode 1777 の tmpfs）では、条件を満たすので、挙動は変わらない。条件を満たさない環境では、helper は作る前に失敗する。
- **マスター設計書**：`doc/design/master/architecture.md` の private /tmp の helper の段落に、名前を探すディレクトリとたどり着いたディレクトリの条件と、前提を書いた。
- **別 Issue（#157）**：Codex の IPC は `PrepareError::Create` の原因を捨てて固定の文言を返すので、`/tmp` の条件で拒否したことが利用者に伝わらない。

## 試験

- `shared_parent_accepts_tmp_and_refuses_a_root_owned_non_sticky_directory`：実際の `/tmp` を受け入れ、root の持ち物で sticky でない `/` を拒否する。
- `create_in_refuses_by_its_own_check`：自分の持ち物の、書き込めない一時ディレクトリ（mode 0500）を親にすると、helper の拒否の文言で拒否する。作成を先に試して作成のエラーを返す実装は、別の文言になるので捕まる。拒否した親は空のままである。
- `shared_parent_refuses_a_link_in_a_directory_not_owned_by_root`：自分の持ち物のディレクトリに置いた `/tmp` へのリンクを拒否する。
- `shared_parent_refuses_a_path_through_tmp_a_relative_path_and_dot_dot`：sticky で誰でも書ける `/tmp` の中の項目を経由するパス（`/tmp` をほかの利用者が書けるときだけ）と、相対のパスと、`..` を含むパスを拒否する。
- `lookup_directory_requires_root_owner_and_no_write_by_others`：名前を探すディレクトリの条件の単体の試験（`/` は受け入れ、自分のディレクトリは拒否する。`/tmp` の実体は、ほかの利用者が書けるときだけ拒否することを確かめる）。
- `reached_directory_requires_root_owner_and_sticky`：たどり着いたディレクトリの条件の単体の試験（`/tmp` の実体は受け入れ、`/` と、自分の持ち物の sticky のディレクトリは拒否する）。
- 変異：確認を外す、たどり着いた先の持ち主・sticky の条件を外す、名前を探すディレクトリの確認を外す、その持ち主・書き込みの条件を外す、`..` を受け入れる、確認を作成の後へ移す。それぞれ試験が落ちることを確かめる。
