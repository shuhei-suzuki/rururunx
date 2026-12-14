# Issue #148 設計 — 制御エンドポイントの一時ディレクトリ

状態は設計レビュー前の草案。調査基準は `25f901d4`。対象と受け入れ条件は [要件書](../requirements/issue-148-requirements.md) に記す。

## 目的

制御用 Unix ソケットの親を Runtime IPC と Codex native IPC が使う `private_tmp::prepare` で用意する。umask で落ちた所有者の権限を bind 前に補正し、補正・確認に失敗した場合は空のうちに片付ける。

## 判断

1. `crates/rrx/src/cli/endpoint.rs` の `ControlEndpoint::bind` で、既存の公開ロックと残存 descriptor の検査を通過した後に `private_tmp::prepare("rrx-control-")` を呼ぶ。`prepare` は `/tmp` に `0700` を指定して作り、直後に `0700` へ補正してから、`symlink_metadata` で実ディレクトリ・実効 UID・正確なモードを確認する。補正・確認に失敗した場合は、一覧取得を必要としない `remove_dir` で空のディレクトリを削除する。削除に成功すれば `TempDir::keep` で二重削除を防ぐ。OS が削除を拒んだ場合は `TempDir` の `Drop` による片付けに委ね、元の保護エラーを返す。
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
| `codex/transport.rs:82` と `execution/owner.rs:305` | `private_tmp::prepare` の既存の本番呼び出し。prefix、エラー変換、IPC の検査と寿命を維持する。制御エンドポイントに増える処理は公開時の権限補正とメタデータ確認で、接続・要求ごとの処理には入らない。 |
| スキーマ・設定・公開 API | 変更はディレクトリの準備と起動エラーの文脈に閉じる。データ移行や追加の設定は不要。 |

### `/tmp` を使う同型の箇所

- `tempdir_in("/tmp")` で直接作成する本番箇所は、共通部品の `private_tmp.rs:47` と今回置き換える `cli/endpoint.rs:223`。同型の未移行の本番箇所は見つからなかった。
- `codex/transport.rs:586,672,788,820` には同じ作成形式が残る。いずれも `#[cfg(test)]` 配下で、ソケット・alias・意図的に不正な状態を用意する fixture。個々の試験が作る状態に関わるので、今回の移行対象から外す。`codex/transport.rs:411` の本番の `/tmp` 参照は Codex が作った alias の素性を検査するもので、ディレクトリを作らない。
- `execution/pipeline/qualification.rs:427` の Q 用 TMPDIR は `config.work_root/t`、`runtime/pipeline/publication/branch_git.rs:46` の Git 用ディレクトリは呼び出し元の専用ルートに作る。いずれも確認済みの専用親を使い、固定の共有 `/tmp` に直接作る経路の移行としては扱わない。

### マスター設計書

実装時に [architecture.md §12 Implemented Rust foundation](master/architecture.md#12-implemented-rust-foundation) の `rrx serve` の段落に、制御ソケットは共有部品で準備する `/tmp` の専用ディレクトリ（実効 UID 所有、`0700`）に置き、準備失敗時は空のうちに片付ける旨を追記する。

## 検証計画

- `cli/endpoint.rs` に、実際の `ControlEndpoint::bind` を同期区間で呼ぶ Tokio テストを 1 件追加する。`symlink_metadata` で descriptor が指すソケットの親を読み、`mode() & 0o7777 == 0o700` を確認する。既定の umask では旧実装もこの確認に通りうる。
- 共通部品を通ることは、`private_tmp::prepare` が保護に成功して返す直前のパスを記録する `#[cfg(test)]` の観測で確認する。観測は有効にしたテストのスレッド内に限定し、`RuntimeOwner::open` を済ませてから、`await` を挟まず `bind` の間だけ有効にする。記録したパスを正規化し、descriptor が指す親と一致することを確認する。これにより `RuntimeOwner` が用意した別の IPC ディレクトリで試験が通るのを防ぐ。
- 実装時は回帰試験の成功を確認してから、負の対照として `bind` の `prepare` 呼び出しだけを元の直接作成に戻す。通常の umask で bind とモード確認が成功しても、公開した親を `prepare` が記録しないため新しい試験が失敗する見込み。共通部品を使う実装に戻して再度成功を確認する。試験中の umask の変更や `/tmp` 全体の走査は不要。
- 補正と空ディレクトリ削除は `private_tmp` の既存試験 `protect_repairs_masked_mode_and_rejects_a_link` と `discard_removes_an_unlistable_empty_directory` を使う。制御の回帰は `cli::endpoint::tests`、`cli::daemon::tests`、統合テスト `daemon`・`runtime_cli`・`project_api` で、接続・descriptor 置換・拒否・起動停止・ルーティングを確認する。共通部品の既存利用は `runtime_ipc_directory_satisfies_publication_contract` と `native_ipc_directory_is_owner_only` で確認する。
