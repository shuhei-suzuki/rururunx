# Issue #147 設計書 ― Grok native プロファイルの安全な作成

状態は草案。調査基準は main の `e176d123`。受入条件は [Issue #147 要件定義](../requirements/issue-147-requirements.md) に記す。パスはリポジトリのルートからの相対パス。

## 1. 方針

`Profile::new` で、ディレクトリの作成時から別 UID のアクセスを制限し、`agent.md` を排他的に新規作成する。最終権限の補正は、umask が所有者の権限も落とす環境で従来どおり使えるようにするために残す。ファイルの書き込み、権限設定、identity の採取は、新規作成時に開いた同じファイル記述子で行う。

`Cargo.lock` の `tempfile` 3.27.0 は、Unix で `Builder::permissions` の指定があれば `DirBuilderExt::mode` に渡す。作成したディレクトリの権限は指定値から umask で制限されるため、`0700` を指定すれば作成時に group・other への権限は付かない。`agent.md` の `create_new(true)` は `O_CREAT | O_EXCL` で開き、最終パス要素がシンボリックリンクならリンク先の有無を問わず拒否する。`O_NOFOLLOW` は多重防御として併用する。

`TMPDIR` とその祖先については要件 §5 の前提に従う。`TMPDIR` 以下のプロファイル用エントリを別 UID が任意に差し替えられず、別 UID にアクセスを許す ACL がプロファイル用ディレクトリにもその配下のファイルにも継承されない環境（利用者専用の `TMPDIR` か、持ち主が root で sticky bit 付きの共有 `/tmp`）を前提とし、親ディレクトリの所有者・権限・ACL の実行時検査はこの Issue の範囲外とする。

## 2. 変更箇所

本番コードの変更は `crates/rrx/src/adapter/grok/mod.rs` の `Profile::new`、次の 3 つの private 関数と必要な import に閉じる。`Profile::new` はディレクトリの作成、保護、ファイルの書き込みの順に 3 関数をすべて通り、失敗した時点でエラーを返す。

1. `create_profile_directory() -> io::Result<TempDir>` は `tempfile::Builder` で `rrx-grok-` 接頭辞と `.permissions(Permissions::from_mode(0o700))` を指定し、`tempdir()` で作成する。
2. `protect_profile_directory(path: &Path) -> AdapterResult<()>` は、まず `symlink_metadata` で実体がディレクトリ（シンボリックリンクではない）であることと、所有者の UID が実効 UID と一致することを確認する。次に `0700` に補正し、もう一度 `symlink_metadata` で権限ビット（`mode & 0o7777`）が `0700` であることを確認する。種類と所有者を補正の前に確かめるので、リンクを辿ってリンク先の権限を変えることはない。
3. `write_profile(dir: &Path, text: &str) -> AdapterResult<(PathBuf, (u64, u64))>` は `agent.md` を `OpenOptions` の `.write(true).create_new(true).mode(0o600).custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)` で開く。開いた `File` で `write_all`、`set_permissions` による `0400` の設定、`metadata` による `(dev, ino)` の取得を順に行い、`File` を閉じる。`Profile` が保持するのは従来どおり `TempDir`、パス、本文ダイジェスト、identity。`Profile::verify` は引き続きパスを検証する。fchmod と fstat を同じファイル記述子で行うことは設計上の選択で、同一の記述子の使用自体は試験の対象外とする。

失敗時は下表の `LaunchFailure` で戻る。部分的に生成したプロファイルは `TempDir` の既存の後片付けに委ねる。`supervise` には完成した `Profile` だけが渡る。

| 失敗箇所 | 既存の文言 |
|---|---|
| 一時ディレクトリの作成 | `native profile directory unavailable` |
| ディレクトリの権限補正・確認 | `profile directory protection failed` |
| `agent.md` の排他的な open・書き込み | `profile write failed` |
| ファイルの `0400` 設定 | `profile protection failed` |
| ファイルのメタデータ取得 | `profile metadata unavailable` |

## 3. 影響範囲分析

### 3.1 `Profile` の消費者

| 参照箇所 | 影響と対応 |
|---|---|
| `crates/rrx/src/adapter/grok/mod.rs:1234–1238` の `supervise` | 新規起動と再開が共用する生成経路。生成に失敗すると子プロセスを起動しない。起動前の `verify` と `--agent-profile` へ渡すパスの形を維持する。 |
| `crates/rrx/src/adapter/grok/mod.rs:1235,1263` の `profile_digest` | セッション再開で保存済みダイジェストと照合する。本文とダイジェスト計算を保持するため、既存セッションの移行は不要。 |
| `crates/rrx/src/adapter/grok/mod.rs:1235,1274,1529` の `Profile::verify` とその呼び出し | 起動前と `session/prompt` の送信前に、パスの種類・権限・identity・本文を確認する。検証不一致は従来の `OwnershipMismatch`。 |
| `crates/rrx/src/adapter/grok/mod.rs` 内の単体試験と `crates/rrx/tests/grok.rs` の統合試験 | 単体試験は §4 の境界条件を守る。統合試験では `crates/rrx/tests/support/grok_fake.py:12` が実際に `--agent-profile` のファイルを読むため、Executor・判断系・再開の互換性を確認できる。 |

追加のメタデータ確認はプロファイルの作成時に 1 回。公開 API、DB スキーマ、設定、環境変数、共有モジュールの変更は発生しない。`O_NOFOLLOW` の既存の利用箇所（`crates/rrx/src/cli/endpoint.rs:100`、`crates/rrx/src/execution/owner.rs:226`）は、同じ定数を個別の open に適用しているため影響を受けない。

### 3.2 他の一時ディレクトリと直接書き込み

Rust ソースを `rg` で `.tempdir()`、`.tempdir_in()`、`tempfile::tempdir*()`、`fs::write`（`std::fs`・`tokio::fs`、import 経由も確認）、`OpenOptions`、`.create(true)`、`create_new`、`File::create`、`NamedTempFile`、`create_dir`、`create_dir_all`、`DirBuilder` について検索し、`cfg(test)` の fixture と本番呼び出しをソースで照合した。

| 本番箇所 | 確認結果と扱い |
|---|---|
| `crates/rrx/src/execution/owner.rs:303` の `RuntimeOwner::open_mode` | 共有 `/tmp` でモードを指定せずに作り、`crates/rrx/src/execution/ipc.rs:120` で `runtime.sock` を bind する。同型のディレクトリ権限問題。#146 で扱う。 |
| `crates/rrx/src/codex/transport.rs:160–175` の `NativeServer::launch_preparing` | 共有 `/tmp` で作った後に `0700` にする。同型の作成時の権限問題。#146 で扱う。 |
| `crates/rrx/src/cli/endpoint.rs:220–225` の制御ソケット | 作成時に `0700` を指定し、使う前に所有者・種類と group・other の権限を確認している。現行の作成方法で保護される。 |
| `crates/rrx/src/cli/endpoint.rs:240` の `NamedTempFile` | 所有者と権限を確認済みの制御ディレクトリ内に記述子を作成する。 |
| `crates/rrx/src/git.rs:166` の `create_dir_all` | リポジトリ内の worktree 用名前空間を作成する。共有一時領域にプロファイルを置く処理とは独立している。 |
| `crates/rrx/src/execution/owner.rs:190,220` の `OpenOptions` | 状態 DB と owner lock を永続パスで開くための処理。プロファイル用の一時ファイル作成は行わない。 |
| `crates/rrx/src/execution/pipeline/qualification.rs:421–427` の CLI 適格性確認 | `0700` と所有者を確認した親の下で、作成時に `0700` を指定する。現行の作成方法で保護される。 |
| `crates/rrx/src/runtime/pipeline/publication/branch_git.rs:43–60` の `PreparedPush::new` | `.tempdir_in` と `std::fs::write` を併用する。所有者と `0700` を確認した親に一時ディレクトリを作り、その中で空の bare repo を初期化して `objects/info/alternates` を書く。今回の別 UID が書き込める条件は成立しない。 |

`crates/rrx/src/codex/transport.rs:100` 付近の一時ディレクトリ作成は `cfg(test)` の supervisor fixture に属する。Codex の本番経路には Grok の `agent.md` に相当するファイル生成がなく、`crates/rrx/src/codex/preparation.rs` と `crates/rrx/src/codex/session.rs` で見つかったファイル作成は試験用。ほかの本番箇所では、たとえば Pipeline の `launcher.rs` が保護された親の下に `0700` のディレクトリを作り、入力を `create_new` で開く。`results.rs` の `durable_file` と `verification/collector.rs` の `retain` もファイルを排他的に作成する。

本番の直接書き込みで同じ条件に該当するのは Grok の `agent.md`。#147 は main 上の既存 API で完結させる。

### 3.3 マスター設計書への反映

`doc/design/master/agent-adapter.md` の §15 で Grok の説明段落の直後に、ディレクトリ作成時の `0700` 指定と使用前の補正・確認、`agent.md` の排他的な新規作成と最終権限 `0400`、プロセス起動前と `session/prompt` 送信前の種類・権限・identity・ダイジェスト確認、別 UID がエントリを差し替えられずアクセスを許す ACL がプロファイル用ディレクトリにも配下のファイルにも継承されない `TMPDIR` の前提（利用者専用の領域か、持ち主が root で sticky bit 付きの共有 `/tmp`）を英語の現在形で記す。

## 4. テスト方針

| 対応 | 試験で守る性質 |
|---|---|
| AC-1（作成） | `create_profile_directory` の返却直後に `mode & 0o077 == 0` を確認する。同じ試験で `std::fs::create_dir` による対照に group または other のビットが付き、実行時の umask が `Builder::permissions` を外す変異を隠さないことを確認する。 |
| AC-1（補正） | `0500` のディレクトリを `protect_profile_directory` に渡し、`0700` になることを確認する。chmod を除く変異では補正が成功しない。 |
| 補正前の種類確認 | `0755` にしたディレクトリを指すシンボリックリンクを `protect_profile_directory` に渡し、`LaunchFailure` の `profile directory protection failed` で拒否することと、拒否後もリンク先が `0755` のままであることを確認する。種類の確認を省く、`symlink_metadata` を `metadata` に変える、又は種類の確認を補正の後へ戻す変異では、リンク先が `0700` に変わるか拒否されないため、拒否の結果かリンク先のモードの検査で試験が落ちる。 |
| AC-2 | 既存の通常ファイル、既存ファイルを指すシンボリックリンク、リンク先のないシンボリックリンクをそれぞれ `agent.md` として置いた fixture のディレクトリを `write_profile` に渡す。エラー種別と文言、既存ファイル・リンク先のバイト列とモード、リンクの維持、存在しなかったリンク先の不在を確認する。上書きを許す変異は通常ファイルの試験で、`std::fs::write` に戻す変異はリンクの試験でも検出する。`O_NOFOLLOW` は多重防御であり、単独で外す変異は対象外とする。 |
| AC-3（本文の互換性） | 両ロールについて、`Profile::new(decision)` の `hash` が main `e176d123` の本文の sha256 と一致することを確認する。再開時に照合する保存済みのダイジェストとの互換を守り、本文を変える変異（`permissionMode` の値など）で落ちる。 |
| AC-3 | `Profile::new` で正常に生成し、`0400` の通常ファイルであることと `Profile::verify` の成功を確認する。既存の `native_execute_edits_only_owned_files_and_preserves_actual_exit`、`concurrent_native_reviewers_share_exact_lock_and_validate_structured_verdict`、`native_resume_requires_fresh_checkpoint_preserves_uuid_and_discards_replay` で起動、判断系ロール、再開を確認する。 |

単体試験は同一プロセス内で作成の境界を直接観測し、umask は変更しない。実行タイミングの競争や別 UID の起動は試験に必要としない。

試験で守らない確認と既知の限界は次のとおり。

- `protect_profile_directory` の uid の確認（所有者が実効 UID と一致すること）と、補正後の `0700` の再確認は、別 UID の持ち物や chmod が効かない状態を用意しないと観測できない。この 2 つは多重防御として残し、試験では守らない。
- AC-1（作成）の試験は、group または other のビットを残す umask を前提にする。umask が `077` の環境では対照の `assert_ne!` が落ちる。黙って通らずに落ちることで前提の不成立を知らせるもので、意図した振る舞いとする。子プロセスで umask を固定する案は、設計レビューで in-process の試験にすると決めたため採らない。
- `Profile::new` で補正（`protect_profile_directory`）をファイル作成の後に移す変異は、通常の umask では作成時から `0700` のため観測できず、検出しない。
- `Profile::verify` が権限を `& 0o777` で見る点は main からある差で、`0400` を設定する fchmod で特殊なビットは消えるため実害がない。この Issue の範囲外として変えない。実装段階では macOS と Linux で回帰試験を実行し、`CLAUDE.md` に従って対象 SHA と結果を記録する。
