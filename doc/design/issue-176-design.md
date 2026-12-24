# Issue #176 計算した値と集約の引数にも値の検査を当てる設計

要件：`doc/requirements/issue-176-requirements.md`。コードの場所は、`crates/rrx/src/state/runtime/cockpit.rs` の試験モジュールの関数名・定数名・報告の文で指す。

## 1. 変更

### 1.1 計算の命令が値の印を運ぶ（`step`）

`step` の、書いたレジスタの印を消す処理の後、`match opcode` の中で次を足す。

- 2 つの入力から `P3` を作る命令：`Add`・`Subtract`・`Multiply`・`Divide`・`Remainder`・`Concat`・`BitAnd`・`BitOr`・`ShiftLeft`・`ShiftRight`・`And`・`Or`。`before.value` が `P1` か `P2` を含めば、`after.value` に `P3` を入れる。
- 1 つの入力から `P2` を作る命令：`BitNot`・`Not`。`before.value` が `P1` を含めば、`after.value` に `P2` を入れる。

一覧は新しい定数 `COMPUTES_P3`・`COMPUTES_P2` に置く。それぞれ `OVER_P3`・`OVER_P2` の部分集合であることを走査の試験で確かめる（印を運ぶ命令は、出力を上書きする命令でなければならない。#177 の «一覧にちょうど 1 つ» とは別の、包含の検査）。

#177 の形に合わせ、運ぶ腕は名前ではなく一覧で選ぶ（`opcode if COMPUTES_P3.contains(&opcode)` など）。名前を並べた腕にはしない。

運ぶのは値の印だけで、長さ・大きさ・NULL・上限の印は運ばない（計算した値は大きさではない。#133 の «`octet_length` 1 回だけ» を変えない）。

印を運ぶ順は、出力の印を消した後に、`before` の入力の印を見て付ける。出力が入力と同じレジスタでも、入力の印が残る（運ばれる）。出力に前の印があり入力に無ければ、消えたまま。

`ZeroOrNull`（P1・P3 の NULL 性から P2 を作る）など、比較の結果から作る値は対象にしない（要件の非スコープ）。今の一覧のとおり、出力の印を消すだけにする。

`OVER_P3`・`OVER_P2` のうち値を運ばない上書きの一覧 `FRESH_P3`（`AggValue`・`Column`・`Function`・`Offset`・`PureFunc`）と `FRESH_P2`（`Blob`・`Count`・`IdxRowid`・`Int64`・`Integer`・`Real`・`Rowid`・`Sequence`・`SorterData`・`String`・`String8`・`Variable`・`ZeroOrNull`）を置く。走査の試験は、`OVER_P3`・`OVER_P2` の各命令が `COMPUTES_*` と `FRESH_*` のちょうど 1 つにあることを確かめる。こうしないと、上書きの一覧に新しい計算の命令を足して `COMPUTES_*` に足し忘れたとき、値の印が黙って消え、検査が通す側に倒れる。どちらの側に置くかの判断そのものは試験で確かめられない（記録の Limits）。`Function`・`PureFunc` の出力が値を運ばないのは、値を受け取った関数がその時点で報告されるため。`AggValue` も、引数が `AggStep` で確かめられているため。

### 1.2 `step` の `Function`・`Variable` の腕を一覧に結びつける（#179）

`step` の `Function`・`PureFunc` の腕（`octet_length` の大きさの印を P3 に置く）は `OVER_P3` の命令だけに、`Variable` の腕（上限の印を P2 に置く）は `OVER_P2` の命令だけに当てる。今の一覧では振る舞いは変わらない。1.1 と同じ `step` の `match` を変えるので、別の Issue にすると全件確認を 2 回並べることになるため、この Issue に含める（PR の本文に `Closes #179` を足す）。

変異：`Variable` を `OVER_P2` と `FRESH_P2` の両方から外して `NO_WRITES` へ移す。`Function`・`PureFunc` は、それぞれ `OVER_P3` と `FRESH_P3` の両方から外して `NO_WRITES` へ移す。結びつきがあるので腕が使われず、上限の印・大きさの印が付かない。期待は、合成の検査がそれぞれ `Variable of the cap parameter`・`Function`・`PureFunc` の文で落ちること。`FRESH_*` に残すと、合成の検査より前にある包含の検査（`carries into a register it does not overwrite`）で先に落ち、結びつきの有無で結果が変わらないので、結びつきを示せない。

対照：同じ形から、一覧との結びつきだけを外す。命令ごとに判定し、対になる変異と同じ文で落ちないことを求める（生き残るか、ほかの検査で落ちる）。`NO_WRITES` へ移すと出力の古い印が消えなくなるので、対照もほかの上書きの検査（`Variable` は、上限でない引数の `Variable` が出力の古い印を消すことの検査）で落ちうる。ほかの検査で落ちたら、重なりとして記録する（#177 の記録と同じ扱い）。上書きの検査はそのまま残す。

