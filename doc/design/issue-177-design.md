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
let twice_written = twice(&classes);
assert!(twice_written.is_empty(), "on more than one write list: {twice_written:?}");
let flows_lists = [NEXT_ONLY, &COMPARE_JUMPS[..], &TEST_JUMPS[..], OTHER_JUMPS, SPECIAL_FLOW].concat();
let twice_flowing = twice(&flows_lists);
assert!(twice_flowing.is_empty(), "on more than one flow list: {twice_flowing:?}");
```

数えるのは、集合にする前の列なので、1 つの一覧の中で 2 回現れる命令も落ちる。失敗の文面は `on more than one write list: {"Cast"}` の形になる（`BTreeSet` の表示）。

検査を試験の先頭に置くのは、重なった命令が、その命令の書き込みを確かめる合成の検査（たとえば «その場の書き換えは値の印だけを残す»）を先に落とすことがあるからである。一覧の誤りを、それが壊す規則より先に名前で示す。

後の «書き込みの集合 = 流れの集合» の検査は、同じ `classes` と `flows_lists` から集合を作る。今までの «次へ進むだけの命令は飛ばない» の検査は、流れの一覧のちょうど 1 つの検査に含まれるので外す。

試験の `classes` と、`writes` の中の一覧の並び（`lists` と `NO_WRITES`、腕の `WRITES_OWN`）は、別々に書いてある。一覧を新しく足すときは両方に足す。新しい一覧を `writes` だけに足すと、その一覧にしか載らない命令は、流れの一覧に載っていれば «書き込みの集合 = 流れの集合» で落ちる。流れの一覧にも載っていなければ `flows` がその命令を知らないので、`writes` は `None` を返し、走査はそれを知らない命令として扱う。ほかの書き込みの一覧にも載る命令を新しい一覧に足したときの重なりは、`classes` に足すまで見えない（残る限界）。

### 1.2 名前で選ぶ規則を一覧に結びつける

命令の名前で選ぶ規則は、どれもその規則の一覧の命令だけに当てる。ただし `step` の `Function`・`PureFunc` と `Variable` の腕は除く（下の `step` の項、#179）。

- `writes`：`WRITES_OWN.contains(&opcode)` のときだけ専用の腕の `match` に入る。腕の無い命令は `None`（知らない命令）を返す。それ以外の命令は、今までどおり一覧の書き込みを足し合わせる。
- `step`：`Copy`・`SCopy`・`IntCopy` の印の写しと、`Null` の null の印は、`WRITES_OWN` の命令だけに当てる（`writes` の腕と組になる）。`Function`・`PureFunc`（`octet_length` の大きさの印を P3 に置く）と `Variable`（上限の印を P2 に置く）の腕も名前で選んでいて、印を置くレジスタは `OVER_P3`・`OVER_P2` が消すレジスタと組になっている。この Issue ではこの 2 つを一覧に結びつけない（残る限界。#179 で扱う）。大きさ・上限の印は `decide` が枝を選ぶ材料なので、結びつけないと、命令をほかの一覧へ移したときに見逃す側に倒れうる。
- `successors`：`SPECIAL_FLOW.contains(&opcode)` のときだけ専用の腕の `match` に入る。腕の無い命令は `unreachable!` で panic する。それ以外は、飛びの一覧なら `decide` で枝を選び、ほかは次の番地へ進む。
- `decide`：`COMPARE_JUMPS` の規則を命令ごとの表（大きさが P3 のとき飛ぶか、P1 のとき飛ぶか）にし、`TEST_JUMPS` の規則にも `NotNull` を名前で書く。どちらも、表に無い命令は `unreachable!` で panic する。表は一覧の分岐の頭で引くので、NULL の早い判断より前に決まる。

`unreachable!` は試験モジュールの中だけにあり、発火の条件は定数の一覧の誤りだけである（入力のバイトコードでは決まらない）。走査の試験は、`SPECIAL_FLOW` のすべての命令で `successors` を、`COMPARE_JUMPS`・`TEST_JUMPS` のすべての命令で `decide` を呼ぶので、誤りがあればそこで落ちる。辿る先を黙って減らしたり、ほかの命令の規則を当てたりして、見逃す側に倒すことはしない。

走査の試験は、書き込みの一覧のすべての命令で `writes` が `Some` を返すことも今までどおり確かめる。

名前の腕から一覧への向き（腕の名前が一覧にあること）は確かめない。命令を `WRITES_OWN`・`SPECIAL_FLOW` から外すと、腕は使われず、移した先の一覧の規則になる。捕まるのは、その命令の合成の検査があるときだけである（残る限界）。

## 2. 試験の方針

- 今の一覧で、T-A-WORK の 5 つの試験が通る。
- 変異は、作業用の台本で `cockpit.rs` を 1 つずつ書き換えて、2 つの T-A-WORK の試験を流し、元に戻す。台本は repo に置かない（無視される作業用の場所）。どの一覧にどの名前を足したか、どの検査を外したかは、記録の表だけで再現できるように書く。

| 変異 | 期待 |
| --- | --- |
| `cast_also_over_p1`：`Cast` を `OVER_P1` にも足す | `on more than one write list: {"Cast"}` で落ちる |
| `copy_also_no_writes`：`Copy` を `NO_WRITES` にも足す | `on more than one write list: {"Copy"}` で落ちる |
| `cast_twice_in_rewrite_p1`：`REWRITE_P1` に `Cast` を 2 回書く | `on more than one write list: {"Cast"}` で落ちる |
| `ifnot_also_compare`：`IfNot` を `COMPARE_JUMPS` にも足す（1.2 の名前の表が無ければ `decide` が比較の既定の判断を当てる組） | `on more than one flow list: {"IfNot"}` で落ちる |
| `copy_moved_to_over_p2`：`Copy` を `WRITES_OWN` から `OVER_P2` へ移す | 腕が使われず、`Copy` の範囲の合成の検査で落ちる |
| `copy_moved_to_no_writes`：`Copy` を `WRITES_OWN` から `NO_WRITES` へ移す | 腕が使われず、`Copy` の範囲の合成の検査で落ちる |
| `return_moved_to_next_only`：`Return` を `SPECIAL_FLOW` から `NEXT_ONLY` へ移す | 腕が使われず、`Return` の戻り先の合成の検査で落ちる |
| `noop_to_writes_own`：`Noop` を `NO_WRITES` から `WRITES_OWN` へ移す | `writes` が `None` を返し、落ちる |
| `noop_to_special_flow`：`Noop` を `NEXT_ONLY` から `SPECIAL_FLOW` へ移す | `successors` が panic し、落ちる |
| `filter_to_test_jumps`：`Filter` を `OTHER_JUMPS` から `TEST_JUMPS` へ移す | `decide` が panic し、落ちる |
| `filter_to_compare_jumps`：`Filter` を `OTHER_JUMPS` から `COMPARE_JUMPS` へ移す | `decide` が panic し、落ちる（走査の試験の `decide` の呼び出しが `COMPARE_JUMPS` も回ることの確認） |
| `scopy_moved_to_over_p2`：`SCopy` を `WRITES_OWN` から `OVER_P2` へ移す（`writes` の書き込みは腕と同じ P2 だけ） | `step` が印を写さず、`SCopy` の合成の検査で落ちる |
| `null_moved_to_over_p2`：`Null` を `WRITES_OWN` から `OVER_P2` へ移す（P3 = 0 では `writes` の書き込みは腕と同じ P2 だけ） | `step` が null の印を置かず、`Null P3 = 0` の合成の検査で落ちる |
| 対照（重なり 4 つ）：同じ 4 つの変異で、ちょうど 1 つの検査を外す | ほかの検査が捕まえるかを記録する（`ifnot_also_compare` は、1.2 の名前の表で `decide` が panic する見込み） |
| 対照（腕の移動 3 つ）：`copy_moved_to_over_p2`・`copy_moved_to_no_writes` で `writes`・`step` の `Copy` の結びつきを外し、`return_moved_to_next_only` で `successors` の `Return` の結びつきを外す | 生き残れば、結びつきが要る根拠になる |
| 対照（`step` だけ 2 つ）：`scopy_moved_to_over_p2` で `step` の写しの結びつきだけを外し、`null_moved_to_over_p2` で `step` の null の結びつきだけを外す | `SCopy` は生き残れば、`step` の結びつきが要る根拠になる。`Null` は `writes` の範囲のずれで `Null P3 = 7` の検査で落ちる見込みで、そうなれば `step` の null の結びつきは、この変異では区別できない（記録の限界） |
| 対照（`Filter` の移動 2 つ）：`decide` の表に無い命令を前の既定の判断（検査は `NotNull` の規則、比較は «飛ばない»）にする | 生き残れば、名前の規則が要る根拠になる。別の検査で落ちれば、その検査と重なっていると記録する |

- 全件確認（`scripts/local-ci.sh`）。

## 3. 影響範囲分析

1. 変更対象：`crates/rrx/src/state/runtime/cockpit.rs` の試験モジュールの `writes`・`step`・`decide`・`successors` と、走査の試験の分類の検査。一覧の定義のコメント。シンボル・API・DB スキーマ・共通モジュール・環境変数・定数・閾値は変えない。一覧の中身も変えない。
2. 影響を受ける箇所：
   - 一覧を読むのは `flows`・`writes`・`step`・`decide`・`successors` と、走査の試験の分類の検査・合成の検査（`grep -n -E 'NO_WRITES|WRITES_OWN|OVER_P|REWRITE_P|NEXT_ONLY|SPECIAL_FLOW|COMPARE_JUMPS|TEST_JUMPS|OTHER_JUMPS'`）。`flows` は変えない。
   - `writes` を呼ぶのは `step`、`program_violations`（`None` なら知らない命令として報告する）と合成の検査。`successors`・`decide` を呼ぶのは `walk` と合成の検査（`grep -n -E 'writes\(|successors\(|decide\('`）。今の一覧では、名前の規則はどれも自分の一覧の命令のものなので、`writes` の返す値、知らない命令の判定、`step` の印、`decide` の判断、`successors` の辿る先は変わらない。`decide` の比較の表は、前の `matches!` と同じ値を返す（`Lt`・`Le` は大きさが P1 のとき、`Gt`・`Ge` は P3 のとき、`Ne` はどちらでも飛び、`Eq` はどちらでも飛ばない）。
   - `include_str!("cockpit.rs")` でこのファイルを読む試験が 4 か所ある。3 か所は `#[cfg(test)]` より前の製品のコードだけを読み、1 か所は製品の SQL の文字列 `ORDER BY seq DESC, attempt DESC LIMIT 1` があることだけを見る。試験モジュールの変更はどれにも影響しない。
3. 影響種別：機能（試験の検査が増え、名前の規則が一覧に結びつく）。性能・セキュリティ・互換性への影響は無い。
4. 対応方針：今の一覧に重なりは無く、規則の無い命令も無いので、ほかの変更は要らない。
5. 未影響の根拠：製品のコードは変えない。bytecode の試験は、一覧の中身と、規則が返す値が変わらないので同じ結果になる。

マスター設計書は変えない（試験だけの変更）。
