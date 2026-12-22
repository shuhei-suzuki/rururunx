# Issue #133 T-A-WORK のバイトコードの検査を、本当の上限だけで判断する形にする設計

## 現状

`crates/rrx/src/state/runtime/cockpit.rs` の試験モジュールの T-A-WORK の検査は、次の部品でできている。

| 部品 | 今の規則 |
| --- | --- |
| `explain` | `EXPLAIN <sql>` の行から `opcode`・`p1`・`p2`・`p3`・`p5` を読む。`p4` と引数の名前は読まない |
| `Holds` | 合流点ごとに、レジスタの印 `size`（上限のある列の大きさ）・`null`・`value`（その列の読み込んだ値）・`bound`（束ねた引数をそのまま持つ）を持つ。合流では `value` は和、ほかは積 |
| `written` | `WRITES_P1`・`WRITES_P2`・`WRITES_P3` と `Null` の範囲から、命令が書くレジスタを返す。一覧に無い命令は何も書かないものとして扱う |
| `step` | 書かれたレジスタの印を消し、`Function`・`PureFunc` の第 1 引数（`P2`）が大きさなら結果（`P3`）も大きさ、`Copy`・`SCopy` は印を写す、`Null` は NULL、`Variable` はどの引数でも `bound` |
| `decide` | 比較（`COMPARE_JUMPS`）は、NULL の扱いを先に決め、片方が大きさで他方が `bound` なら «上限を超える側» に決める（大きさが左の枝・上限が左の枝）。affinity（`P5` の下位）は見ない |
| `violations` | probe ごとに、上限のある列ごとに上限を超える経路を辿り、守られた列の値の読み込みに届けば違反 |

#125 の記録（`doc/verification/issue-125.md` の «Limits»）にある穴は、要件の目的の節のとおり。

## 変更

製品のコードは変えない。変えるのは上の試験の部品と、試験 `t_a_work_bytecode_reads_sizes_before_values` の負の対照で、合成した命令の列の試験を 1 つ足す。

### 1. 上限の引数を名前と宣言で決める（受け入れ条件 1）

- `explain` は、命令の列に加えて、文の引数の名前の一覧（`Statement::parameter_name(i)`、`i` は 1 から `parameter_count()`）を返す。`Op` に `p4: Option<String>` を足す（`EXPLAIN` の 6 列目）。
- `Probe` に `caps: &'static [&'static str]` を足す。番号付きの上限の引数（`"?2"` など）を宣言する。既定は空。
- 上限の引数の番号の集合 `caps(names, probe)` は、名前が `:` で始まり `_cap` で終わる引数と、`probe.caps` に書いた名前の引数の番号である。SQLite は番号付きの引数の名前を `?NNN` として返す（呼び出し側の照合は名前の完全一致）。
- `violations` は、`probe.caps` の名前ごとに、その名前が文の引数に無ければ `declares the cap {name} the statement does not have` を報告する（宣言が古くなったことの検出）。
- `Holds.bound` を `cap` に改め、`step` の `Variable` は `P1`（引数の番号）が上限の番号の集合にあるときだけ `P2` に `cap` を付ける。`decide` は `cap` だけを見る。
- 番号付きの上限を宣言する probe（実装のときに SQL の `<=?N` から確かめて決める）：`Goal cursor`（`?3`）、`Task cursor`（`?4`）、`Project fields`（`?2`・`?3`）、`Goal body`（`?3`・`?4`）、`Task Goal header`（`?3`）、`Task body`（`?2`）、`pipeline step`（`?2`）。ページの走査と run の probe は名前付きの上限（`:key_cap`・`:root_cap`・`:word_cap`・`:path_cap`・`:branch_cap`）だけを使う。

### 2. 印を残す命令を決める（受け入れ条件 2）

- 命令は次のどれかに当たるときだけ «分かっている» とする。
  - 書き込み先が分かっている：`WRITES_P1`・`WRITES_P2`・`WRITES_P3`・`Null`（今の一覧）。
  - レジスタに書かない：新しい一覧 `NO_WRITES`。
