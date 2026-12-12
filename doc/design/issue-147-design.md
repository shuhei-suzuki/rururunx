# Issue #147 設計書 ― Grok native プロファイルの安全な作成

状態は草案。調査基準は main の `e176d123`。受入条件は [Issue #147 要件定義](../requirements/issue-147-requirements.md) に記す。パスはリポジトリのルートからの相対パス。

## 1. 方針

`Profile::new` で、ディレクトリの作成時から別 UID のアクセスを制限し、`agent.md` を排他的に新規作成する。最終権限の補正は、umask が所有者の権限も落とす環境で従来どおり使えるようにするために残す。ファイルの書き込み、権限設定、identity の採取は、新規作成時に開いた同じファイル記述子で行う。

`Cargo.lock` の `tempfile` 3.27.0 は、Unix で `Builder::permissions` の指定があれば `DirBuilderExt::mode` に渡す。作成したディレクトリの権限は指定値から umask で制限されるため、`0700` を指定すれば作成時に group・other への権限は付かない。`O_NOFOLLOW` は `agent.md` の最終パス要素に適用する。`TMPDIR` とその祖先については要件 §5 の前提に従う。

## 2. 変更箇所

本番コードの変更は `crates/rrx/src/adapter/grok/mod.rs` の private な `Profile::new` と必要な import に閉じる。

1. `tempfile::Builder` の `rrx-grok-` 接頭辞と `tempdir()` を維持し、`.permissions(std::fs::Permissions::from_mode(0o700))` を追加する。生成直後に既存の処理で `0700` に補正し、`symlink_metadata` でディレクトリの種類と権限ビットが `0700` であることを確認してから中に書き込む。
2. `agent.md` を `OpenOptions` の `.write(true).create_new(true).custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32).mode(0o600)` で開き、既存の本文を `write_all` する。`OpenOptionsExt` と既存依存の `rustix` を使う。名前の存在は `open` の結果で判定する。
3. 書き込みが完了した同じ `File` に `set_permissions` で `0400` を設定し、`File::metadata` から従来どおり `(dev, ino)` を記録する。本文のダイジェストの計算、`Profile` が `TempDir` を保持する寿命、`Profile::verify` のパスに対する検証は維持する。
4. 失敗時は下表の `LaunchFailure` で戻る。部分的に生成したプロファイルは `TempDir` の既存の後片付けに委ねる。`supervise` には完成した `Profile` だけが渡る。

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
| `crates/rrx/src/adapter/grok/mod.rs:1230–1234` の `supervise` | 新規起動と再開が共用する生成経路。生成に失敗すると子プロセスを起動しない。起動前の `verify` と `--agent-profile` へ渡すパスの形を維持する。 |
| `crates/rrx/src/adapter/grok/mod.rs:1231,1259` の `profile_digest` | セッション再開で保存済みダイジェストと照合する。本文とダイジェスト計算を保持するため、既存セッションの移行は不要。 |
| `crates/rrx/src/adapter/grok/mod.rs:1231,1270,1541–1557` の `verify` | 起動前と `session/prompt` の送信前に、パスの種類・権限・identity・本文を確認する。検証不一致は従来の `OwnershipMismatch`。 |
| `crates/rrx/src/adapter/grok/mod.rs` 内の単体試験と `crates/rrx/tests/grok.rs` の統合試験 | 単体試験は §4 の境界条件を守る。統合試験では `crates/rrx/tests/support/grok_fake.py:12` が実際に `--agent-profile` のファイルを読むため、Executor・判断系・再開の互換性を確認できる。 |

追加のメタデータ確認はプロファイルの作成時に 1 回。公開 API、DB スキーマ、設定、環境変数、共有モジュールの変更は発生しない。`O_NOFOLLOW` の既存の利用箇所（`crates/rrx/src/cli/endpoint.rs:100`、`crates/rrx/src/execution/owner.rs:226`）は、同じ定数を個別の open に適用しているため影響を受けない。

### 3.2 他の一時ディレクトリと直接書き込み

Rust ソースを `rg` で `.tempdir()`、`.tempdir_in()`、`tempfile::tempdir*()` と `fs::write`（`std::fs`・`tokio::fs`、import 経由も確認）について検索し、`cfg(test)` の fixture と本番呼び出しをソースで照合した。

| 本番箇所 | 確認結果と扱い |
|---|---|
| `crates/rrx/src/execution/owner.rs:303` の `RuntimeOwner::open_mode` | 共有 `/tmp` でモードを指定せずに作り、`crates/rrx/src/execution/ipc.rs:120` で `runtime.sock` を bind する。同型のディレクトリ権限問題。#146 で扱う。 |
| `crates/rrx/src/codex/transport.rs:160–175` の `NativeServer::launch_preparing` | 共有 `/tmp` で作った後に `0700` にする。同型の作成時の権限問題。#146 で扱う。 |
| `crates/rrx/src/cli/endpoint.rs:220–225` の制御ソケット | 作成時に `0700` を指定し、使う前に所有者・種類と group・other の権限を確認している。現行の作成方法で保護される。 |
| `crates/rrx/src/execution/pipeline/qualification.rs:421–427` の CLI 適格性確認 | `0700` と所有者を確認した親の下で、作成時に `0700` を指定する。現行の作成方法で保護される。 |
| `crates/rrx/src/runtime/pipeline/publication/branch_git.rs:43–60` の `PreparedPush::new` | `.tempdir_in` と `std::fs::write` を併用する。所有者と `0700` を確認した親に一時ディレクトリを作り、その中で空の bare repo を初期化して `objects/info/alternates` を書く。今回の別 UID が書き込める条件は成立しない。 |

本番の直接書き込みで同じ条件に該当するのは Grok の `agent.md`。#147 は main 上の既存 API で完結させる。実装時に確定したプロファイル保護を `doc/design/master/agent-adapter.md` に反映する。

## 4. テスト方針

| 対応 | 試験で守る性質 |
|---|---|
| AC-1 | `Profile::new` が使うディレクトリ生成処理で、`tempdir()` の直後、`chmod` 前の `mode & 0o077 == 0` を観測する。同じ処理を独立したテスト子プロセスから実行し、緩い umask（`000`）では作成時、厳しい umask（`0777`）では補正後の `0700` を検査する。umask はテスト起動用の専用シェルで設定して子に継承させる。rrx とテストランナーの umask は変更しない。`Builder::permissions` を外す変異では、緩い umask の検査が落ちることを確認する。 |
| AC-2 | `Profile::new` が使うファイル作成処理に、専用 fixture 内の既存の通常ファイル、既存ファイルを指すシンボリックリンク、リンク先のないシンボリックリンクを渡す。エラー種別と文言、既存ファイル・リンク先のバイト列とモード、リンクの維持、存在しなかったリンク先の不在を確認する。通常ファイルを上書き可能に戻す変異で検査が落ちることを確認する。 |
| AC-3 | `Profile::new` で正常に生成し、`0400` の通常ファイルであることと `Profile::verify` の成功を確認する。既存の `native_execute_edits_only_owned_files_and_preserves_actual_exit`、`concurrent_native_reviewers_share_exact_lock_and_validate_structured_verdict`、`native_resume_requires_fresh_checkpoint_preserves_uuid_and_discards_replay` で起動、判断系ロール、再開を確認する。 |

単体試験は作成の境界を直接観測し、同じ実装を `Profile::new` からも使う。実行タイミングの競争や別 UID の起動は試験に必要としない。実装段階では macOS と Linux で回帰試験を実行し、`CLAUDE.md` に従って対象 SHA と結果を記録する。
