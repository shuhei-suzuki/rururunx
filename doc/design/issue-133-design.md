# Issue #133 T-A-WORK のバイトコードの検査を、本当の上限だけで判断する形にする設計

## 現状

`crates/rrx/src/state/runtime/cockpit.rs` の試験モジュールの T-A-WORK の検査は、次の部品でできている。

| 部品 | 今の規則 |
| --- | --- |
| `explain` | `EXPLAIN <sql>` の行から `opcode`・`p1`・`p2`・`p3`・`p5` を読む。`p4` と引数の名前は読まない |
| `Holds` | 合流点ごとに、レジスタの印 `size`（上限のある列の大きさ）・`null`・`value`（その列の読み込んだ値）・`bound`（束ねた引数をそのまま持つ）を持つ。合流では `value` は和、ほかは積 |
| `written` | `WRITES_P1`・`WRITES_P2`・`WRITES_P3` と `Null` の範囲から、命令が書くレジスタを返す。一覧に無い命令は何も書かないものとして扱う。`Copy` も先頭の 1 つだけを書く |
| `step` | 書かれたレジスタの印をすべて消す。`Function`・`PureFunc` の第 1 引数（`P2`）が大きさなら結果（`P3`）も大きさ、`Copy`・`SCopy` は先頭の 1 つの印を写す、`Null` は NULL、`Variable` はどの引数でも `bound`。大きさを読む `Column` の出力も `size` |
| `decide` | 比較（`COMPARE_JUMPS`）は、NULL の扱いを先に決め、片方が大きさで他方が `bound` なら «上限を超える側» に決める（大きさが左の枝・上限が左の枝）。affinity（`P5` の下位）は見ない |
| `successors` | 一覧に無い命令は次の命令へ進む。`Gosub` は飛び先と次の命令の両方へ進み、`Return`（`P3 = 0`）はどこへも進まない（サブルーチンの中の書き込みは、`Gosub` の次の命令に届かない） |
| `violations` | probe ごとに、上限のある列ごとに上限を超える経路を辿り、守られた列の値の読み込みに届けば違反。値を受け取る関数は第 1 引数だけを見る |

#125 の記録（`doc/verification/issue-125.md` の «Limits»）にある穴と、設計レビュー（Sol、ラウンド 1）で見つかった穴は、要件の目的の節のとおり。

## 変更

製品のコードは変えない。変えるのは上の試験の部品と、試験 `t_a_work_bytecode_reads_sizes_before_values` の負の対照で、合成した命令の列の試験を 1 つ足す。

### 1. 上限の引数を列ごとに宣言する（受け入れ条件 1）

- `explain` は、命令の列に加えて、文の引数の名前の一覧（`Statement::parameter_name(i)`、`i` は 1 から `parameter_count()`）を返す。SQLite は名前付きの引数を `:name`、番号付きの引数を `?NNN` として返す。`Op` に `p4: Option<String>`（`EXPLAIN` の 6 列目）を足す。
- `Probe` に `caps: &'static [(&'static str, &'static str)]` を足す。上限のある列（`guarded` の守りに現れる列）ごとに、その列の上限の引数の名前を書く。既定は空。
- `violations` は、次を報告する。
  - 上限のある列に宣言が無い：`declares no cap for {column}`
  - 宣言した名前が `:` か `?` で始まらない：`declares the cap {name} of {column} without : or ?`
  - 宣言した名前が文の引数に無い：`declares the cap {name} the statement does not have`
  - 宣言した列が、どの守りにも現れない：`declares a cap for {column}, which no guard names`（宣言が古くなったことの検出）
- 上限の列 `capped` を辿るときは、その列に宣言した名前の引数の番号の集合を `walk` に渡す。`Holds.bound` を `cap` に改め、`step` の `Variable` は `P1`（1 から数える引数の番号）がその集合にあるときだけ `P2` に `cap` を付ける。ほかの `Variable` は `P2` を上書きする（古い `cap` も消える）。`decide` は `cap` だけを見る。
- 宣言（実装のときに SQL の各サイズテストから確かめる）：

