# Issue #177 書き込みの分類がちょうど 1 つであることの検査の設計

要件：`doc/requirements/issue-177-requirements.md`。

## 1. 変更

走査の試験 `t_a_work_walk_decides_size_tests_only_against_caps` は、7 つの書き込みの一覧をつないで集合 `written` を作り、流れの分類の集合 `flowing` と等しいことを確かめている。試験の先頭で、つないだ列 `classes` の各命令が何回現れるかを数え、2 回以上現れる命令があれば、その名前を示して落とす。後の `written` は同じ `classes` から作る。

```rust
let classes = [
    NO_WRITES, OVER_P1, OVER_P2, OVER_P3, REWRITE_P1, REWRITE_P3, WRITES_OWN,
]
.concat();
let twice: BTreeSet<&str> = classes
    .iter()
    .copied()
    .filter(|opcode| classes.iter().filter(|c| *c == opcode).count() > 1)
    .collect();
assert!(twice.is_empty(), "on more than one write list: {twice:?}");
```

検査を試験の先頭に置くのは、重なった命令が、その命令の書き込みを確かめる合成の検査（たとえば «その場の書き換えは値の印だけを残す»）を先に落とすことがあるからである。一覧の誤りを、それが壊す規則より先に名前で示す。

1 つの一覧の中で 2 回現れる命令も同じ検査で落ちる。それは書き方の誤りで、害は無いが、落ちてよい。

検査を `writes` 自身（実行のたび）ではなく試験に置くのは、一覧が定数で、一度確かめれば十分だからである。

## 2. 試験の方針

- 今の一覧で、T-A-WORK の 5 つの試験が通る。
- 変異（`.rrx/i177/mutate.py`、`cockpit.rs` を 1 つずつ書き換えて 2 つの T-A-WORK の試験を流し、元に戻す）：

| 変異 | 期待 |
| --- | --- |
| `cast_also_over_p1`：`Cast` を `OVER_P1` にも足す | 走査の試験が `on more than one write list: ["Cast"]` で落ちる |
| `copy_also_no_writes`：`Copy` を `NO_WRITES` にも足す | 走査の試験が `on more than one write list: ["Copy"]` で落ちる |
| `cast_also_over_p1_unchecked`：上と同じで、検査を外す | 対照。ほかの検査が捕まえるかを記録する |
| `copy_also_no_writes_unchecked`：上と同じで、検査を外す | 対照。同上 |

- 全件確認（`scripts/local-ci.sh`）。

## 3. 影響範囲分析

1. 変更対象：`crates/rrx/src/state/runtime/cockpit.rs` の試験モジュールの、走査の試験の中の 1 か所（一覧をつなぐ処理）。シンボル・API・DB スキーマ・共通モジュール・環境変数・定数・閾値は変えない。
2. 影響を受ける箇所：7 つの一覧を読むのは `writes`（cockpit.rs の `fn writes`）と走査の試験だけである（`grep -n -E 'NO_WRITES|WRITES_OWN|OVER_P|REWRITE_P'`）。`writes` は変えない。
3. 影響種別：機能（試験の検査が 1 つ増える）。性能・セキュリティ・互換性への影響は無い。
4. 対応方針：今の一覧に重なりは無いので、ほかの変更は要らない。
5. 未影響の根拠：製品のコードは変えない。走査の試験のほかの検査と、bytecode の試験は、一覧の中身を変えないので同じ結果になる。

マスター設計書は変えない（試験だけの変更）。