- `NO_WRITES` と書き込みの一覧は、SQLite の `vdbe.c` の命令の説明から決める。今の `OTHER_JUMPS` のうちレジスタを書くものは、書き込みの一覧へ移す：`DecrJumpZero`・`IfPos`・`IfNotZero`・`MustBeInt`（`P1` をその場で書き換える）は `WRITES_P1`、`RowSetRead`・`IfNullRow`（`P3` に書く）は `WRITES_P3`。ほかの `OTHER_JUMPS`・`COMPARE_JUMPS`・`TEST_JUMPS`、`Goto`・`Init`・`Halt`・`Transaction`・`OpenRead`・`ReopenIdx`・`ResultRow`・`Return`・`Jump` などは `NO_WRITES` に置く。製品の SQL の `EXPLAIN` に現れる命令は、すべてどちらかに置く（置かなければ 3 の判断で検査が違反を報告し、受け入れ条件 8 で気づく）。
- `step` は、分かっていない命令の後で、すべてのレジスタの `size`・`null`・`cap` を落とす（書き込み先が分からないので、判断できない側に倒す）。`value` は落とさない（落とすと «値を関数に渡す» の検出を弱めるため）。`Cast`・`AddImm`・`Affinity`・`Move`・`AggStep` などは、どれもこの扱いになる。
- 分かっていない命令が別のレジスタへ値を運ぶとき、運び先に `value` は付かない（今と同じ限界）。これは «値を関数に渡す» の検査の限界として記録に残し、この Issue では扱わない。

### 3. 比較の affinity を見る（受け入れ条件 3）

- `SQLITE_AFF_MASK`（`0x47`）と `SQLITE_AFF_TEXT`（`0x42`）を足す（`sqliteInt.h`）。
- `decide` の比較は、NULL の扱いを決めた後、`op.p5 & SQLITE_AFF_MASK == SQLITE_AFF_TEXT` なら `None`（両方の枝を辿る）。文字列として比べると、数の大きさが上限より大きくても結果を決められないため。
- 定数が組み込みの SQLite と合うことを試験の中で確かめる：`EXPLAIN SELECT 1 FROM projects WHERE octet_length(id)<=CAST(?1 AS TEXT)` の比較の命令の `P5 & SQLITE_AFF_MASK` が `SQLITE_AFF_TEXT` で、`octet_length(id)<=?1` の比較の命令ではそうでないこと。

### 4. 大きさを作る関数を `octet_length` だけにする（受け入れ条件 4）

- `step` の `Function`・`PureFunc` は、`P2` が大きさで、かつ `p4` の関数名（`(` より前）が `octet_length` のときだけ `P3` に大きさを付ける。
- `p4` の書き方（`octet_length(1)` など）は組み込みの SQLite に依る。今の製品の SQL がこの規則で違反なしに通ること（受け入れ条件 8）が、書き方の確認を兼ねる。

### 5. SQL の負の対照（受け入れ条件 5）

`Goals page` の鍵の守り `CASE WHEN octet_length(id)<=:key_cap THEN id END` の 1 か所を置き換える。今の `mutated` の形を使う。

| 名前 | 置き換え後 | 期待する違反 |
| --- | --- | --- |
| `goals-key-other-parameter` | `CASE WHEN octet_length(id)<=:count THEN id END` | `reads id past the cap of id` |
| `goals-key-cap-cast-text` | `CASE WHEN octet_length(id)<=CAST(:key_cap AS TEXT) THEN id END` | 同上 |
| `goals-key-size-sign` | `CASE WHEN sign(octet_length(id))<=:key_cap THEN id END` | 同上 |
| `goals-key-cap-left-widened` | `CASE WHEN :key_cap+1>=octet_length(id) THEN id END` | 同上 |

正しい形の対照を 1 つ足す。新しい閉包 `kept(name, what, (from, to))` は、置き換えた probe の違反が空であることを確かめる。

- `goals-key-cap-left`：`CASE WHEN :key_cap>=octet_length(id) THEN id END` は違反なし。

宣言の対照を 1 つ足す。`Task body` の probe の `caps` を `&["?2", "?9"]` にしたものは `declares the cap ?9 the statement does not have` を報告する。

### 6. 合成した命令の列の試験（受け入れ条件 6）

新しい試験 `t_a_work_walk_decides_size_tests_only_against_caps` は、`Op` を手で組み、`step` と `decide` を直接呼ぶ。SQLite が比較の左右をどう並べるかによらず、各規則を 1 つずつ確かめる。各ケースは «1 点だけ違う対照» と組にする。

- 大きさが左：`size = {1}`・`cap = {2}`、`Le`（`P1 = 2`・`P3 = 1`、affinity は BLOB）を `over = true` で決めると飛ばない側（`Some(false)`）。`cap` が無いと `None`。
- 上限が左：`size = {2}`・`cap = {1}`、`Ge`（`P1 = 2`・`P3 = 1`）で `Some(false)`。`cap` が無いと `None`。
- affinity：上の大きさが左のケースの `P5` を TEXT にすると `None`。
- 上限の引数：上限の番号の集合 `{3}` で、`Variable`（`P1 = 3`・`P2 = 5`）は `5` に `cap`、`Variable`（`P1 = 4`・`P2 = 5`）は付けない。
- 分かっていない命令：`cap = {5}`・`size = {6}`・`null = {7}`・`value = {8}` の後の `Cast`（`P1 = 5`）は、`cap`・`size`・`null` を空にし、`value = {8}` を残す。`NO_WRITES` の命令（例 `Goto`）の後は、4 つとも変わらない。
- 関数：`size = {1}` で `Function`（`P2 = 1`・`P3 = 2`、`p4 = octet_length(1)`）は `2` に大きさ、`p4 = sign(1)` は付けない。