対象の検査（対になる変異の文の検査）より前で落ちると、対象の検査まで進まないので、同じ文が出ないだけでは対象の検査が通ったとは言えない。そのため、対照がほかの検査で落ちたときは、落ちた場所のそれぞれが、対象の検査より後か別の試験であることを、記録の落ちた行と試験の順で確かめる（行番号は書き換えた後のソースのものなので、落ちた文とあわせて見る）。対照が生き残るか、この確かめが済んだときに、結びつきを外すと対象の検査が通ること、つまり変異をその検査で落とすのが結びつきであることが分かる。

### 1.3 集約の引数の検査（`program_violations`）

関数の検査（`passes the value of {cap} to a function at {at}`）と同じ、上限ごとの走査のループで、`AggStep` の引数 `P2 .. P2 + P5`（半開区間）のどれかに値の印があれば `passes the value of {cap} to an aggregate at {at}` を報告する。`P5 = 0` の引数は無い。

`P5` が負の `AggStep` は、`program_violations` の最初にある全命令の事前走査（引数の数が読めない関数を報告するのと同じ場所）で `cannot count the arguments of an aggregate at {at}` として報告する（判断できない側に倒す）。上限ごとの走査に置くと、上限の宣言の無い probe や到達できない番地で報告できないため。上限ごとのループでは `P5` が負の命令を引数 0 個として扱い、報告を重ねない。

`AggStep` の `P5` は `Op` の既存の欄 `p5` を使う（新しい欄は要らない）。`AggStep` は `REWRITE_P3` にある（P3 の集約の状態をその場で書き換える）。ほかの集約の命令は、`AggInverse` が未知の命令として拒否され、`AggValue`・`AggFinal` は集約の状態だけを扱うので、入力を `AggStep` で見れば足りる。

### 1.3b `EXPLAIN` の試験

検査が頼る命令の形を、組み込みの SQLite で確かめる試験を足す（比較の命令の形を確かめる今の試験と同じ方針）。

- `SELECT ?1 || ?2` の `Concat` で、2 つの `Variable` の書き込み先（`P2`）が `Concat` の `P1`・`P2` と一致し、`ResultRow` が読むレジスタが `Concat` の `P3` である（入力と出力の役割まで確かめる）。計算の命令のうち、組み込みの SQLite の `EXPLAIN` の試験で確かめるのは `Concat` だけにする。1 入力の形（`Not`・`BitNot` が `P1` から `P2` を作る）は、手元の sqlite3 3.54.0 の `EXPLAIN`（`SELECT NOT ?1`・`SELECT ~?1`）で確かめた。
- `WHERE` 条件のある表への集約（`Count` 命令に置き換えられない形）で、引数 0 個（`count(*)`）・1 個（`max(x)`）・2 個（`group_concat(x, y)`）のそれぞれに `AggStep` があることを必須にし、その `P5` が引数の数で、引数が `P2` から連続したレジスタにある（引数を作る命令の書き込み先が `P2 .. P2 + P5`）。あわせて、`AggStep` の前で `P2 .. P2 + P5` の各レジスタを最後に書く命令が、その引数の列（`body`、`goal_id`・`body` の順）を読む `Column` であること、`P2 - 1` と `P2 + P5` が引数の列を読む `Column` で書かれていないことを確かめる。

関数の引数の数が P4 から読めないときは、全命令の事前走査がすでに `cannot read the arguments of {name} at {at}` を報告する。上限ごとの走査の関数の検査にある `op.arguments().unwrap_or(0)` は、その違反が出た後の走査を続けるためのもので、見逃しにはならない。この Issue では変えない。

### 1.3c 限界：sorter と一時表から読み戻した値

`MakeRecord` で作った行を sorter（`SorterOpen`）か一時表（`OpenEphemeral`）に入れ、後で読み戻した値（`SorterData` と、そのカーソルの `Column`）には、値の印を運ばない。読み戻した値を関数や集約に渡しても報告されない。

`SorterOpen`・`OpenEphemeral` は `SORTS` にあり、並べ替えを許さない probe では `sorts` の違反になる。そのため、この限界が当てはまるのは `sorts: true` の probe だけで、今は `Tasks page`（`project_id` に上限がある）である。例：この probe が選ぶ列を、集約の中に `ORDER BY` のある `group_concat(project_id, ',' ORDER BY id)` に替えると、`AggStep` は一時表から `Column` で読み戻した値を受け取り、報告されない。

今の製品の SQL に、上限のある列の値をこの形で関数や集約に渡すものは無い。そのため非スコープに置く（要件の非スコープ）。

### 1.4 記録