| probe | 宣言 |
| --- | --- |
| Projects page | `id` → `:key_cap`、`root` → `:root_cap` |
| Goals page | `id` → `:key_cap` |
| Tasks page | `project_id` → `:key_cap` |
| Goal cursor | `project_id` → `?3` |
| Task cursor | `project_id`・`goal_id` → `?4` |
| Project fields | `root` → `?2`、`body` → `?3` |
| Goal body | `project_id` → `?4`、`body` → `?3` |
| Task Goal header | `project_id` → `?3` |
| Task body | `body` → `?2` |
| Goal run | `RUN_KEYS` の 4 列 → `:key_cap`、`state` → `:word_cap` |
| Task run | Goal run の宣言に加えて、`base_commit`・`head_commit` → `:key_cap`、`worktree` → `:path_cap`、`branch` → `:branch_cap` |
| pipeline step | `kind`・`provider`・`state` → `?2` |

### 2. 命令を分類し、分類に無い命令を拒む（受け入れ条件 2）

- `violations` を 2 段に分ける。`violations(db, probe)` は `explain` して、命令の列と引数の名前を `program_violations(db, probe, ops, names)` に渡すだけにする。検査はすべて `program_violations` が行う。合成の試験は、手で組んだ命令の列を同じ `program_violations` に渡す（`guarded` が空の probe でも、命令の分類の検査が走ることを確かめるため）。
- 命令ごとに «書き込み» と «流れ» を 1 つの表 `OPCODES` で決める。表に無い命令が probe の命令の列にあれば、`violations` は `unknown opcode {name} at {address}` を報告する（書き込みも流れも分からないので、判断できない側に倒す）。今の `WRITES_*`・`OTHER_JUMPS` の一覧はこの表に置き換える。
- 書き込みの種類：
  - なし（`Goto`・`Init`・`Halt`・`Transaction`・`OpenRead`・`ReopenIdx`・`ResultRow`・比較と判定の飛び・カーソルの移動など）。
  - 上書き：範囲のレジスタの印をすべて消す。`Integer`・`String8`・`Variable`・`Column`・`Function` など（今の `WRITES_*` の命令のうち、その場の書き換えでないもの）。
  - その場の書き換え・条件つきの書き込み：範囲のレジスタの `length`・`size`・`null`・`cap` を消し、`value` は残す。`Cast`・`AddImm`・`MustBeInt`・`RealAffinity`・`IfPos`・`DecrJumpZero`・`IfNotZero`・`AggFinal`（`P1`）、`IfNullRow`・`AggStep`（`P3`）、`RowSetTest`（`P1`）、`RowSetRead`（`P1` と `P3`）。
  - 範囲：`Null`（`P2`〜`max(P2, P3)`。今の `written` と同じで、`P3` が `P2` 以下なら `P2` の 1 つ。範囲のレジスタの印を消して `null` を付ける）、`Copy`（`P2`〜`P2 + P3`、`P1 + i` の印を `P2 + i` へ写す）、`SCopy`（`P2` の 1 つ、印を写す）、`Affinity`（`P1`〜`P1 + P2 − 1` のその場の書き換え）、`MakeRecord`（`P1`〜`P1 + P2 − 1` のその場の書き換えと `P3` の上書き）。
- 流れの種類：次へ進む、`P2` へ飛ぶか次へ進む（今の `COMPARE_JUMPS`・`TEST_JUMPS`・`OTHER_JUMPS`）、今の `successors` の特別な扱い（`Halt`・`Goto`・`Init`・`Jump`・`InitCoroutine`・`Yield`・`EndCoroutine`）と下のサブルーチン。
- サブルーチン：`Gosub` は飛び先だけへ進む。`Return` は、`P3 ≠ 0` なら次の命令へ（行の中で入ったサブルーチンの終わり）、加えて `P1` が同じ `Gosub` それぞれの次の命令へ進む。これでサブルーチンの中の書き込みが戻り先に届く（呼び出し元が複数あれば、戻り先で合流する）。
- 表の命令と分類は、組み込みの SQLite の `vdbe.c` の説明から決める。製品の SQL のすべての probe の `EXPLAIN` に現れる命令が表にあることは、受け入れ条件 8（今の probe に違反が無い）で確かめる。命令ごとの分類の理由は、検証の記録（`doc/verification/issue-133.md`）の表に書く。
- 実装レビューで決めた分類の細目：
  - 流れの分類があることを `writes` の唯一の入口にする。流れの分類（`NEXT_ONLY`・比較と判定の飛び・`OTHER_JUMPS`・`SPECIAL_FLOW`）に無い命令は、`writes` の腕に当たっても分からない命令として扱う。試験は、書き込みの分類がある命令の集合と、流れの分類がある命令の集合が等しいことを確かめる。
  - `RowData`（行全体を 1 つのレジスタへ読む）は表に入れない。列の名前を経ずに値を運ぶため。
  - `IntCopy` は `SCopy` と同じく `P1` の印を `P2` へ写す。`BeginSubrtn` は `Null` と同じ範囲（`P2`〜`max(P2, P3)`）を書くが、NULL の印は付けない。`RowSetRead` は `P1` と `P3` をどちらも条件つきの書き込みとして扱う。
  - 比較の affinity は `P5 & SQLITE_AFF_MASK` で見る（`SQLITE_JUMPIFNULL` などの旗が付いても同じ affinity）。
