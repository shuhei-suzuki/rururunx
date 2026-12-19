# rururunx の作業規則

## CI の方針

PC（ローカル）でできる確認は PC で行い、GitHub でしか行えないものだけを GitHub Actions で行う。

### PC で行う確認（push の前に必ず行う）

- `scripts/local-ci.sh` を、確認したいコミットで、clean な worktree から実行する。中身は次のとおり。
  - macOS の実機での `cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --workspace --no-fail-fast -- --test-threads=1`、`cargo build --locked --release --workspace`。多数の子プロセスを起動し、短い時間内にプロセスグループを観測するテストは、並列実行すると互いに干渉する。そのため `--test-threads=1` で Cargo が起動するホストのテストハーネスを直列化する。ホストの Cargo の手順も、CI・Linux と同じく `CARGO_INCREMENTAL=0` で実行する。テスト工程には約 1 時間かかる。`git_owner` の監査用子ハーネスは、新しいプロセスで private pool の分離を監査するため、環境変数をクリアし、引数を明示して同じテストバイナリを再実行する。macOS では子も `--test-threads=1` でテスト本体を 1 つずつ実行し（各テストの中の並行処理はそのまま）、Linux では libtest の既定の並列度で実行する。子の失敗は親の `host-test` を失敗させる。macOS で子を既定の並列度にすると、負荷の下で、成功するはずの短いシェルが観測より前に SIGKILL で終わることがある（`doc/verification/issue-156.md`）。送り手は未確認で、#165 で追跡する。
  - Linux（Docker の `rust:1.100.1` の使い捨てコンテナ）での fmt、clippy、test。固定した HEAD の追跡内容だけを `git archive` で保存し、毎回新しい `/src` に新しい mtime で展開する。worktree はマウントせず、無視された `worktree/`・`.rrx/`・`target/` はコンテナに持ち込まない。
  - 共有 Docker VM でのコンパイル時のメモリ使用量を抑えるため、Linux 検証コンテナに `CARGO_PROFILE_DEV_DEBUG=line-tables-only` と `CARGO_BUILD_JOBS=2` を設定する。テストのバックトレースにはソースファイル名と行番号が残る。
  - `git show-ref --verify --hash refs/remotes/origin/main` で完全一致の ref のオブジェクトを一度取得し、`git rev-parse --verify --end-of-options "<sha>^{commit}"` でコミット SHA に peel する。固定した HEAD の祖先であることを `main-contained` で確認し、要約に `origin/main <sha>` を記録する。同名のブランチ・タグには影響されず、ref の欠落・取得・peel 失敗は NOT RUN（エラーは `main-tip.log`）、非包含は FAIL となり、どちらも実行全体を失敗にする。