- #133 の記録の «Limits» の 2 項目（計算した値と集約、`Copy`・`SCopy`・`IntCopy` とその場の書き換えだけが値を運ぶこと）に、#176 で計算の命令も運ぶようにしたことと記録の場所を書き足す。
- #177 の記録の «Limits» の #179 の項目に、#176 で結びつけたことを書き足す。
- `Holds.value` の説明と、関数の検査だけを述べる `walk` の付近のコメントを、計算の命令と集約にも合わせて直す。

## 2. 試験の方針

- 合成（走査の試験）：
  - 計算の命令のそれぞれで、値の印のある入力から出力に値の印だけが付くこと、値の印の無い入力からは付かないことを、`Holds` 全体の比較で確かめる。`P1` 側と `P2` 側の両方。期待する命令の表は `COMPUTES_*` から引かず、試験の中に命令ごとに書く（一覧から命令を消すと、その命令の期待が外れて落ちる）。出力が入力と同じレジスタの場合と、出力に前の印が残っている場合も入れる。出力が入力と同じレジスタの場合は、出力を入力のそれぞれに重ね、値の印の置き方（無い・`P1` だけ・`P2` だけ・両方。1 入力の命令は、無い・`P1` だけ）ごとに `Holds` 全体を比べる。
  - 計算した値を `Function`・`PureFunc` のそれぞれに渡すと報告される。
  - 上限のある合成の probe で：`AggStep` の引数の範囲の最初・最後に値の印があると報告され、範囲の直前・直後、値の印の無い引数、`P5 = 0` では報告されない。2 つの引数のどちらに値の印があっても報告される。計算で運ばれた値の印でも報告される。
  - `P5` が負の `AggStep` は、上限の宣言の無い probe でも、到達できない番地でも違反になる。
- SQL の負の対照（bytecode の試験の補助関数 `reported_at`）。どちらも `Task body` の probe の `CASE WHEN octet_length(body)<=?2 THEN body END` を書き換える：
  - `task-body-computed`：`THEN body` を `THEN instr(body || '', 'x')` に替えると `passes the value of body to a function`。
  - `task-body-aggregate`：`CASE` の式の全体を `max(...)` で包むと `passes the value of body to an aggregate`。
  - `reported_at` は、期待の文に続く番地を読み、その番地の命令も確かめる。前者は `instr` を呼ぶ `Function`・`PureFunc` で、引数の 1 つを最後に書いたのが `Concat`、その `Concat` の入力の 1 つを最後に書いたのが `body` の値を読む `Column` であること。後者は `AggStep` であること。文だけを見る `mutated` は変えない。
- 今の製品の SQL に新しい違反が無いこと。
- `EXPLAIN` の試験（1.3b）。
- 変異と対照：

