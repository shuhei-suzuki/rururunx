# #152 公開後に失敗した制御の窓口の記述子を片付ける

## 決定

`ControlEndpoint::bind`（`crates/rrx/src/cli/endpoint.rs`）は、記述子（`endpoint.json`）を `persist` で公開した直後に `ControlEndpoint` を組み立てる。その後の手順（制御のディレクトリの `sync_all`）が失敗すると、組み立てた値が落ち、既存の `Drop` が記述子を消す。`Drop` は、記述子を読み直して自分のもの（同じ protocol・identity・socket）と一致するときだけ消すので、その間にほかの発行者が書いた記述子は残る。

これまでは、公開の後の失敗で `Self` が作られず、`Drop` が動かなかった。記述子は、閉じた listener と消えた socket のディレクトリを指したまま残った。

公開の後の手順は、試験で失敗を注入できるように `bind_with` の引数（`sync_directory`）に分けた。`bind` は実際の `sync_all` を渡す。

## 却下した案

- 失敗の分岐で、読み直して一致を確かめて消す処理を別に書く：`Drop` と同じ判定を 2 か所に持つことになり、片方だけ変わる恐れがある。`Drop` に寄せた。

## 影響範囲分析

- **変更対象**：`ControlEndpoint::bind`（中身を `bind_with` へ移し、公開の後に値を組み立てる）、新しい `bind_with`（非公開）。
- **影響を受ける箇所**：`bind` の呼び出し元は `cli/service.rs:155`、`cli/daemon/tests.rs:292`、`endpoint.rs` の試験。署名は変えないので、呼び出し元は変えない。成功の経路の結果も変わらない（組み立てる位置が `sync_all` の前に移るだけ）。
- **影響種別**：機能（失敗したときの後片付け）。互換性：記述子の形式・protocol は変えない。
- **未影響の根拠**：公開より前の失敗は、これまでどおり記述子を書かない。`Drop` の判定は変えない。
- **マスター設計書**：`doc/design/master/architecture.md` の `rrx serve` の段落に、記述子を消す条件を書いた。

## 試験

- `failure_after_publishing_removes_the_own_descriptor`：公開の後に失敗を注入すると、探索は `Absent` になり、続く `bind` が成功する（lock も解放される）。
- `failure_after_publishing_keeps_a_replaced_descriptor`：失敗の前に記述子を別の epoch のものに書き換えると、失敗の後もその内容が残る。
- 変異：公開の後に値を組み立てる前に失敗を返す（従来の形）と、1 つ目が落ちる。`Drop` の一致の確認を外すと、2 つ目が落ちる。
