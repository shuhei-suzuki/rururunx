# Issue #148 設計 — 制御エンドポイントの一時ディレクトリ

設計レビューの指摘を反映済み。調査基準は `25f901d4`。対象と受け入れ条件は [要件書](../requirements/issue-148-requirements.md) に記す。

## 目的

制御用 Unix ソケットの親を Runtime IPC と Codex native IPC が使う `private_tmp::prepare` で用意する。umask で落ちた所有者の権限を bind 前に補正し、補正・確認に失敗した場合は空のうちに片付ける。

## 判断

1. `crates/rrx/src/cli/endpoint.rs` の `ControlEndpoint::bind` で、既存の公開ロックと残存 descriptor の検査を通過した後に `private_tmp::prepare("rrx-control-")` を呼ぶ。通常ビルドの `prepare` は保護処理 `protect` を渡して内部の `prepare_with` を呼ぶ。`prepare_with` は `/tmp` に `0700` を指定して作り、`protect` が直後に `0700` へ補正してから、`symlink_metadata` で実ディレクトリ・実効 UID・正確なモードを確認する。補正・確認に失敗した場合は、一覧取得を必要としない `remove_dir` で空のディレクトリを削除する。削除に成功すれば `TempDir::keep` で二重削除を防ぐ。OS が削除を拒んだ場合は `TempDir` の `Drop` による片付けに委ね、元の保護エラーを返す。
2. `PrepareError::Create(source)` と `PrepareError::Protect(source)` は、`RuntimeOwner::open_mode` と同様に内側の `anyhow::Error` を取り出し、`prepare control socket directory` の context を付ける。原因チェーンには共通部品が付けた作成・補正・確認の文脈が残る。Codex の transport は同じ分類を adapter 向けの `LaunchFailure` に変換している。制御サービスでは既存の `anyhow` の伝播と `Bind private Runtime control endpoint` の上位 context を使う。
3. 一時ディレクトリを `canonicalize` し、失敗には `canonicalize control socket directory` の context を付ける。macOS の `/tmp` は正規化すると `/private/tmp` になる。正規化した親に `owned_directory(&socket_parent, true)` を当ててから `control.sock` を結合する。この検査は実 UID による既存の公開条件を保つために必要で、実効 UID による `prepare` の確認を補う。`connect_inner` も正規化済みの公開先を実 UID で検査する。
4. `Descriptor::validate` の絶対パス・100 バイト未満の条件、ソケットの `0600`、descriptor の永続化と置換の順序を維持する。`prepare` 成功後、bind が途中で失敗すればローカルの `TempDir` が片付ける。正常時は `_socket_directory` に渡して listener と同じ `ControlEndpoint` の寿命で保持する。

## 影響範囲分析

調査では `rg` で `ControlEndpoint`、`owned_directory`、`owned_private_directory`、`private_tmp::`、`rrx-control-`、`control.sock`、`endpoint.json`、`/tmp`、`tempdir_in`、`mkdtemp` とディレクトリ作成 API を検索し、該当箇所の前後で本番コードと試験を確認した。コードのパスは `crates/rrx/src/` からの相対表記。

| 対象 | 影響と対応 |
|---|---|
| `cli/service.rs:155,182,250` の `serve_with_environment` | 本番の直接の公開元。`rrx serve` と、それを起動する `rrx daemon start` は、保護済みの親でのみ bind する。accept・終了時の descriptor 削除と呼び出し契約は維持する。直接の試験利用は `cli/endpoint.rs` のテストと `cli/daemon/tests.rs:292`。 |
| `cli/client.rs:17`、`cli/read.rs:68`、`cli/project.rs:48`、`cli/daemon.rs:277,339,419,563,590` | descriptor 経由の `connect` / `discover` の消費者。ソケットの配置・命名・descriptor・旧 descriptor の扱い・`Hello`・peer UID の契約を維持する。 |
| `cli/endpoint.rs:79,82,87,209,336,338` の `owned_directory` と `cli/daemon.rs:446,453` | execution root、state 配下の `control`、クライアントが読むソケット親の検査を維持する。`owned_private_directory` は daemon 起動ロックの親に使われる。state 配下の `control` 作成は既存ディレクトリの再利用を許すので、寿命の異なる `/tmp` の使い捨て部品へ移さない。 |
| `codex/transport.rs:82` と `execution/owner.rs:305` | `private_tmp::prepare` の既存の本番呼び出し。prefix、エラー変換、IPC の検査と寿命を維持する。単体試験ビルドでは Codex native IPC と Runtime IPC も観測用のラッパーを通り、同一スレッドで観測を有効にした区間だけ記録する。制御エンドポイントに増える処理は公開時の権限補正とメタデータ確認で、接続・要求ごとの処理には入らない。 |
| スキーマ・設定・公開 API | 変更はディレクトリの準備と起動エラーの文脈に閉じる。データ移行や追加の設定は不要。 |