| 変異 | 期待 |
|---|---|
| 2 入力の運搬を外す / 1 入力の運搬を外す | 合成で落ちる |
| `Multiply` を `COMPUTES_P3` から `FRESH_P3` へ、`Not` を `COMPUTES_P2` から `FRESH_P2` へ移す（分割は保つ） | 合成の命令ごとの表で落ちる |
| `COMPUTES_P3` から `Multiply` を消す（どちらの側にも無い上書き） | 分割の検査で落ちる |
| `Multiply` を `COMPUTES_P3` に残したまま `FRESH_P3` にも足す（両方の側にある上書き。`multiply_on_both`） | 分割の検査の `Multiply is on 2 of the carry lists` で落ちる |
| `EXPLAIN` の試験の、引数の列の順を逆にする / 引数のレジスタを 1 つずらして見る | `EXPLAIN` の試験の引数の検査で落ちる |
| `EXPLAIN` の試験の、範囲の外として見る位置を範囲の中へずらす | `EXPLAIN` の試験の範囲の外の検査で落ちる |
| `P2` 側だけ運ぶ（`P1` 側を見ない） | 合成で落ちる |
| `P1` 側だけ運ぶ（`P2` 側を見ない。`carry_from_p1_only`） | 合成の命令ごとの表の `Add of a value in 2` で落ちる |
| 2 入力の計算で、入力に上限の印があれば、出力に上限と大きさの印を付ける（`carry_other_marks`） | 合成の命令ごとの表の `Add without a value` で落ちる |
| `COMPUTES_P3` の命令の出力が `P2` と同じレジスタのとき、書き込み先の古い印を消さない（`clear_skipped_p3_on_p2`） | 合成の命令ごとの表の、出力を入力に重ねる検査の `Add into its input 2` で落ちる |
| `Subtract` の出力が `P1` と同じレジスタのとき、書き込み先の古い印を消さない（`clear_skipped_subtract_on_p1`） | 合成の命令ごとの表の、出力を入力に重ねる検査の `Subtract into its input 1` で落ちる |
| 2 入力の計算で、出力が `P1` と同じレジスタのとき `P2` の値の印を見ない（`x = x op y` で `y` の値が運ばれない。`carry_other_skipped_on_overlap`） | 合成の命令ごとの表の、出力を入力に重ねる検査の `Add into its input 1` で落ちる（値の印を `P2` だけに置いた場合） |
| `AggStep` の検査を外す / 範囲を 1 つずらす / 引数の数を `max(P5, 1)` に補う / 値の印に関わらず報告する | 合成で落ちる |
| `P5` が負の事前走査の検査を外す | 合成で落ちる |
| `P5` が負の検査を、事前走査から上限ごとの走査へ移す（`negative_p5_moved_to_cap_walk`） | 上限の走査が届かず事前走査だけが見る `AggStep`（上限の宣言の無い probe）の `cannot count the arguments of an aggregate at 1` の検査で落ちる。上限の走査が届く `AggStep` の `at 3` の検査は通る |
| `COMPUTES_P3` に `Real`（`OVER_P2` の命令で、`OVER_P3` に無い）を足す（`real_in_computes`） | 包含の検査の `Real carries into a register it does not overwrite` で落ちる |
| `real_in_computes` から包含の検査だけを外す（対照、`real_in_computes_unchecked`） | 上の文では落ちない（生き残るか、ほかの検査で落ちる。落ちたら 1.2 の対照と同じく場所を確かめ、重なりとして記録） |
| `FRESH_P3` から `Offset` を消す（どちらの側にも無い上書き） | 分割の検査で落ちる |
| 上の変異から分割の検査だけを外す（対照） | 生き残る |
| `Variable` を `OVER_P2` と `FRESH_P2` の両方から、`Function`・`PureFunc` をそれぞれ `OVER_P3` と `FRESH_P3` の両方から外し、`NO_WRITES` へ移す | 腕が使われず、合成の検査がそれぞれ `Variable of the cap parameter`・`Function`・`PureFunc` の文で落ちる |
| 上の変異から一覧との結びつきだけを外す（対照、命令ごと） | 対になる変異と同じ文では落ちない（生き残るか、ほかの検査で落ちる。落ちたら 1.2 のとおり場所を確かめ、重なりとして記録） |

## 3. 影響範囲分析

1. 変更対象：cockpit.rs の試験モジュールの `step`（運ぶ腕と、`Function`・`Variable` の腕の結びつき）・`program_violations`、新しい定数 4 つ（`COMPUTES_P3`・`COMPUTES_P2`・`FRESH_P3`・`FRESH_P2`）、走査の試験と bytecode の試験の対照。製品のコードは変えない。
2. 影響を受ける箇所：値の印（`Holds.value`）を読むのは、関数の検査と（新しい）集約の検査だけ。`step` は書いたレジスタの印を消してから写す・運ぶ。`walk` の合流（`join`）は値の印を和で合わせ、状態が変わった番地を再び走査するので、運んだ印が増えると再走査の回数が増えうる（印は有限のレジスタの集合なので、走査は終わる）。`decide` は値の印を見ないので、上限を超える経路の判定は変わらない。
   - `OVER_P2`・`OVER_P3` は、走査の試験の分割の検査も読むようになる。この 2 つに命令を足すときは、同じ番号の `COMPUTES_*` か `FRESH_*` のちょうど一方にも足す必要がある。命令を外すときは、`COMPUTES_*`・`FRESH_*` からも外す（残すと包含の検査で落ちる）。
   - #177 の変異のうち `OVER_P2` に命令を足す形（`copy_moved_to_over_p2`・`scopy_moved_to_over_p2`・`null_moved_to_over_p2`）は、足した命令が `COMPUTES_P2`・`FRESH_P2` のどちらにも無いので、今のコードでは走査の試験の中で、合成の検査より前にある分割の検査で落ちる。結びつきを外した対照も同じ場所で落ちる。そのため、#177 で生き残った対照のうち、この形の 2 本（`copy_moved_to_over_p2_ungated`・`scopy_moved_to_over_p2_step_ungated`）は、今のコードでは生き残らない。#177 で生き残ったほかの対照は、`OVER_P2`・`OVER_P3` の中身を変えないので、分割の検査では落ちない。#177 の記録（`doc/verification/issue-177.md`）の変異の結果は、その時点（`1c554f27`）のものとして残す（«Limits» への書き足しは 1.4）。
3. 影響種別：機能（検査が強くなる）。今の製品の SQL で新しい違反が出たら、試験で固定せずに別の Issue にする（要件の対象外）。
4. 対応方針：上のとおり。
5. 未影響の根拠：上限を超える経路の `Column` の検査は値の印を使わないので変わらない。

マスター設計書は変えない（試験だけの変更）。
