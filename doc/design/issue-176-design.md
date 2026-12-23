# Issue #176 計算した値と集約の引数にも値の検査を当てる設計

要件：`doc/requirements/issue-176-requirements.md`。行番号は `fix/issue-177`（`25f679f4`）を取り込んだ後の `crates/rrx/src/state/runtime/cockpit.rs`。

## 1. 変更

### 1.1 計算の命令が値の印を運ぶ（`step`）

`step` の、書いたレジスタの印を消す処理の後、`match opcode` の中で次を足す。

- 2 つの入力から `P3` を作る命令：`Add`・`Subtract`・`Multiply`・`Divide`・`Remainder`・`Concat`・`BitAnd`・`BitOr`・`ShiftLeft`・`ShiftRight`・`And`・`Or`。`before.value` が `P1` か `P2` を含めば、`after.value` に `P3` を入れる。
- 1 つの入力から `P2` を作る命令：`BitNot`・`Not`。`before.value` が `P1` を含めば、`after.value` に `P2` を入れる。

一覧は新しい定数 `COMPUTES_P3`・`COMPUTES_P2` に置く。どちらも `OVER_P3`・`OVER_P2`（2817 行・2834 行）の部分集合であることを走査の試験で確かめる（印を運ぶ命令は、出力を上書きする命令でなければならない。#177 の «一覧にちょうど 1 つ» とは別の、包含の検査）。

#177 の形に合わせ、運ぶ腕は名前ではなく一覧で選ぶ（`opcode if COMPUTES_P3.contains(&opcode)` など）。名前を並べた腕にはしない。

運ぶのは値の印だけで、長さ・大きさ・NULL・上限の印は運ばない（計算した値は大きさではない。#133 の «`octet_length` 1 回だけ» を変えない）。

### 1.2 `step` の `Function`・`Variable` の腕を一覧に結びつける（#179）

`step` の `Function`・`PureFunc` の腕（3303 行。`octet_length` の大きさの印を P3 に置く）は `OVER_P3` の命令だけに、`Variable` の腕（3330 行。上限の印を P2 に置く）は `OVER_P2` の命令だけに当てる。今の一覧では振る舞いは変わらない。1.1 と同じ `step` の `match` を変えるので、別の Issue にすると全件確認を 2 回並べることになるため、この Issue に含める（PR の本文に `Closes #179` を足す）。

変異：`Variable` を `OVER_P2` から `NO_WRITES` へ移す（結びつきがあれば上限の印が付かず、合成の検査で落ちる）と、その対照として結びつきだけを外す。`Function` も同じ形で `OVER_P3` から外す。合成の検査が無ければ、先に足す。

### 1.3 集約の引数の検査（`program_violations`）

関数の検査（3720 行の付近）と同じループで、`AggStep` の引数 `P2 .. P2 + P5` のどれかに値の印があれば `passes the value of {cap} to an aggregate at {at}` を報告する。`P5` が負なら違反にする（判断できない側に倒す）。

`AggStep` の `P5` は `Op` の既存の欄 `p5` を使う（新しい欄は要らない）。実装の前に、製品の SQL の `EXPLAIN` で `AggStep` の P5 が引数の数であることを確かめる。`AggStep` は今 `REWRITE_P3`（2866 行）にある（P3 の集約の状態をその場で書き換える）。

関数の引数の数が P4 から読めないときは、3534 行がすでに `cannot read the arguments of {name} at {at}` を報告する。3720 行の `op.arguments().unwrap_or(0)` は、その違反が出た後の走査を続けるためのもので、見逃しにはならない。この Issue では変えない。

### 1.4 記録

#133 の記録の «Limits» の、計算した値と集約の項目に、#176 で検査を足したことと記録の場所を書き足す。

## 2. 試験の方針

- 合成（走査の試験）：
  - 計算の命令のそれぞれで、値の印のある入力から出力に値の印だけが付くこと、値の印の無い入力からは付かないことを、`Holds` 全体の比較で確かめる。`P1` 側と `P2` 側の両方。
  - 計算した値を `Function` に渡すと報告される。
  - `AggStep` の引数の範囲の最初・最後に値の印があると報告され、範囲の直前・直後では報告されない。`P5` が負なら違反。
- SQL の負の対照（bytecode の試験の `mutated`）：
  - 製品の probe の 1 つを `instr(col || '', ?)` の形に書き換えると `passes the value of … to a function`。
  - 製品の probe の 1 つを集約に渡す形（例 `max(col)`）に書き換えると `passes the value of … to an aggregate`。書き換えに使う probe は、集約が意味を持つものを実装の時に選ぶ。
- 今の製品の SQL に新しい違反が無いこと。
- 変異：運ぶ処理を外す（2 入力・1 入力のそれぞれ）、`P2` 側だけ運ぶ、`AggStep` の検査を外す、範囲を 1 つずらす、`P5` が負の扱いを外す、包含の検査を外して一覧の外の命令に運ばせる、`Variable`・`Function` の結びつき（1.2 の組）。

## 3. 影響範囲分析

1. 変更対象：cockpit.rs の試験モジュールの `step`（運ぶ腕と、`Function`・`Variable` の腕の結びつき）・`program_violations`、新しい定数 2 つ、走査の試験と bytecode の試験の対照。製品のコードは変えない。
2. 影響を受ける箇所：値の印（`Holds.value`）を読むのは、関数の検査と（新しい）集約の検査だけ。`walk` の合流（`join`）は値の印を和で合わせるので、運んだ印も同じ扱いになる。
3. 影響種別：機能（検査が強くなる）。今の製品の SQL で新しい違反が出たら、試験で固定せずに別の Issue にする（要件の対象外）。
4. 対応方針：上のとおり。
5. 未影響の根拠：上限を超える経路の `Column` の検査は値の印を使わないので変わらない。

マスター設計書は変えない（試験だけの変更）。
