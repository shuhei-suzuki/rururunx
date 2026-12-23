# Issue #177 命令ごとの分類がちょうど 1 つであることの検査の設計

要件：`doc/requirements/issue-177-requirements.md`。

## 1. 変更

### 1.1 ちょうど 1 つの検査

走査の試験 `t_a_work_walk_decides_size_tests_only_against_caps` の先頭で、書き込みの 7 つの一覧をつないだ列 `classes` と、流れの 5 つの一覧をつないだ列 `flows_lists` のそれぞれで、各命令が何回現れるかを数える。2 回以上現れる命令があれば、その名前を示して落とす。

```rust
fn twice(all: &[&'static str]) -> BTreeSet<&'static str> {
    all.iter()
        .copied()
        .filter(|opcode| all.iter().filter(|other| *other == opcode).count() > 1)
        .collect()
}
let classes = [NO_WRITES, OVER_P1, OVER_P2, OVER_P3, REWRITE_P1, REWRITE_P3, WRITES_OWN].concat();
assert!(twice(&classes).is_empty(), "on more than one write list: {..:?}");
let flows_lists = [NEXT_ONLY, &COMPARE_JUMPS[..], &TEST_JUMPS[..], OTHER_JUMPS, SPECIAL_FLOW].concat();
assert!(twice(&flows_lists).is_empty(), "on more than one flow list: {..:?}");
```

数えるのは、集合にする前の列なので、1 つの一覧の中で 2 回現れる命令も落ちる。失敗の文面は `on more than one write list: {"Cast"}` の形になる（`BTreeSet` の表示）。

検査を試験の先頭に置くのは、重なった命令が、その命令の書き込みを確かめる合成の検査（たとえば «その場の書き換えは値の印だけを残す»）を先に落とすことがあるからである。一覧の誤りを、それが壊す規則より先に名前で示す。

後の «書き込みの集合 = 流れの集合» の検査は、同じ `classes` と `flows_lists` から集合を作る。今までの «次へ進むだけの命令は飛ばない» の検査は、流れの一覧のちょうど 1 つの検査に含まれるので外す。

試験の `classes` と、`writes` の中の一覧の並び（`lists` と `NO_WRITES`、腕の `WRITES_OWN`）は、別々に書いてある。一覧を新しく足すときは両方に足す。新しい一覧を `writes` だけに足し、そこにしか載らない命令は «書き込みの集合 = 流れの集合» で落ちる。ほかの一覧にも載る命令を新しい一覧に足したときの重なりは、`classes` に足すまで見えない（残る限界）。

### 1.2 腕を一覧に結びつける

- `writes`：`WRITES_OWN.contains(&opcode)` のときだけ専用の腕の `match` に入る。腕の無い命令は `None`（知らない命令）を返す。それ以外の命令は、今までどおり一覧の書き込みを足し合わせる。
- `successors`：`SPECIAL_FLOW.contains(&opcode)` のときだけ専用の腕の `match` に入る。腕の無い命令は `unreachable!` で panic する（試験の中なので、試験が落ちる。辿る先を減らして見逃す側に倒すことはしない）。それ以外は、飛びの一覧なら `decide` で枝を選び、ほかは次の番地へ進む。
- 走査の試験は、書き込みの一覧のすべての命令で `writes` が `Some` を返すこと（今まで）と、`SPECIAL_FLOW` のすべての命令で `successors` が panic しないことを確かめる。

## 2. 試験の方針

- 今の一覧で、T-A-WORK の 5 つの試験が通る。
- 変異は、作業用の台本で `cockpit.rs` を 1 つずつ書き換えて、2 つの T-A-WORK の試験を流し、元に戻す。台本は repo に置かない（無視される作業用の場所）。どの一覧にどの名前を足したか、どの検査を外したかは、記録の表だけで再現できるように書く。

| 変異 | 期待 |
| --- | --- |
| `cast_also_over_p1`：`Cast` を `OVER_P1` にも足す | `on more than one write list: {"Cast"}` で落ちる |
| `copy_also_no_writes`：`Copy` を `NO_WRITES` にも足す | `on more than one write list: {"Copy"}` で落ちる |
| `cast_twice_in_rewrite_p1`：`REWRITE_P1` に `Cast` を 2 回書く | `on more than one write list: {"Cast"}` で落ちる |
| `ifnot_also_compare`：`IfNot` を `COMPARE_JUMPS` にも足す（`decide` が比較の規則で判断する組） | `on more than one flow list: {"IfNot"}` で落ちる |
| `copy_moved_to_no_writes`：`Copy` を `WRITES_OWN` から `NO_WRITES` へ移す | 腕が使われず、`Copy` の範囲の合成の検査で落ちる（要件の対象外の例が、今は捕まることの確認） |
| `copy_moved_to_over_p2`：`Copy` を `WRITES_OWN` から `OVER_P2` へ移す | 腕が使われず、`Copy` の範囲の合成の検査で落ちる |
| `return_moved_to_next_only`：`Return` を `SPECIAL_FLOW` から `NEXT_ONLY` へ移す | 腕が使われず、`Return` の戻り先の合成の検査で落ちる |
| `noop_to_writes_own`：`Noop` を `NO_WRITES` から `WRITES_OWN` へ移す | `writes` が `None` を返し、落ちる |
| `noop_to_special_flow`：`Noop` を `NEXT_ONLY` から `SPECIAL_FLOW` へ移す | `successors` が panic し、落ちる |
| 対照（重なり 4 つ）：同じ変異で、ちょうど 1 つの検査を外す | ほかの検査が捕まえるかを記録する |
| 対照（腕の移動 2 つ）：同じ変異で、腕をその名前に効かせる | 生き残れば、結びつきが要る根拠になる |

- 全件確認（`scripts/local-ci.sh`）。

## 3. 影響範囲分析

1. 変更対象：`crates/rrx/src/state/runtime/cockpit.rs` の試験モジュールの `writes`・`successors` と、走査の試験の分類の検査。一覧の定義のコメント。シンボル・API・DB スキーマ・共通モジュール・環境変数・定数・閾値は変えない。一覧の中身も変えない。
2. 影響を受ける箇所：
   - 一覧を読むのは `flows`・`writes`・`decide`・`successors` と、走査の試験の分類の検査・合成の検査（`grep -n -E 'NO_WRITES|WRITES_OWN|OVER_P|REWRITE_P|NEXT_ONLY|SPECIAL_FLOW|COMPARE_JUMPS|TEST_JUMPS|OTHER_JUMPS'`）。`flows`・`decide` は変えない。
   - `writes`・`successors` を呼ぶのは `step`・`walk` と合成の検査だけで、今の一覧と腕では返す値が変わらない（腕はどれも `WRITES_OWN`・`SPECIAL_FLOW` の命令のもの）。
   - `include_str!("cockpit.rs")` でこのファイルを読む試験が 4 か所ある。3 か所は `#[cfg(test)]` より前の製品のコードだけを読み、1 か所は製品の SQL の文字列 `ORDER BY seq DESC, attempt DESC LIMIT 1` があることだけを見る。試験モジュールの変更はどれにも影響しない。
3. 影響種別：機能（試験の検査が増え、腕が一覧に結びつく）。性能・セキュリティ・互換性への影響は無い。
4. 対応方針：今の一覧に重なりは無く、腕の無い命令も無いので、ほかの変更は要らない。
5. 未影響の根拠：製品のコードは変えない。bytecode の試験は、一覧の中身と、腕が返す値が変わらないので同じ結果になる。

マスター設計書は変えない（試験だけの変更）。