- 次の形も、判断できない側に倒して報告する：
  - `Gosub` の無い `Return`（`P3 = 0` で、`P1` が同じ `Gosub` が無い）：`return without a gosub at {address}`。
  - probe の表の列のうち、名前の分からない列（索引の式の列、列の一覧の外）の `Column`：`cannot name the column at {address}`。索引の rowid は名前 `''` で数える。
  - 1 つのカーソルの番号を、根のページが違う b-tree（または並べ替えの表）で開く：`opens cursor {n} on more than one b-tree`。
  - 上限のある probe が、その表を 2 つ以上の行として読む：`opens {table} with more than one cursor`。1 つの行と数えるのは、表のカーソル 1 つ、または索引のカーソル（`P1`）が `DeferredSeek` で動かす表のカーソル（`P3`）との組 1 つだけ。
  - 1 つの列に上限を 2 つ以上宣言する：`declares more than one cap for {column}`。

### 3. 比較の affinity を見る（受け入れ条件 3）

- `SQLITE_AFF_MASK`（`0x47`）と `SQLITE_AFF_TEXT`（`0x42`）を足す（`sqliteInt.h`）。
- `decide` の比較は、NULL の扱いを決めた後、`op.p5 & SQLITE_AFF_MASK == SQLITE_AFF_TEXT` なら `None`（両方の枝を辿る）。
- 定数が組み込みの SQLite と合うことを試験の中で確かめる：`EXPLAIN SELECT 1 FROM projects WHERE octet_length(id)<=CAST(?1 AS TEXT)` の比較の命令の `P5 & SQLITE_AFF_MASK` が `SQLITE_AFF_TEXT` で、`octet_length(id)<=?1` の比較の命令ではそうでないこと。

### 4. 大きさを 2 つの印に分ける（受け入れ条件 4）

- `Holds` に `length` を足す。大きさだけを読む `Column`（`OPFLAG_BYTELENARG`）の出力に `length` を付ける（今は `size`）。
- `Function`・`PureFunc` は、`p4` の関数名（`(` より前）が `octet_length` で、`P2` が `length` を持つときだけ、`P3` に `size` を付ける。`size` を受け取る `octet_length` や、ほかの関数の結果には付けない。
- `decide` が上限と比べるのは `size` だけである。
- 値を受け取る関数の検査は、`p4` の引数の数（`(n)`）から `P2`〜`P2 + n − 1` のすべてを見る。`p4` を読めないとき、`n` が負（可変長の関数の `printf(-1)` など）のとき、`n` が 0 でないのに数を確定できないときは、`cannot read the arguments of {name} at {address}` を報告する。この引数の数の検査は、上限の列のループの外で、probe のすべての `Function`・`PureFunc` に対して行う（`guarded` が空の probe でも走る）。
- `p4` の書き方（`octet_length(1)` など）は組み込みの SQLite に依る。今の製品の SQL がこの規則で違反なしに通ること（受け入れ条件 8）が、書き方の確認を兼ねる。

### 5. SQL の負の対照（受け入れ条件 5）

今の `mutated` の形で、製品の SQL の 1 か所を置き換える。

