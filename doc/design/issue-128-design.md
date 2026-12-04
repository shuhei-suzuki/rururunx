# Issue #128 Linux 検証時のコンパイルメモリ削減

## 目的

共有 Docker VM のメモリ使用量を抑え、`rrx` のライブラリテストをコンパイルする `rustc` がメモリ不足で強制終了する問題を解消する。

## 判断

- `scripts/local-ci.sh` の Linux 検証コンテナに `CARGO_PROFILE_DEV_DEBUG=line-tables-only` を渡す。test プロファイルは dev の設定を継承し、テストのバックトレースにソースファイル名と行番号が残る。
- 同じコンテナに `CARGO_BUILD_JOBS=2` を渡し、Cargo の並列ビルドジョブ数を 2 に制限する。

## 採用しなかった案

- VM のメモリを増やすと、開発者が日常的に使う VM の構成変更が必要になる。
- 他のコンテナの停止に頼ると、常駐コンテナを止められる状況でしか検証できない。
- デバッグ情報を完全に無効にすると、テストのバックトレースでソース行番号を失う。

## 影響範囲分析

- 2 つの設定を読むのは Linux 検証コンテナ内の Cargo で、Cargo によるコンパイルを行う `linux-clippy` と `linux-test` に作用する。`linux-fmt` はコンパイルを行わない。
- macOS の検証とリリースビルド、GitHub Actions、キャッシュ準備用の補助コンテナは適用範囲外。
- Cargo は `CARGO_TARGET_DIR` の既存キャッシュボリューム内で、変更後のプロファイルを別のフィンガープリントで管理する。初回は該当する成果物を再ビルドする。

## 検証計画

オーケストレーターが cockpit 統合ブランチの clean な HEAD で `bash scripts/local-ci.sh` を全手順実行し、`linux-test` が強制終了せず PASS になることと他の手順の結果を確認して記録する。
