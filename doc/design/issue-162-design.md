# #162 設計：固定する Rust を 1.100.1 に上げる

要件は[要件書](../requirements/issue-162-requirements.md)を参照する。

## 変更

| ファイル | 変更 |
| --- | --- |
| `rust-toolchain.toml` | channel を `1.100.1` にする |
| `.github/workflows/ci.yml` | `dtolnay/rust-toolchain` を、1.100.1 を入れるコミット `be52e43a62bf64eb2a436df752ae83cd2f34e88b` に固定する。キャッシュの名前空間を `cargo-v2` に上げる |
| `scripts/local-ci.sh` | 検証コンテナのイメージを `rust:1.100.1` にする（4 か所）。コンテナ内の rustc・cargo・rustfmt・clippy の版を要約に記録する。macOS の手順でも `CARGO_INCREMENTAL=0` にする |
| `CLAUDE.md`・`README.md`・`doc/design/master/architecture.md` | 固定した版と、記録する版の記述を更新する |
| `crates/rrx/src/cli/daemon/tests.rs`・`crates/rrx/src/state/execution/pipeline/tests/b6/host/r5fix.rs` | 製品の実行ファイルを探す処理を 1 つの補助にまとめ、新旧 2 つの配置に対応させる |
| clippy の指摘があるファイル | 新しい lint に従う。動作は変えない |

`stable` ではなく正確な版を書く。`stable` は、コミットが同じでも実行する日によって lint と生成物が変わる。

## 最低版を変えない理由

`rust-version` は、固定した版とは別の約束である。新しい標準ライブラリの機能を使わないので、上げる必要が無い。resolver 3 は依存の選択に、clippy は提案する書き方の判定にこの値を使うので、上げると今回の変更と関係のない差分が出うる。resolver 3 は最低版に合う依存を優先するだけで、互換を保証しない。lint の修正で新しい機能が入りうるので、最終のコードと `Cargo.lock` を 1.91.1 で 1 回検査する（`cargo +1.91.1 check --locked --workspace --all-targets`）。型検査までで、コード生成とリンクは含まない。1.91.0 との差は不具合の修正だけで、使える機能は同じ。その後の変更では、1.91 での検査をローカル検証でも CI でも行わない。この限界はマスター設計書に書く。

## 影響範囲分析

- CI のキャッシュ：action の固定を変えるときは名前空間を上げる（#109 の契約）。`cargo-v2` にするので、主の鍵も `restore-keys` も古い版の `target/` を復元しない。最初の実行はキャッシュ無しになる。
- 成果物の置き場所：Cargo 1.100 は中間の成果物の置き場所を変えた。試験の実行ファイルは `target/<profile>/deps/` ではなく `target/<profile>/build/<package>/<hash>/out/` に置かれる。`current_exe()` の 2 つ上に `rrx` があるとみなす 2 か所（`cli::daemon::tests` と `b6_f5_daemon_minimal_environment`）は製品の実行ファイルを見つけられず、前者は後始末の中でも panic して試験のプロセスごと止まる。空の target からのビルドで再現した。`current_exe()` のほかの呼び出しは自分自身を起動するか、道具のリンク先にするだけで、置き場所に依存しない。補助は `deps/` と `build/<package>/<hash>/out/` の 2 つの配置からプロファイルのディレクトリを決め、その直下の `rrx` だけを使う。どちらでもない配置は失敗にする。上のディレクトリを探し続けると、別のビルドの `rrx` を起動しうるためである。
- 差分ビルド：1.100.1 で、直前のビルドの続きから `rrx` の試験をコンパイルしたときに、rustc が `Found unstable fingerprints for evaluate_obligation` で異常終了した（1 回。同じコミットを差分ビルド無しで検査すると合格した）。コンパイラの内部の照合が失敗して止まるもので、誤った成果物は出ない。CI と Linux のコンテナは差分ビルドを既に切っているので、macOS の全体実行も同じ設定にそろえる。普段のビルドで起きたときは `cargo clean -p rrx` で直る。
- Cargo 自身の lint：1.100 で入った。`-D warnings` は rustc と clippy にだけ効くので、ログで警告の有無を確かめる。
- Linux の検証のキャッシュ（`rururunx-local-ci-target`）：新旧の版の生成物が同じボリュームに並び、ディスクの使用量と最初の回の時間が増える。全体実行の前に空き容量を確かめる。製品の実行ファイルはビルドのたびに `target/<profile>/rrx` へ置き直される。Cargo の実行はロックで直列になる。ロックの前に動くのは、ボリュームのルートの権限だけを設定する補助コンテナである。
- 進行中のブランチ：それぞれの `rust-toolchain.toml` と `scripts/local-ci.sh` が一緒に 1.91.1 を指すので、main を取り込むまでも、手元の個別のビルドと試験は今までどおり動く。PR の CI は main との merge 結果を検査するので、この変更のマージ後は、コードを変える PR は、取り込んでいなくても新しい版の clippy で検査される。`main-contained` は最新の `origin/main` を含むことを求めるので、この変更のマージを fetch した後は、取り込むまで全体実行は合格しない。取り込んだ後は新しい版で全体を確かめ直す。1.91.1 のツールチェーンは、すべてのブランチが移るまで消さない。
- `Cargo.lock`：検証は `--locked` で行うので、変更が必要なら失敗として現れる。
- 製品の動作：標準ライブラリとコード生成の変化は、既存の全試験で確かめる。この製品はプロセスの起動、パイプ、FD の継承に強く依存するので、`rrx-spawn-hygiene`・`rrx-process-tracker` と `execution` の試験の結果を特に見る。

## 検証

`scripts/local-ci.sh` を macOS と Linux で全手順流し、結果を `doc/verification/issue-162.md` に書く。版の一致は、要約の macOS と Linux の版とイメージの digest で確かめる。`rustc --version` は、Cargo が別のコンパイラを使う設定（`RUSTC`・`CARGO_BUILD_RUSTC`・`RUSTC_WRAPPER` などの環境変数、Cargo の設定ファイルの `build.rustc`・`build.rustc-wrapper`・`build.rustc-workspace-wrapper`）を映さない。そこで macOS では、実行の前に rustup の override、`RUSTUP_TOOLCHAIN` とこれらの指定が無いことを見て、実行の後に、Cargo が実際に照会したコンパイラの記録（`target/.rustc_info.json`）が 1.100.1 だけであることを確かめる。出力先を変える指定（`CARGO_TARGET_DIR`・`CARGO_BUILD_TARGET_DIR`、設定ファイルの `build.target-dir`）があると別の場所に書かれるので、実行前にこれらも無いことを見る。記録が今回のものであることは、実行前にこのファイルを消し、実行後に作り直されていることで確かめる。この記録は最後に使われたコンパイラのものなので、実行前の確認を補う証拠として扱う。結果は検証の記録に書く。