### 7. 変異（受け入れ条件 7）

worktree の Git に無視される場所の補助で、1 つずつ製品の試験のコードに入れ、`cargo test --locked -p rrx --lib -- state::runtime::cockpit::tests::t_a_work` を流して、試験の中の assertion で落ちることを確かめる。

| 変異 | 落ちるはずの検査 |
| --- | --- |
| 大きさが左の枝が `cap` を確かめない | 合成（大きさが左の対照）、`goals-key-other-parameter` |
| 上限が左の枝が `cap` を確かめない | 合成（上限が左の対照） |
| 上限が左の枝が逆の結果を返す | `goals-key-cap-left`、合成（上限が左） |
| `Variable` がどの引数にも `cap` を付ける | 合成（上限の引数）、`goals-key-other-parameter` |
| 番号付きの上限の宣言を読まない | `Project fields` などの製品の probe（違反が出る） |
| 宣言の照合を外す | 宣言の対照 |
| 分かっていない命令が印を残す（今の動き） | 合成（分かっていない命令）、`goals-key-cap-cast-text` |
| `MustBeInt` を `NO_WRITES` に戻す | 合成に `MustBeInt` のケースを足し、それで落ちる |
| affinity を見ない | 合成（affinity） |
| どの関数の結果も大きさにする | 合成（関数）、`goals-key-size-sign` |

SQL の対照は、どれも複数の規則に当たりうる（`CAST` は分かっていない命令と affinity の両方）。そのため、規則ごとの検出は合成の試験で 1 つずつ確かめ、SQL の対照は実際の SQLite が作る命令でも規則が効くことを示す役にする。

## 影響範囲分析

1. 変更対象：`crates/rrx/src/state/runtime/cockpit.rs` の `#[cfg(test)] mod tests` の中の `Op`・`Probe`・`explain`・`Holds`・`written`・`step`・`decide`・`walk`・`violations` と、書き込みの一覧の定数、試験 `t_a_work_bytecode_reads_sizes_before_values`、新しい試験 1 つ。
2. 影響を受ける箇所：`git grep -n -E 'violations\(|fn walk|fn decide|fn step\(|Holds'` の結果は、すべて同じ試験モジュールの中（`cockpit.rs:2950`〜`3454`）。`explain` と `Probe` もこのモジュールの外から使われない。ほかのファイルの `EXPLAIN` の試験（`state/execution/pipeline/tests.rs`・`state/managed_binding/schema_tests.rs`・`state/read_index_tests.rs`）は別の補助を使い、変わらない。
3. 影響種別：試験の強さだけ。製品の機能・性能・セキュリティ・互換性は変わらない。
4. 対応方針：試験の部品を変える。製品の SQL は変えない。製品の SQL が新しい規則で違反になったら、試験の規則か一覧の誤りかを確かめ、製品の誤りなら別の Issue にする。
5. 未影響の根拠：変える部品は `cfg(test)` の中だけで、製品のビルドに入らない。`include_str!("cockpit.rs")` で製品の部分を読む試験（`split("#[cfg(test)]\nmod tests")` の前だけを見る）は、試験モジュールの変更の影響を受けない。
6. 定数・一覧：`WRITES_P1`・`WRITES_P3`・`OTHER_JUMPS` の変更は、`written` と `successors` が読む。`successors` は `OTHER_JUMPS` を飛び先の判断に使うので、書き込みの一覧へ移す命令も `OTHER_JUMPS` からは消さない（飛ぶことと書くことは別の性質）。

## マスター設計書

試験だけの変更で、製品の振る舞いと契約は変わらないので、マスター設計書は変えない。`doc/verification/issue-125.md` の «Limits» は #125 の記録として残し、この Issue の記録（`doc/verification/issue-133.md`）に、閉じた穴と残る限界を書く。

## 試験の流し方

- 軽い確認（fmt・clippy・`state::runtime::cockpit::tests` の試験）と変異は、M1 の窓口の枠をもらってから流す。
- push の前に `scripts/local-ci.sh` を clean な HEAD で流す（窓口の枠で）。
