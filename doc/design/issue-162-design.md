# #162 設計：固定する Rust を 1.100.1 に上げる

要件は[要件書](../requirements/issue-162-requirements.md)を参照する。

## 変更

| ファイル | 変更 |
| --- | --- |
| `rust-toolchain.toml` | channel を `1.100.1` にする |
| `.github/workflows/ci.yml` | `dtolnay/rust-toolchain` を、1.100.1 を入れるコミット `be52e43a62bf64eb2a436df752ae83cd2f34e88b` に固定する |
| `scripts/local-ci.sh` | 検証コンテナのイメージを `rust:1.100.1` にする（4 か所） |
| `CLAUDE.md`・`README.md`・`doc/design/master/architecture.md` | 固定した版の記述を更新する |

`stable` ではなく正確な版を書く。`stable` は、コミットが同じでも実行する日によって lint と生成物が変わる。

## 最低版を変えない理由

`rust-version` は、固定した版とは別の約束である。新しい標準ライブラリの機能を使わないので、上げる必要が無い。resolver 3 は依存の選択に、clippy は提案する書き方の判定にこの値を使うので、上げると今回の変更と関係のない差分が出うる。1.91 でのビルドは、この変更の後はローカル検証でも CI でも確かめない。

## 影響範囲分析

- CI のキャッシュ：主の鍵は `rust-toolchain.toml` のハッシュを含むので切り替わる。`restore-keys` は古い版の `target/` を復元しうるが、Cargo は rustc の版を fingerprint に含めるので再利用しない。
- Linux の検証のキャッシュ（`rururunx-local-ci-target`）：新旧の版の生成物が同じボリュームに並び、ディスクの使用量が増える。ロックで直列になるので、版の違う worktree の検証が同時に触ることは無い。
- 進行中のブランチ：それぞれの `rust-toolchain.toml` と `scripts/local-ci.sh` が一緒に 1.91.1 を指すので、main を取り込むまでは今までどおり動く。取り込んだ後は新しい版で全体を確かめ直す。1.91.1 のツールチェーンは、すべてのブランチが移るまで消さない。
- `Cargo.lock`：検証は `--locked` で行うので、変更が必要なら失敗として現れる。
- 製品の動作：標準ライブラリとコード生成の変化は、既存の全試験で確かめる。

## 検証

`scripts/local-ci.sh` を macOS と Linux で全手順流し、結果を `doc/verification/issue-162.md` に書く。版の一致は、要約の rustc・cargo の版とイメージの digest で確かめる。