### `/tmp` を使う同型の箇所

- `tempdir_in("/tmp")` で直接作成する本番箇所は、共通部品の `private_tmp.rs:47` と今回置き換える `cli/endpoint.rs:223`。同型の未移行の本番箇所は見つからなかった。
- `codex/transport.rs:586,672,788,820` には同じ作成形式が残る。いずれも `#[cfg(test)]` 配下で、ソケット・alias・意図的に不正な状態を用意する fixture。個々の試験が作る状態に関わるので、今回の移行対象から外す。`codex/transport.rs:411` の本番の `/tmp` 参照は Codex が作った alias の素性を検査するもので、ディレクトリを作らない。
- `crates/rrx/src/cli/daemon/tests.rs` と `crates/rrx/tests/` の `tempdir_in("/tmp")` は試験の fixture として移行対象外とする。
- `execution/pipeline/qualification.rs:427` の Q 用 TMPDIR は `config.work_root/t`、`runtime/pipeline/publication/branch_git.rs:46` の Git 用ディレクトリは呼び出し元の専用ルートに作る。いずれも確認済みの専用親を使い、固定の共有 `/tmp` に直接作る経路の移行としては扱わない。

### マスター設計書

[architecture.md §12 Implemented Rust foundation](master/architecture.md#12-implemented-rust-foundation) に、制御エンドポイント、Runtime IPC、Codex native IPC の Unix ソケットに共通するディレクトリの準備と片付けを記す。

## 検証計画

- `cli/endpoint.rs` に、実際の `ControlEndpoint::bind` を同期区間で呼ぶ Tokio テストを 1 件追加する。`symlink_metadata` で descriptor が指すソケットの親を読み、`mode() & 0o7777 == 0o700` を確認する。既定の umask では旧実装もこの確認に通りうる。
- 共通部品を通ることは、単体試験ビルドのラッパーが準備に成功したパスを記録するスレッドローカルの観測で確認する。`RuntimeOwner::open` を済ませてから、`await` を挟まず同期的な `bind` の間だけ RAII ガードで観測を有効にし、panic を含め `Drop` で解除する。記録がちょうど 1 件で、ディレクトリ名が `rrx-control-` で始まり、正規化したパスが descriptor のソケット親と一致することを確かめる。
- 子プロセスだけで umask を変える案は、既存の `control` ディレクトリを事前に作る段取りが増え、共通部品への配線はスレッドローカルの観測で直接確認できるため採用しない。
- `prepare_with` に、作成したパスのモードを `0o300` にしてから失敗する保護処理を渡し、`PrepareError::Protect` が返り、パスのメタデータ取得が `NotFound` になることを確認する。モード補正と非ディレクトリの拒否は既存の `protect_repairs_masked_mode_and_rejects_a_link` で確認する。
- 削除の試験は、所有者が `0o300` のディレクトリを一覧できないこと（`read_dir` が `PermissionDenied`）を前提として試験の中で確かめる。一覧できる環境（root など）では再帰削除でも消えて変異と区別できないため、前提が崩れたら黙って通さずに失敗させる。
- `bind` の試験は、公開した descriptor を読み戻し、それが指すパスが socket であることも確かめる。
- 回帰試験の成功を確認してから、準備失敗時の `discard` 呼び出しの削除、作成時の権限指定の削除、`bind` の直接作成への差し戻し、観測での二重記録をそれぞれ試し、対応する試験が失敗することを確かめる。作成時の権限指定の削除は umask が group / other のビットを落とすと区別できないので、変異を流したときの umask と UID を記録する。各変異を元に戻し、最終状態で回帰試験を通す。
- 制御の回帰は `cli::endpoint::tests`、`cli::daemon::tests`、統合テスト `daemon`・`runtime_cli`・`project_api` で、接続・descriptor 置換・拒否・起動停止・ルーティングを確認する。共通部品の既存利用は `runtime_ipc_directory_satisfies_publication_contract` と `native_ipc_directory_is_owner_only` で確認する。