| 名前 | probe | 置き換え後 | 期待する違反 |
| --- | --- | --- | --- |
| `projects-id-root-cap` | Projects page | `CASE WHEN octet_length(id)<=:root_cap THEN id END` | `reads id past the cap of id` |
| `goals-key-project` | Goals page | `CASE WHEN octet_length(id)<=:project THEN id END` | 同上 |
| `goals-key-cap-cast-text` | Goals page | `CASE WHEN octet_length(id)<=CAST(:key_cap AS TEXT) THEN id END` | 同上 |
| `goals-key-size-sign` | Goals page | `CASE WHEN sign(octet_length(id))<=:key_cap THEN id END` | 同上 |
| `goals-key-size-twice` | Goals page | `CASE WHEN octet_length(octet_length(id))<=:key_cap THEN id END` | 同上 |
| `goals-key-cap-left-widened` | Goals page | `CASE WHEN :key_cap+1>=octet_length(id) THEN id END` | 同上 |

正しい形の対照を 1 つ足す。新しい閉包 `kept(name, what, (from, to))` は、置き換えた probe の違反が空であることを確かめる。

- `goals-key-cap-left`：`CASE WHEN :key_cap>=octet_length(id) THEN id END` は違反なし。

宣言の対照を 3 つ足す。`Task body` の probe の `caps` を次に変えたものは、それぞれの違反を報告する。

| 名前 | `caps` | 期待する違反 |
| --- | --- | --- |
| `task-body-cap-missing` | `&[("body", "?9")]` | `declares the cap ?9 the statement does not have` |
| `task-body-cap-bad-name` | `&[("body", "2")]` | `declares the cap 2 of body without : or ?` |
| `task-body-cap-undeclared` | `&[]` | `declares no cap for body` |
| `task-body-cap-stale-column` | `&[("body", "?2"), ("id", "?2")]` | `declares a cap for id, which no guard names` |
| `task-body-cap-twice` | `&[("body", "?2"), ("body", "?2")]` | `declares more than one cap for body` |

SQL の対照は、どれも複数の規則に当たりうる（`CAST` は書き換えの命令と affinity の両方）。規則ごとの検出は 6 の合成の試験で 1 つずつ確かめ、SQL の対照は、実際の SQLite が作る命令でも規則が効くことを示す役にする。

### 6. 合成した命令の列の試験（受け入れ条件 6）

新しい試験 `t_a_work_walk_decides_size_tests_only_against_caps` は、`Op` を手で組み、`step`・`decide`・`walk` を直接呼ぶ。各ケースは «1 点だけ違う対照» と組にする。

- 比較の真理値：6 つの比較の命令それぞれについて、大きさが左（`P3` が `size`、`P1` が `cap`）と上限が左（`P1` が `size`、`P3` が `cap`）の 2 つの向きで、`over = true` の `decide` が SQLite の飛ぶ条件（`r[P3] <op> r[P1]`）どおりの `Some(..)` になる。`cap` が無いと `None`、`size` が `length` だけだと `None`、`over = false` だと `None`。
- affinity：上の 1 つの `P5` を TEXT にすると `None`。BLOB・NUMERIC では決まる。
- 上限の引数：上限の番号の集合 `{3}` で、`Variable`（`P1 = 3`・`P2 = 5`）は `5` に `cap`。`Variable`（`P1 = 4`・`P2 = 5`）は `cap` を付けず、`5` にあった古い `cap` を消す。
- 合流：片方の経路だけが `cap` を持つ 2 つの `Holds` の `join` は `cap` を持たず、片方だけの `value` は残る。
- 写し：`Copy`（`P1 = 10`・`P2 = 5`・`P3 = 1`）は `10`・`11` の印を `5`・`6` に写し、`6` にあった古い `cap` を消す。`SCopy` は `5` だけ。
- 上書き：`Integer`（`P2 = 5`）は `5` の印をすべて消し、`6` の印を残す。
- 書き換え：`Cast`（`P1 = 5`）・`MustBeInt`（`P1 = 5`）は `5` の `cap`・`size`・`null` を消し、`5` の `value` と `6` の印を残す。`IfNullRow`（`P3 = 5`）も同じ。
- 範囲：`Affinity`（`P1 = 5`・`P2 = 2`）は `5`・`6` の `cap` を消し、`7` を残す。`MakeRecord`（`P1 = 5`・`P2 = 2`・`P3 = 9`）は `5`・`6` の `cap` を消し、`9` を上書きする。
- 関数：`length = {1}` で `Function`（`P2 = 1`・`P3 = 2`、`p4 = octet_length(1)`）は `2` に `size`。`p4 = sign(1)` は付けない。`size = {2}` を受け取る `octet_length` の結果にも付けない。
- サブルーチン：`Variable`（上限）→ `Gosub` → サブルーチンの中の `Integer` で同じレジスタを上書き → `Return` → 比較、の列を `walk` すると、比較の時点で `cap` が無い。サブルーチンが書かなければ `cap` がある。
- `Null`：`Null`（`P2 = 5`・`P3 = 0`）は `5` の `cap` を消して `null` を付ける。`Null`（`P2 = 5`・`P3 = 7`）は `5`〜`7` に同じことをし、`8` を残す。
- 関数の引数：第 2 引数（`P2 + 1`）に値を渡す `Function`（`p4 = instr(2)`）の列を `program_violations` に渡すと `passes the value` を報告する。`guarded` が空の probe で、`p4` が `None`・`instr`（引数の数が無い）・`instr(x)`（数でない）・`printf(-1)`（負）の `Function` を含む列は、それぞれ `cannot read the arguments` を報告する。`p4 = random(0)`（引数 0）の列は違反が無い（正しい対照）。
- 分類：`guarded` が空の probe と、表に無い命令名の `Op` を含む列を `program_violations` に渡すと `unknown opcode` を報告する。表にある命令だけの同じ形の列は、違反が無い。

