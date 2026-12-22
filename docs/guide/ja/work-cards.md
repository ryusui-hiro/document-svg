# ロボット作業カード

ロボット作業カードは、観察する・つかむ・置く・検査するといったロボットの作業を、手順ごとに根拠となる竣工図や作業標準の箇所と結び付けて残したものです。`docsvg workcard` は、その箇所が今も同じことを書いているかを確かめ、確かめられたカードだけを実行に回します。

図面や作業標準が改訂されるセルで使います。たとえば、どの部品をどのスロットに入れるかを書いたトレイの配置図や、可搬重量の上限と安全保留を書いた作業標準です。カードは根拠ごとに、文書 ID、元ファイルの SHA-256、表示リビジョン、ページ、SDK のセレクターと注釈 ID、引用した文字列、単位付きの型付きの値を記録します。文書が改訂されるとカードは「古い（stale）」になって止まり、新しい版へ勝手に付け替えられることはありません。docsvg はロボットを動かしません。実行はアダプターの境界で止まり、同梱のアダプターは決まった観察結果を返すだけのフェイクです。

## 始める前に {#before}

- 2.3.0 より新しい `docsvg` が `PATH` に入っていること。[インストール](installation.md#cli)を見てください。
- docsvg が変換できる文書と、その[アンカーと注釈](annotations.md)、カードに必要な値を読む[点検レシピ](inspection-recipes.md)。
- カードの仕様。`{根拠ID}` のプレースホルダーを含むカードと、根拠をどこで見つけるかを書いたものです。`tests/fixtures/workcard` に完全な例（`tray-kitting.spec.json`）があり、4 つの版がある自作のトレイ図面、作業標準の PDF とその注釈サイドカー、フェイクアダプターのスクリプトが入っています。どれも `scripts/generate-workcard-fixtures.py` が書いたものです。

## カードを作って確かめる {#run}

```bash
docsvg workcard generate tray.spec.json --recipe tray.recipe.json \
  --doc drawing=tray.svg --doc procedure=ws12.pdf \
  --annotations procedure=ws12.annotations.json --output card.json
docsvg workcard validate card.json --doc drawing=tray.svg --doc procedure=ws12.pdf --adapter fake.json
docsvg workcard review card.json submit --by alice
docsvg workcard review card.json approve --by bob --doc drawing=tray.svg --doc procedure=ws12.pdf
docsvg workcard sign-off card.json --role operator --by carol
docsvg workcard render card.json --doc drawing=tray.svg --doc procedure=ws12.pdf --output card/
```

```text
tray-kitting-t1 revision 1: current, 10 of 10 evidence resolved, executable: false
  the card is draft and not approved for this content
tray-kitting-t1 revision 1: in_review (sha256:05ba7c99…)
tray-kitting-t1 revision 1: approved (sha256:05ba7c99…)
tray-lock released by operator
tray-kitting-t1: 15 file(s) in card; 10 evidence crop(s), 0 not drawn
```

1. **generate** は文書に対してレシピを一度計画し、根拠をレシピの手順か注釈から取ります。文書から読んだ値がプレースホルダーを置き換え（`T-1/{p101-slot}` は `T-1/A` になります）、その根拠を参照する手順のパラメーターにも入ります。見つからない対象や候補が複数ある対象があれば、カードは作らず、どれかを示します。
2. **validate** はカードそのもの（定義されていない物や重複した物、矛盾する目標、依存の循環、根拠と食い違うパラメーター、宣言されていない能力）を調べ、`--doc` を付けると、すべての根拠が今の文書で見つかるかを確かめます。
3. **review** は承認をカードの内容のダイジェストに結び付けます。承認できるのはレビュー中のカードで、同じ内容を検証して `current` だった結果が必要です。あとで内容を変えると承認は外れます。
4. **sign-off** は、承認済みの内容について、ある役割の安全保留を解除します。
5. **render** は JSON から印刷用の A4 カード（SVG と PDF）を描き、根拠ごとにページ上の位置を囲んだ切り抜きを添え、ハッシュ付きのバンドルに書き出します。

終了コード 0 は generated、current、approved、rendered、completed を表します。1 は blocked、invalid、stale、broken、refused、未完了、2 はファイルが読めなかったことを表します。

## カードの中身 {#card}

カード（`schemas/1.0/work-card.schema.json`）には `cardId` と `revision`、作業とそのレシピ、読んだ版の文書、根拠、物、場所、前提条件、安全保留、手順、手順に必要な能力、レビューの状態と署名が入ります。知らないキーは拒否するので、保留や前提条件を知らない読み手が黙って落とすことはありません。

- **根拠**は文書から読んだもの（`basis: document`）か、推定したもの（`basis: inferred`、警告として報告）です。セレクターは優先順に並び、要素 ID（ひとつのレンディションに属する）、前後の文字列付きの引用（レンディションに依存しない）の順です。
- **手順**には動作（`observe`、`pick`、`place`、`move`、`inspect`、`wait`）、対象の物と行き先、根拠付きの型付きパラメーター、先に終わっているべき手順（`after`）、前提条件、保留、期待する結果があります。順序は `after` で決まり、一覧の並びでは決まりません。
- **判定**は `object_at`、`locations_empty`、`quantity`、`hold_released` です。ページ上の座標はロボットの姿勢になりません。姿勢は自分の座標系、単位、キャリブレーションのリビジョンを持ちます。

## 改訂と古いカード {#revisions}

```bash
docsvg workcard validate card.json --doc drawing=tray-rev-c.svg --doc procedure=ws12.pdf --recipe tray.recipe.json
```

```text
evidence p102-slot: stale; on the current revision it is resolved by recipe and reads C
evidence p103-slot: stale; on the current revision it is resolved by recipe and reads B
tray-kitting-t1 revision 1: stale, 3 of 10 evidence resolved, executable: false
  a document changed since the card was made; the card is blocked and its evidence is not re-pointed
```

カードを作った版では、根拠はそれぞれ `resolved`、`orphaned`、`ambiguous`、`changed`（その場所の文字列が引用と違う）のどれかになります。同じ文書の別の版では `stale` です。`--recipe` を付けるとレシピをもう一度計画して、今ならどこにあり値が変わったかを示し、付けなければ引用を探します。どちらでもカードは変わりません。新しい版のカードを作り、それをレビューしてください。

## 実行とアダプター {#runs}

```bash
docsvg workcard evaluate card.json --observation seen.json --calibration cal-2026-12-01
docsvg workcard run card.json --adapter fake.json --doc drawing=tray.svg --doc procedure=ws12.pdf --max-steps 3 --output run.json
docsvg workcard run card.json --adapter fake.json --doc drawing=tray.svg --doc procedure=ws12.pdf --resume run.json --output run.json
```

- **evaluate** は、ひとつの観察結果で前提条件と期待する結果を毎回同じように判定します。別のキャリブレーションでの観察、見えていない部品、二度見えた部品は `unconfirmed` で、`satisfied` にはなりません。
- **run** は、current でないカード、その内容で承認されていないカード、アダプターにない能力が必要なカードを拒否します。手順ごとの操作 ID は実行、カードのダイジェスト、手順から決まるので、再送や再開でも同じ ID が送られ、完了した手順が二度送られることはありません。手順が完了するのは、その後の観察が期待する結果を満たしたときだけです。アダプターが `success` と答えても部品が別の場所にあれば失敗です。解除されていない保留の後ろの手順は `held` で、送られません。
- **アダプターの境界**は `RobotAdapter` トレイト（`capabilities`、`observe`、`execute`）です。把持姿勢、動作計画、接触や関節の制限はアダプターの側に残り、docsvg がページから読んだ座標を送ることはありません。

## コードとエージェントから {#api}

```rust
use document_svg::workcard::{self, ValidateOptions};
let report = workcard::generate(&spec, Some(&recipe), &documents);
let validation = workcard::validate(&card, &ValidateOptions { documents: &current, recipe: None, adapter: Some(&capabilities) });
```

- **Rust：** `document_svg::workcard::{generate, validate, validate_value, review, sign_off, evaluate, run, render_card, export_bundle, load_bundle, card_from_svg}`、`RobotAdapter` トレイトと `FakeAdapter`。
- **MCP：** `validate_work_card` はカードを、文書を渡せばその根拠も確かめます。何も書き込まず、ロボットにも何も送りません。
- **Node.js、Python、WebAssembly：** ありません。`docsvg workcard` を使ってください。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **ロボットでは何も動かしていません。** ロボット、シミュレーター、ROS、視覚言語行動モデルはどれも動かしておらず、試してもいません。フェイクアダプターが示すのは取り決め（操作 ID、再開、保留、観察による完了）で、動作が安全であることではありません。

> [!WARNING]
> **generate と validate は同じ変換オプションで。** 要素 ID はひとつのレンディションに属します。docsvg の版やオプションが違えば `renditionId` も違い、元ファイルが同じでもカードは作り直すまで stale になり、切り抜きも描かれません。

> [!WARNING]
> **承認するのはファイルではなく内容です。** 手順、保留、値を変えると承認もすべての署名も外れます。レビューの状態はダイジェストに結び付いてカードの中にあり、[注釈セッション](sessions.md)ではありません。

> [!WARNING]
> **カードが確かめるのは根拠で、作業そのものではありません。** current のカードは、文書が今も引用どおりであることを示すだけです。スロットや可搬重量の上限が正しいかは、承認する人が判断します。

## 関連ページ {#related}

- [点検レシピ](inspection-recipes.md)：カードの値を読むレシピ。
- [実演から作業カードの下書きを作る](demonstrations.md)：人がやって見せた録画から、カードとスケッチの下書きを作る。
- [アンカーと注釈](annotations.md)：カードの根拠が使うセレクターとサイドカー。
- [テンプレート](templates.md)：印刷用のカードを描くテンプレートエンジン。
- [コマンドライン](cli.md)：`docsvg` のすべてのサブコマンド。
