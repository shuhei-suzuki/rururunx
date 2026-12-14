# #131 local-ci でトークンを最初に外す

## 決定

`scripts/local-ci.sh` は、`set -o pipefail` の直後で 4 つの GitHub トークンの変数（`GITHUB_TOKEN`・`GH_TOKEN`・`GH_ENTERPRISE_TOKEN`・`GITHUB_ENTERPRISE_TOKEN`）を `unset` する。`unset` は bash の組み込みなので、PATH から探す `env` を使わない。これより後に起動するホストのコマンドは、どれもこの 4 つを受け継がない。

外す前は、Cargo の呼び出し（`metadata` の `rustc`・`cargo` と `host_cargo`）だけを `env -u` で包んでいた。最初の `git rev-parse` と `git status`、`git archive`、`docker` は、トークンを受け継いでいた。`env` は PATH から探していたので、PATH の先頭に置かれた別の `env` が代わりに動きうる。冒頭の `unset` で全てのコマンドが外れるので、`env -u` の包みは消した。

## 却下した案

- 呼び出しごとに `/usr/bin/env -u` で包む：Git と Docker の呼び出しも包む必要があり、包み忘れがそのまま漏れになる。冒頭の 1 か所で外す方が、漏れる経路が無い。

## 影響範囲分析

- **変更対象**：`scripts/local-ci.sh` の冒頭（`unset` の追加）、`metadata` の `rustc --version`・`cargo --version`、`host_cargo`。
- **影響を受ける箇所**：ホストで動く全てのコマンド（`git`・`date`・`uname`・`rustc`・`cargo`・`docker`・`mktemp`・`tee`）が、4 つの変数を受け継がなくなる。Linux のコンテナは `--env` で渡すものだけを受け取るので、変わらない。
- **影響種別**：セキュリティ（トークンの露出の範囲が狭まる）。互換性：local-ci の出力・判定・終了コードは変わらない。
- **未影響の根拠**：local-ci.sh を読み込む試験・スクリプトは無い（`grep -rl local-ci` は文書だけ）。CI の `.github/workflows/ci.yml` は local-ci.sh を呼ばない。
- **マスター設計書**：`doc/design/master/architecture.md` の local-ci の段落を、冒頭で外す記述に直した。

## 試験

- 偽の `git` を PATH の先頭に置き、受け継いだ 4 つの変数を記録させる。直した版では 4 つとも未設定、対照の変数（4 つ以外）は残る。直す前の版では 4 つとも値が見える（負の対照）。
- `shellcheck` が警告を出さない。
- 全体は `scripts/local-ci.sh` の全件で確かめる（記録は `doc/verification/issue-131.md`）。