### 7. 変異（受け入れ条件 7）

worktree の Git に無視される場所の補助で、1 つずつ試験のコードに入れ、`cargo test --locked -p rrx --lib -- state::runtime::cockpit::tests::t_a_work` を流して、試験の中の assertion で落ちることを確かめる。

| 変異 | 落ちるはずの検査 |
| --- | --- |
| 大きさが左の枝が `cap` を確かめない | 合成（比較の真理値の `cap` 無しの対照） |
| 上限が左の枝が `cap` を確かめない | 同上 |
| 上限が左の枝の飛ぶ条件を逆にする | 合成（比較の真理値）、`goals-key-cap-left` か `goals-key-cap-left-widened` |
| `Variable` がどの引数にも `cap` を付ける | 合成（上限の引数）、`goals-key-project` |
| 列ごとの宣言を見ず、probe のすべての上限を使う | `projects-id-root-cap` |
| 宣言の検査を外す（4 つそれぞれ） | 宣言の対照のそれぞれ |
| `Null` の範囲を `P2`〜`P3` にする | 合成（`Null` の `P3 = 0`） |
| 引数の数を確定できない関数を受け付ける（`p4` が無い・数が無い・数でない・負を、それぞれ引数 0 として扱う） | 合成（関数の引数の該当するケース） |
| 引数の数の検査を上限の列のループの中に戻す | 合成（`guarded` が空の probe の関数の引数） |
| `guarded` が空の probe で命令の分類を検査しない | 合成（分類） |
| 合流で `cap` を和にする | 合成（合流） |
| `Copy` を先頭の 1 つだけにする | 合成（写し） |
| 書き換えの命令が `value` も消す | 合成（書き換え） |
| 書き換えの命令が `cap` を残す | 合成（書き換え）、`goals-key-cap-cast-text` |
| `Affinity`・`MakeRecord` の範囲を先頭だけにする | 合成（範囲） |
| 表に無い命令を受け付ける | 合成（分類） |
| `Return` が戻り先へ進まない（今の動き） | 合成（サブルーチン） |
| affinity を見ない | 合成（affinity）。`goals-key-cap-cast-text` は `Cast` が上限の印を消すので、この変異では落ちない |
| どの関数の結果も大きさにする | 合成（関数）。`goals-key-size-sign` は `sign` が大きさを受け取るので、この変異では落ちない |
| `size` を受け取る `octet_length` の結果も大きさにする | 合成（関数）、`goals-key-size-twice` |
| 値を受け取る関数の検査が第 1 引数だけを見る | 合成（関数の引数の第 2 引数） |