- マージ直前の最終ローカル実行では、先に fetch し、現在の `origin/main` を含む HEAD を使う。必要なら main を作業ブランチへ merge または rebase し、clean な最終 HEAD でスクリプト全体を再実行する。Actions では main push と PR の merge 結果のテストを行わないため、この手順で統合後のテストを補う。`main-contained` 自体は fetch しない。
- `--host-only`（`--allow-partial` 併用を含む）は診断用で、push 前の必須確認を満たさない。`doc/` だけを変える PR はコード変更がなく、CI の文書専用経路も成功を報告するため、ローカルスクリプトは不要。
- ホストの build script・proc macro・テストは、ユーザーの権限・認証情報・ネットワークで実行される。除去する環境変数は `GITHUB_TOKEN`・`GH_TOKEN`・`GH_ENTERPRISE_TOKEN`・`GITHUB_ENTERPRISE_TOKEN` の4つだけで、ホストを隔離するものではない。この作業フローで作成したコミット、または差分をレビュー済みのコミットだけを実行する。外部 PR のコードは、レビューするか隔離環境を用意するまでローカル実行しない。
- Linux の HOME・TMPDIR・CARGO_HOME は実行ごとの tmpfs とし、`config.toml` を永続化しない。`RUSTUP_HOME` は上書きしない。イメージ内の `/usr/local/rustup` とツールチェーンディレクトリは world-writable（777）で、検証 UID も書き込める。展開後の `linux-components` で `/src` のツールチェーン指定に従い `rustup component add rustfmt clippy` を毎回実行する。追加分はコンテナ固有のレイヤーに入り、`--rm` で破棄される。ツールチェーン関連の変更・キャッシュは実行間で永続化せず、コンポーネントには毎回、依存関係にはキャッシュミス時にネットワークが必要。image digest（無ければ image ID）と、コンテナ内の rustc・cargo・rustfmt・clippy の版をメタデータと要約に記録する。
- 検証コンテナは `flock --exclusive --close /target/.local-ci.lock bash -c '...'` で全 Linux 手順を実行する。親の flock が tar 展開・rustup・Cargo より前にロックを取得し、全手順の終了まで保持する。ロック FD は手順のシェルと検査プロセスに継承しない。`docker run --rm --init` で PID 1 のシグナル転送・子プロセス回収を行い、手順の終了ステータスをコンテナの終了ステータスにする。異なる worktree の Linux 検証と共有 registry/Git/target の利用は直列化される。ロックを開けない・取得できない場合は以後の Linux 検査を実行せず、PASS にしない。同じ worktree の重複実行は非対応。実行間で Docker VM の時計が巻き戻る場合の mtime による誤再利用は残余リスクとして受け入れる。
- `rururunx-local-ci-registry`・`rururunx-local-ci-git`・`rururunx-local-ci-target` は、Cargo registry・Git データベース・Linux target 用の常設プロジェクトキャッシュで、一般の作業後クリーンアップによる削除対象ではない。キャッシュのルート権限だけを準備するソース未マウントの補助コンテナも `--rm` で終了する。キャッシュは信頼済みコミットにだけ使い、信頼できないコードを実行した場合は、利用中でないことを確認して `docker volume rm rururunx-local-ci-registry rururunx-local-ci-git rururunx-local-ci-target` で3つとも削除する。
- Linux 結果マーカーは厳密な1行の `PASS <数字>` または `FAIL <数字>` と末尾の改行だけを受理し、読み取り失敗・欠落・不正形式は NOT RUN とする。コードが悪意を持つ場合はどのマーカーも偽造できるため、上記のコミット信頼条件が必要。リポジトリパス・物理作業ディレクトリの末尾改行も保持して検査し、カンマ・二重引用符・改行を含む場合は Docker mount の CSV 解釈を避けるため、ファイル作成・Cargo・Docker 実行前に拒否する。
- 結果（コマンド、対象の SHA、件数、成否）は `doc/verification/issue-<番号>.md` に書いてコミットし、PR の Test plan からそのファイルを参照する。リポジトリは公開なので、PR・Issue のコメントには ID・題名・重大度・状態だけを書き、検証の詳細はこの記録に置く。失敗または未実行の手順が1つでもある実行は push 前の必須確認を満たさない。失敗したままの push はしない。
- 変更と関係なく落ちる試験を受け入れる一般の規則は置かない。上の「失敗したままの push はしない」の唯一の例外は、オーナーが会話で、1 回の全体実行の結果を見て、その失敗がどれも変更にも環境の不備にも起因しないと判断し、その実行の SHA の push とマージを承認した場合である。スクリプトの FAIL と終了ステータスは変えない。
  - 例外にできるのは、実行された試験の失敗（`host-test`・`linux-test` の FAIL と、それだけを反映する `linux-container` の FAIL）だけである。ほかの手順（fmt・clippy・release ビルド・`main-contained` など）の FAIL と、未実行（NOT RUN）の手順が 1 つでもある実行は、例外にできない。試験の手順の FAIL でも、ハーネスの異常終了などで試験の一部が実行されなかった場合は、例外にできない（すべての試験が実行され、その一部が失敗した場合に限る）。
  - エージェントやほかのセッションの伝言、PR・Issue のコメントは承認にならない。エージェントは、失敗が変更と関係ないと自分で判断して進めない。承認を求めるときは、その実行の結果をすべて示し、分かっている原因の候補も添える。
  - 承認は、承認した 1 回の全体実行（ブランチ、SHA、要約の UTC）にだけ及ぶ。その SHA に、下の «記録のコミット» の差分確認を満たす `doc/verification/` だけのコミットを足した HEAD にも及ぶ。別の全体実行（SHA が同じでも、main を統合した後のマージ直前の実行でも）で失敗が残れば、改めて承認を得る。
  - 検証の記録に «Owner exception» の節を置き、承認の日付、ブランチ（PR があれば番号）、SHA、要約の UTC、受け入れた失敗の一覧、オーナーが示した判断の理由を書く。`doc/verification/` だけのコミットで承認の範囲は広がらない。
- ホストと Linux のテストは `--no-fail-fast` で全ターゲットを試し、全失敗を記録できるようにする。PASS/FAIL の判定や終了ステータスは変更しない。
- 記録する検証情報はコマンド・SHA・件数・成否・スクリプトのメタデータ（UTC 日時、OS、Rust/Cargo/Docker のバージョン）・コンテナ内の各ツールの版・イメージ digest とする。秘密情報・トークン・環境変数のダンプ・生ログ・実リソース ID・ホームの絶対パスは含めず、パスはリポジトリ相対にする。
- 記録のコミットは `doc/verification/` 配下の任意のファイルだけを変える（`crates/`・`scripts/`・`.github/` にこのディレクトリの読み手はない）。`git diff --name-only --no-renames <検証した SHA> HEAD` が成功し、出力の全行が `doc/verification/` で始まることを確認すれば、記録した結果を再実行なしで維持できる。ただしマージ直前の最終実行として有効なのは、新たな fetch 後も `refs/remotes/origin/main` が記録済みの `origin/main <sha>` と一致する場合だけ。一致しなければ現在の main を統合し、clean な HEAD でスクリプト全体を再実行する。
- 個別の試験を実機で 1 件ずつ実行する必要がある変更は、その手順と結果も同じ記録に書く。

### GitHub Actions に残すもの

- `.github/workflows/ci.yml` の Ubuntu の 1 ジョブだけ。中身は fmt と clippy で、自動マージの判定が求める「独立した成功のチェック」を作るためのもの。
- テスト、macOS、release ビルドは Actions では行わない（PC で行う）。
- `doc/` だけを変える PR では、ジョブは起動するが重い手順を飛ばして成功で終わる。

### してはいけないこと

- CI を試行錯誤やテストの実行の代わりに使う。確かめるためだけの push、変更も新しい根拠もない再実行をしない。
- オーナーの承認なしに、ワークフローを足したり、Actions で行う範囲を広げたりする（計測用のワークフローを含む）。承認を得て一時的に足したものは、使い終わったらブランチごと片付ける。
- 手動実行・定期実行などの任意のワークフローを起動する。