実装レビューで足した規則（命令の分類、`Return`、列の名前、カーソル、上限の 2 重の宣言、写しと書き込みの範囲）の変異と、その結果は検証の記録に書く。

## 影響範囲分析

1. 変更対象：`crates/rrx/src/state/runtime/cockpit.rs` の `#[cfg(test)] mod tests` の中の `Op`・`Probe`・`explain`・`Holds`・`written`・`step`・`decide`・`successors`・`walk`・`violations`、書き込みと飛びの一覧の定数（`OPCODES` に置き換える）、試験 `t_a_work_bytecode_reads_sizes_before_values`、新しい試験 1 つ。
2. 影響を受ける箇所：上の名前の定義と呼び出しは、すべてこの試験モジュールの中にある（`cockpit.rs:2950`〜`3454`。`walk`・`decide`・`step` は試験モジュールの中だけで呼ばれる）。ほかのモジュールにある同名の関数（例 `decide`・`walk`）は別の定義で、変えない。ほかのファイルの `EXPLAIN` の試験（`state/execution/pipeline/tests.rs`・`state/managed_binding/schema_tests.rs`・`state/read_index_tests.rs`）は別の補助を使い、変わらない。
3. 影響種別：試験の強さだけ。製品の機能・性能・セキュリティ・互換性は変わらない。
4. 対応方針：試験の部品を変える。製品の SQL は変えない。製品の SQL が新しい規則で違反になったら、試験の規則か表の誤りかを確かめ、製品の誤りなら別の Issue にする。
5. 未影響の根拠：変える部品は `cfg(test)` の中だけで、製品のビルドに入らない。`include_str!("cockpit.rs")` で製品の部分を読む試験（`split("#[cfg(test)]\nmod tests")` の前だけを見る）は、試験モジュールの変更の影響を受けない。

## 残る限界（検証の記録に書く）

- 値の印は、表に従って写す命令（`Copy`・`SCopy`）と、その場の書き換えでしか運ばない。表に «上書き» として置いた命令が別のレジスタへ値を運ぶ形（例 `Move` を表に入れる場合）は、運び先に値の印が付かない。値を運ぶ命令を表に入れるときは、写しとして扱う。
- 値の検査は、値が関数に渡ることと、守られた列の値の読み込みに届くことを見る。比較などほかの命令が値を受け取ることは見ない（今と同じ）。
- 命令の分類は組み込みの SQLite の版の意味に依る。版を上げたときに分類が変わっても、新しい命令は «表に無い命令» で落ちるが、既にある命令の意味の変化は検出しない。
- 計算で作った値（`Concat`・算術など）は値の印を持たず、`AggStep` の引数は値の検査を受けない。上限を超える経路の列の読み込みは `Column` そのもので見るので、`col || ''` も読み込みとして報告される。見逃すのは、上限のある列の読み込んだ値から計算した値を関数に渡す形（例 `instr(col || '', ?)`）と、計算の有無によらず値を集約に渡す形。続きは #176 で扱う。
- 名前付きの引数のうち `@name`・`$name` と、引数の数が決まらない関数（`p4` の引数の数が負）は、判断できない側に倒して拒む。
- 上限のある probe は、同じ表を 2 つの行として読む正しい形も拒む：同じ表の自己結合、同じ表への `EXISTS`・`IN (SELECT …)`・スカラーのサブクエリ（索引だけを読むものも含む）、`IdxRowid` から `SeekRowid`・`NotExists` で同じ行に結ぶ形。行の対応を経路ごとに追っていないため。
- 1 つのカーソルの番号を別の b-tree で開き直す正しい形（OR の最適化など）も拒む。

## マスター設計書

試験だけの変更で、製品の振る舞いと契約は変わらないので、マスター設計書は変えない。`doc/verification/issue-125.md` の «Limits» は #125 の記録として残し、この Issue の記録（`doc/verification/issue-133.md`）に、閉じた穴と残る限界を書く。

## 試験の流し方

- 軽い確認（fmt・clippy・`state::runtime::cockpit::tests` の試験）と変異は、M1 の窓口の枠をもらってから流す。
- push の前に `scripts/local-ci.sh` を clean な HEAD で流す（窓口の枠で）。
