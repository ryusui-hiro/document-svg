# コマンドライン

`docsvg` コマンドは、1 回の実行で 1 つのファイルを、ページごとに 1 つの SVG とレポートに変換します。

このガイドでは、日常的に使うコマンド、よく使うオプション、多数のファイルの変換、SVG から Office などのフォーマットへの書き戻し、SVG の整理を説明します。すべてのオプションは[リファレンス](https://ryusui-hiro.github.io/document-svg/reference.html#cli)に載っています。

## 始める前に {#before}

- `docsvg` がインストールされ、`PATH` に入っていること。`docsvg --version` でバージョンが表示されます。[インストール](installation.md#cli)を見てください。
- 変換ごとに、出力用の新しいフォルダか空のフォルダ。

## ファイルを変換する {#convert}

```bash
docsvg report.pdf --output preview/report
```

- フォーマットはファイルの拡張子で判断します。拡張子がない場合や汎用的な拡張子（`.xml`、`.json`、`.txt`）の場合は、ファイル先頭のバイトも見て判断します。
- `--output` には、新しいフォルダか空のフォルダを指定します。docsvg はファイルを上書きも削除もしません。フォルダに何か入っていれば、書き込む前に停止します。
- 成功するとステータス 0 で終了します。失敗するとステータス 1 で終了し、問題を標準エラー出力に表示します。`Caused by:` の行は、エラーの種類で始まります。種類は `invalid input`、`unsupported input`、`safety limit exceeded`、`I/O error` のいずれかです。

```text
Error: failed to convert report.pdf into preview/report

Caused by:
    invalid input: output directory must be empty
```

試す前にフォーマットに対応しているかを確認するには、次のようにします。

```bash
docsvg formats dxf --details
docsvg formats "visio" --lang ja
```

## よく使うオプション {#options}

| オプション | 使う場面 |
|---|---|
| `--jobs 4` | PDF のページ数が多いとき。指定した数のページを同時に変換します。ほかのフォーマットは 1 ページずつ変換します。 |
| `--max-pages 20` | 20 ページを超える PDF の変換を拒否します。先頭 20 ページだけを変換する機能ではありません。AI に渡すページを選ぶには `docsvg prompt report.pdf --pages 1-3` を使います。 |
| `--precision 2` | ファイルを小さくしたいとき。ページ上の位置を小数点以下 5 桁ではなく 2 桁にします。拡大して描くグループの中では桁を増やし、縮小して描くグループの中では減らすので、描かれる位置の精度は変わりません。 |
| `--no-metadata` | 元のファイル名と変換器のバージョンを各 SVG に保存したくないとき。 |
| `--svgz` | gzip で圧縮した `page-NNNN.svgz` ファイルが欲しいとき。大きさは約 3 分の 1 になります。 |
| `--json` | スクリプトで結果を読むとき。完全なレポートを `conversion.json` に書き出すのに加えて、標準出力にも表示します。 |
| `--stencils shapes.xml` | draw.io の図がカスタムの図形ライブラリを使っているとき。ライブラリがないと、その図形はラベル付きの四角形で描画されます。 |
| `--embed-drawio-source` | SVG をもう一度 draw.io で開いて、編集できる図として使いたいとき。 |
| `--outline-embedded-pdf-text` | PDF や Word ファイルの埋め込みフォントを正確な見た目で出す必要があり、テキストを選択できなくてもよいとき。フォントのライセンスがこれを許しているか確認してください。 |
| `--password PASSWORD` | 開くのにパスワードが必要な PDF を変換する。コマンドラインは、実行中は同じマシンのほかの利用者からも見えます。 |

安全のための上限（`--max-input-mib`、`--max-entry-mib`、`--max-xml-events`）は、大きすぎるファイルや悪意のあるファイルを止めます。信頼できないアップロードに対しては値を下げてください。扱いにくいファイルを 1 つ通すためだけに上げることはしないでください。

## スクリプトで結果を読む {#json}

```bash
docsvg slides.pptx --output out/slides --json > report.json
jq '.page_count, [.pages[] | select(.warning_count > 0) | .number]' report.json
```

これでページ数と、警告があるページの番号が表示されます。出力フォルダの `conversion.json` にも同じ内容が入っています。

## 多数のファイルを変換する {#batch}

docsvg は 1 回の実行で 1 つの入力しか受け取らないので、フォルダを変換するにはループを使います。各ファイルには、ファイル名にちなんだ出力フォルダを用意します。

```bash
for f in documents/*.{pdf,docx,xlsx,pptx}; do
  [ -e "$f" ] || continue
  docsvg "$f" --output "preview/$(basename "${f%.*}")" || echo "failed: $f" >&2
done
```

PowerShell では次のようにします。

```powershell
Get-ChildItem documents -Include *.pdf,*.docx,*.xlsx,*.pptx -Recurse | ForEach-Object {
  docsvg $_.FullName --output "preview/$($_.BaseName)"
}
```

すべてのコアを使うには、複数の変換を同時に実行します。GNU parallel や xargs を使う場合は次のとおりです。

```bash
ls documents/*.pdf | xargs -P 4 -I{} sh -c 'docsvg "$1" --output "preview/$(basename "$1" .pdf)"' _ {}
```

1 つのファイルが失敗しても、ほかのファイルの変換は止まりません。終了ステータスや `failed:` の行を見て、確認が必要なファイルを探してください。

## SVG を別のフォーマットに書き戻す {#reverse}

`docsvg reverse` は、SVG のページを別のフォーマットのファイルにまとめます。出力ファイルの拡張子でフォーマットが決まります。

```bash
docsvg reverse out/slides --output slides-copy.pptx    # one slide per SVG page
docsvg reverse out/report --output report.pdf
docsvg reverse diagram.svg --output diagram.drawio
docsvg reverse plan.svg --output plan.dxf
docsvg reverse page-0001.svg --output page.png
```

- PowerPoint、Word、Excel、PDF、draw.io、HTML では、ページの入ったフォルダが 1 つの複数ページのファイルになります。PNG、WebP、DXF、STL、コードなど、ほとんどのほかのフォーマットは SVG をちょうど 1 つだけ受け取ります。
- Office 形式の出力では、既定では各ページはベクター画像になります。元のスライドレイアウト、段落、セルの数式は再構築されません。画像の上に描き込んだり、サイズを変えたり、周りにテキストを追加したりはできます。
- `--embed-drawio-source` を付けて作った SVG は、`reverse … .drawio` で編集できる図形として戻ります。それ以外の SVG は、`--editable` を付けない限り、図の中の画像になります。

### 画像ではなく、編集できる図形とテキストにする {#reverse-editable}

`--editable` を付けると、PowerPoint、Word、Excel、draw.io の出力を、SVG が描いているものから組み立て直します。

```bash
docsvg reverse out/slides --output slides-editable.pptx --editable
docsvg reverse out/flow --output flow.drawio --editable --json
```

| 出力 | 編集できるようになるもの | 画像のまま残るもの |
|---|---|---|
| `.pptx` | 四角形、楕円、線、輪郭を図形に（塗り、グラデーション、破線付き。線端の印は形といちばん近い大きさの線端に：矢印、開いた矢印、点、ひし形）、テキストをテキストボックスに、埋め込みの PNG・JPEG・GIF を画像に、グループをグループに。docsvg が Word の表を描くように、すき間なく格子に並んだ四角形とその中のテキストは、セル結合付きの 1 つのネイティブの表に。Figma、Inkscape、`feDropShadow` が書くドロップシャドウのフィルターは図形の影に、Figma が書く画像の塗りは、四角形・角丸四角形・楕円の形に切り抜いた画像に（トリミングと枠線付き） | それ以外のフィルター（ぼかし、光彩、内側の影）、マスク、ブレンドモード、繰り返しのパターン、四角形でないクリップ、入れ子の `<svg>`、パスに沿ったテキストを使う要素。それぞれ小さな画像になります |
| `.docx` | まっすぐなテキストを、読む順の段落に（フォント、サイズ、色、行間付き）。埋め込み画像と画像の塗りは、トリミング、枠線、影を付けて描かれていた位置に固定。ほかのテキストの横にあって流れに乗せられないテキストは、ページ上のその位置のテキストボックスに | 線、塗り、そのほかのベクターの絵は、各ページのテキストの背面に置く 1 枚の画像に。回転したテキストもその画像に残ります |
| `.xlsx` | docsvg が `.xlsx` から描いたワークシートのセル。値（数値は表示形式付き）、フォント、塗り、罫線、結合セル、列幅、行の高さを、ワークシートごとに 1 枚のシートへまとめます。ページ設定も、ページ上のセルの位置から読み戻します（用紙サイズ、向き、余白、拡大縮小、水平方向の中央揃え、印刷タイトルとして繰り返す行）。そのため同じページ割りで印刷されます。それ以外のページは、列と行が絵に合わせて決まるシートになります。テキストはセルに（複数のセルにまたがる行は結合）、塗りだけの四角形はセルの塗りに、水平・垂直のまっすぐな線は罫線に、そのほかの図形・線・画像と、それに重なるテキスト・回転したテキスト・複数のスタイルが混じるテキストは、セルに固定した図形・画像・テキストボックスになります。用紙はページの大きさで、1 ページに収め、ページ全体を印刷範囲にします。Excel の上限（1 行 409 pt、1 列 1785 px）より大きい間隔は複数の行・列に分けるので、ページの大きさは変わりません。こうしたシートでは Excel の目盛線を隠します。図形のグラデーションはそのまま残ります | それ以外のページで対応していない要素は、それぞれセルの上の画像に。ワークシート上の図形は、セルの上に重ねた画像に |
| `.drawio` | 四角形、角丸四角形、楕円を draw.io の図形に、そのほかの輪郭をインラインステンシルで描く図形に、中央揃えのテキストを下にある図形のラベルに、線と曲線を触れている図形につながったコネクタに（曲線は、draw.io 自身の曲線コネクタが 1 ピクセル以内でなぞるように waypoint を決めます）、絵のグループを draw.io のグループに、ドロップシャドウと、draw.io が図形の下に描く平らな影のコピーを draw.io の影に、角の丸い経路を角を waypoint にした丸い経路に、線端の印を形と大きさの合う draw.io の線端（塗りの矢印、開いた矢印、点、ひし形）に、画像の塗りを形に切り抜いた画像のセルに | 画像と、対応していない要素は画像のセルに。図のソースを持つページは、`--editable` なしのときと同じくソースから復元されます |

これは描かれた絵の読み取りで、絵の元になったファイルの読み取りではありません。位置、フォント、改行は近似で、元のアプリのスタイル、レイアウト、表、グラフ、数式は戻りません。PowerPoint のネイティブの表も、格子に描かれたセルから組み立て直したもので、元の表のスタイルは持ちません。警告と、`--json` のレポートの `editable` には、組み立て直した数と、画像のまま残ったすべての要素がその理由とともに載ります。PowerPoint への出力ではネイティブの表の数（`tables`。そのセルは `cells` に数えます）、Word への出力では、ベクターの絵がテキストの背面の 1 枚の画像になったページの数（`background_pictures`）も載り、画像のまま残ったものが何もないときはそう書かれます。draw.io のページやワークシートの印刷範囲のように、ページ全体を置くだけのグループはグループにしません。クリック 1 回でページ全体が選ばれないようにするためです。影の色、不透明度、ずれは保ちますが、ぼかし方はアプリごとに違うので、柔らかさは近似です。ヘッダー、フッター、印刷範囲のように、ページに跡を残さない印刷設定は戻りません。曲線で描いた印のように、どの出力にもない形の線端は三角になり、レポートにそう書きます。draw.io はグラデーションをすべて線形で描き、Word ではグラデーションと回転したテキストが文字の後ろの画像に残ります。draw.io 自身が HTML ラベル付きで書き出した SVG はラベルを `foreignObject` で持つため、`reverse` はアクティブコンテンツとして受け付けません。ほかの出力形式に `--editable` を付けるとエラーになります。

docsvg 自身で読み戻すと、`samples/source/` の各サンプルは同じ形式への往復でピクセルの 1.3 % 以内に収まります。スライドは 0.0 %、作業範囲記述書は 0.04 %、ブックは 0.2 %、図は 1.3 % です。図の 3 ページ目は、SVG に記録されないテキストセルの枠で切り取られるためです。作業範囲記述書を PowerPoint に変えると、4 つの表がネイティブの表になり、ピクセル差は 1.4 % です。表のテキストが Word の描く位置より 0.7 pt 下がるためです。ほかのサンプルを Word と Excel に変えた場合も、すべての単語が同じ大きさで、ページの 0.1 % 以内の位置に戻ります。ピクセル差は Word で 1 % 以下、Excel で最大 2.2 % です。Excel の差はおもに、列と行が整数ピクセルのためにテキストが最大半ピクセル動くことによるものです。ワークシートでなかったページから作ったシートには数式も名前付きのスタイルもなく、その格子は絵に合わせたもので、元の文書にあった表ではありません。draw.io のページは絵に合わせて切り取られますが、その切り取りを合わせると、Graphviz、PlantUML、BPMN のサンプルはピクセルの 0.9 % 以内で戻ります。`tests/reverse_roundtrip.rs` が形式ごとの上限を確かめます。

## SVG を整理・縮小・圧縮する {#transform}

```bash
docsvg transform page-0001.svg --output small.svg --minify --precision 2 --remove-metadata
docsvg transform logo.svg --output logo-dark.svg --monochrome "#e5e7eb"
docsvg transform chart.svg --output chart-fluid.svg --responsive
docsvg transform page-0001.svg --output page-0001.svgz      # gzip it
docsvg transform page-0001.svgz --output page-0001.svg      # and back
cat input.svg | docsvg transform - --output - --minify > out.svg
```

> [!NOTE]
> 出力ファイル名のほかにオプションを指定しなければ、`transform` は SVG と SVGZ を切り替えるだけで、SVG 自体はバイト単位で同じまま残します。

`docsvg` が書くページは最初から詰めて書かれているので、`--minify` で減るのは主にインデントです。パスデータは同じ形を描くいちばん短い命令で書きます。相対と絶対の短いほうを選び、水平・垂直の線は `H` と `V` にし、続く同じ命令の文字は省きます。`stroke-width="1"` や `fill-opacity="1"` のような既定値の属性と、何も変えない transform は書きません。1 つのテキストの文字位置は 1 つの `x` リストにまとめます。描画結果は同じで、テキストは選択できるまま、id、`data-*` 属性、レイヤー、埋め込んだ draw.io のソースも残ります。ほかのプログラムが作った SVG には `transform` はこの書き方を当てはめません。パスデータが変わるのは `--precision` と `--clean-paths` を指定したときだけです。クリップは、間に何もなければクリップする要素自身に付け、PDF のパスの上下反転は各パスの `matrix(1 0 0 -1 …)` ではなく座標そのものに入れます。図のなかで繰り返すアイコンのように、1 ページに 2 回以上出てくる画像は `<defs>` に 1 回だけ書き、各コピーはそれぞれの id と `data-*` 属性を持つ `<use>` になります。ページの文字の多くが使うフォントファミリーとサイズはルートの `<svg>` に 1 回だけ書き、`xml:space="preserve"` は付けないと空白が変わる文字にだけ付けます。

`--style-classes` はさらに詰めます。繰り返し使われる `fill`・`stroke`・フォントの属性の組をそれぞれ `<style>` の規則 1 つにまとめ、要素には代わりに `class` を付けます。

```bash
docsvg transform sheet.svg --output sheet-small.svg --style-classes
```

描画は同じです。圧縮しない大きさが効く場面、たとえばプロンプトに入れる SVG や gzip なしで配信するファイルで使ってください。ワークシートや図はおよそ 5 分の 1 小さくなります。gzip 後に効くのは大きく繰り返しの多いページだけです（1 万行のワークシートや密な図で約 6 %）。小さなページでは gzip がもともと繰り返しを見つけるので、スタイルシートの分だけ少し大きくなります。既定ではオフです。CSS ではなく `fill="…"` などの属性を読むツールでは、`docsvg reverse` の通常の読み込みも含めて、このスタイルが失われます。すでに `<style>` 要素、`class` 属性、アニメーションを持つ SVG はそのまま残します。

## 変換結果をライブラリに保存する {#library}

`docsvg library add report.pdf` は、指定したフォルダではなく個人用のライブラリに変換し、同じファイルを同じ設定で変換し直すときはその結果を再利用します。あとから `docsvg library list`、`find`、`path` でエントリーとページを探せます。[変換結果を保存して参照する](library.md)を見てください。

## AI 向けにページを用意する {#ai}

| コマンド | すること |
|---|---|
| `docsvg prompt FILE [--mode text\|both\|svg\|outline] [--pages 1,3-5] [--max-tokens N] [--format xml\|markdown\|json] [--keep-audio]` | ページをプロンプトに入れられる形で書き出す。読む順の位置付きテキスト、縮小した SVG、またはその両方を、推定トークン予算の範囲で。動きや音をコードで持つファイルには media の行が付き、音声の係数は `--keep-audio` を付けない限り省く。`--mode outline` は絵の代わりに、文字と id を持つ部品とその箱を送る。 |
| `docsvg check FILE.svg [--png FILE.png] [--json] [--reference IMAGE] [--before SVG] [--at SECONDS]` | 人やモデルが書いた SVG を確認する。マークアップ、スクリプトと外部参照、ページ外の図形、箱からはみ出す文字や重なる文字。指摘があれば終了コード 1。コードとして持つ動きの長さと音の量も示し、音声の窓を確かめ、そうしたファイルは `--at 秒`（指定がなければ最初）の状態で描き、音をデコードして音のない字幕を見つけ、埋め込みメディア、名乗る形式と違う画像、DOCTYPE のエンティティを報告する。`--reference 画像 [--diff ファイル]` は絵と比べて採点する（画素・構造・輪郭・トークン数）。`--before SVG [--allow ID]` は編集で変わったものを id ごとに示し、`--allow` 以外の変更を報告する。`--protect [--approve X,Y,W,H]` は両方を描き、承認した長方形の外で変わった画素を数える。 |
| `docsvg media FILE.svg [--wav FILE.wav] [--no-background] [--frames DIR] [--at 秒,秒…\|--every 秒] [--json]` | 動きと音をコードで持つ SVG（Qwen-SVG 形式）を、スクリプトを実行せずに再生する。字幕とその秒数、音が聞こえる区間、デコードした音の WAV、指定した秒の PNG のコマ。[コードとしてのメディア](ai.md#media-playback)を参照。 |
| `docsvg motion validate\|frames\|export\|sample\|draft\|schema 素材.svg モーション.json` | 静止 SVG に編集できる動きを付ける。モーション文書を素材と照合し（解決しない ID を挙げる）、PNG のコマを描き、1 つの状態をアニメーション SVG か Lottie に書き出して、落とした効果を報告する。[SVG 素材のモーション](motion.md)を参照。 |
| `docsvg motion read\|findings 素材.svg [モーション.json]` | 動く SVG をエンコードせずに動画として読ませる。`--metadata`、または `[--start, --end)` を 1/`--fps` 秒ごとに `--size`・`--crop` で描いたコマ、区間の音の WAV、`read.json`。`findings` はモデルの時刻付きの指摘を注釈として保存し、版が違えば適用しない。[SVG のモーションを動画としてモデルに見せる](video-read.md)を参照。 |
| `docsvg robotlog topics\|read\|findings\|deviations\|schema 記録.mcap` | ROS 2 の記録を ROS なしで読む。求めた秒に最も近い記録済みのフレームを、時刻のずれとロボットの位置を付けて返し、モデルの時刻付きの所見を校正した平面図の注釈にする。`deviations` は図面との違いを、レーザーで確かめられた場所に置く。[ロボットの記録を平面図に置く](robotlog.md)を参照。 |
| `docsvg spatial map\|verify\|locate\|overlay\|update\|schema` | 校正した平面図を Nav2 の地図にし、読み戻して元の要素までたどる。`update` は人が承認した違いから新しい地図の案を作る。[平面図からロボットの地図へ](spatial.md)と[巡回の記録から地図の更新案を作る](map-updates.md)を参照。 |
| `docsvg layered validate\|preview\|edit\|extract\|export\|import\|review\|evaluate\|schema 文書.json` | 1 枚の画像から作るレイヤー素材。レイヤー文書を検査し、元画像と並べて表示し、レイヤーの移動・非表示・再配色・文字の差し替えを行い、部品を 1 つ取り出し、SVG・PNG・Office に書き出して画像のまま残るレイヤーを報告する。[画像から作るレイヤー素材](layered.md)を参照。 |
| `docsvg simtest bind\|check\|run\|evaluate\|adapters\|schema 契約.json` | 図面から作るシミュレーションテスト。領域・進入禁止域・目標・経路を図面の revision 付きで SVG 要素に結び付け、単位・座標枠・calibration の不一致、古い図面、未対応の入力を実行前に拒否し（終了コード 3）、内蔵の疑似運動学アダプターで実行するか記録済みトレースを判定して、結果を図面に重ねる。[図面からのシミュレーションテスト](simtest.md)を参照。 |
| `docsvg counterexample check\|generate\|replay\|schema 仕様.json` | 図面からの反例生成。simtest の場面の棚の間隔・物体の位置・開始位置・センサーの欠落・ノイズ・遅延・速度を変え、単位・座標枠・calibration・revision の不一致、欠けた asset、未対応の物性を生成前に拒否し（終了コード 3）、有効なケースを内蔵の疑似アダプターで実行し、pass・fail・invalid・excluded・incomplete を数え、失敗を境界まで縮小し、SVG オーバーレイ付きのデータセットを書きます。`replay` は記録したトレースを判定し直します。[図面からの反例生成](counterexample.md)を参照。 |
| `docsvg failure context\|test\|differences\|schema 仕様.json` | 記録された走行が失敗した理由についてのモデルの仮説を、反例仕様の変数を一つずつ変えて試し、再現した・再現しない・表せない・試せなかった、に分けます。原因とは断定しません。再現したものは同じ秒の記録フレームと並べます。仕様や回答を拒否したときの終了コードは 3 です。[失敗の仮説を試す](failure-hypotheses.md)を参照 |
| `docsvg demonstration context\|draft\|schema 設定.json` | 人の実演の録画からモデルが読み取った手順で、作業カードと行動スケッチの下書きを作ります。引用はすべて文書で引き直し、上限を超える手順や立入禁止の領域にかかる手順は理由を付けて退け、確かめられない手順は安全保留で止めます。人が承認するまで実行できません。設定や回答を拒否したときの終了コードは 3 です。[実演から作業カードの下書きを作る](demonstrations.md)を参照 |
| `docsvg scout list\|run\|context\|draft\|schema 一覧.json` | URL、SHA-256、ライセンスで挙げた公開ファイルから、変換の不具合を探します。ファイルごとに別のプロセスで上限の中で変換し、異常終了、時間切れ、多すぎる警告、文字の欠落、白紙を記録します。モデルの Issue 下書きは、作り物の小さなファイルで同じ症状が出たものだけを残します。ダウンロードも起票もしません。残りがあれば終了コード 1、入力を拒否したときは 3 です。[公開資料で変換の不具合を探す](scout.md)を参照 |
| `docsvg motion fit context\|round\|schema 素材 [モーション]` | モデルが提案したキーフレームで、モーションを参考動画に近づけます。動画のフレームと同じ秒の SVG を描き、絵または要素の位置で差を測り、差の大きい秒を返します。差が目標に収まるか、良くならなくなるまで繰り返します。終了コードが 0 になるのは目標に収まったときだけです。[参考動画に SVG の動きを合わせる](motion-fit.md)を参照 |
| `docsvg labelled scenes\|prepare\|collect\|agreement\|schema` | 図面からロボットの認識用に正解ラベル付き画像を作ります。配置を一つずつ変えた場面とマスクを手元の画像生成モデル向けに書き出し、検品役に伝える内容を作り、合格した画像だけをデータセットにします。モデルと人の検品の一致率も出します。[図面からロボット用の正解ラベル付き画像を作る](labelled-images.md)を参照 |
| `docsvg redraw lines\|context\|judge\|schema` | ペンプロッタが描き損じた線だけを描き直します。層に分けた絵から線の層を取り出し、描き上がりの写真を作業計画に重ね、モデルの指摘を写真の画素で確かめ、裏付けのあった線だけを `docsvg work gcode` で描き直すための記録を書き出します。描き直す線がなければ終了コードは 1 です。[描き損じた線だけを描き直す](redraw.md)を参照 |
| `docsvg trace index\|query\|overlay\|import\|adapters\|schema セッション.json` | 図面の要素とファームウェアのトレース：1 回の実行の SVG 要素・動作ログ・命令トレースを結び（作業 ID の一致を先に、次に範囲を限った時間窓。曖昧なものは選ばない）、別の実行・図面 revision・calibration・ビルドは拒否し（終了コード 3）、要素・作業・時刻・アドレス・関数・行の問い合わせに答え、動作を図面に重ねて描きます。[図面の要素とファームウェアのトレース](firmware-trace.md)を参照。 |
| `docsvg kernel-eval kernels\|run\|import\|compare\|table\|schema` | kernel の品質とコスト。図形処理 kernel (曲線の分割、単純化、パス圧縮、描画) を SVG のケースでパラメーターを振って実行し、物理単位で独立した基準と比べ、コスト (抽象命令数、点、バイト、ピクセル) を数え、`report.json` と `pareto.svg` を書く。外部計測トレースの取り込みと、品質優先の候補 kernel の比較も行う。拒否は終了コード 3。[kernel の品質とコスト](kernel-eval.md)を見てください |
| `docsvg sketch validate\|render\|import\|patch\|project\|resolve\|encode\|decode\|replay\|metrics\|profile\|schema スケッチ.json` | ロボット方策向けのアクションスケッチ：一つの観測の上の矩形・点・矢印・経路・回転の手がかりを ID・版・由来とともに扱う。コード付きで検査し、編集用オーバーレイと方策用画像を描き、手で直した SVG をパッチとして読み戻し、パッチはその版にだけ適用し、座標を表示・デバイス・ページへ投影し、渡されたキャリブレーションで位置ごとの状態付きで解決し、記録された応答に対して Action-Sketcher の回答形式を符号化・復号し、記録を再生する。モデルやロボットは使わない。[ロボット方策向けのアクションスケッチ](action-sketches.md)を参照。 |
| `docsvg workspace init\|apply\|query\|render\|replay\|fork\|run\|schema` | 推論のための視覚ワークスペース。型付きの幾何操作を revision の上で適用し（古い revision への呼び出しは競合、終了コード 3）、重なり・余白・距離・角度を exactness 付きで計測し、切り抜いた SVG か PNG を描き、ログを再現する。[視覚ワークスペース](workspace.md)を参照。 |
| `docsvg condition export FILE.svg --output DIR [--select IDS] [--region NAME=X,Y,W,H] [--protect IDS] [--size WxH]` と `docsvg condition composite IMAGE --conditions DIR --output FILE.png [--fit contain\|cover\|stretch]` | SVG のレイアウトを画像生成モデル向けの輪郭・マスク・ID マスク画像として描き、生成結果の上に保護した文字とロゴを戻す。[レイアウトを画像生成の条件にする](conditions.md)を見てください。 |
| `docsvg mcp [--root DIR] [--library DIR]` | 変換、読み取り、確認、描画、ライブラリ検索を MCP で AI エージェントに提供する |
| `docsvg mcp --transport http`, `--transport responses` | オプトイン。同じツールを `127.0.0.1` の Streamable HTTP（ベアラートークン必須）で、または OpenAI Responses API を呼ぶアプリ向けの関数ツールとして提供する。[Responses API](responses-api.md) を参照 |

例は [AI プロンプト向けの SVG](ai.md) に、エージェントの接続は[インストール](installation.md#mcp)にあります。

## ほかのツールから使う {#integrations}

| ツール | 使い方 |
|---|---|
| Makefile | `preview/%: documents/%.pdf ; docsvg $< --output $@` |
| GitHub Actions | `uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main`。[CI と GitHub Actions](ci.md) を参照 |
| GitHub CLI | `./scripts/install-gh-extension.sh` の実行後に `gh docsvg convert report.pdf --output preview/report` |
| AI アシスタント | Claude Code と Codex のプラグインが `docsvg` を呼び出し、`docsvg mcp` はどの MCP クライアントにも提供します。[AI プロンプト向けの SVG](ai.md) を参照 |

## よくあるエラー {#errors}

| `Caused by:` の行の始まり | 原因と対処 |
|---|---|
| `invalid input: output directory must be empty` | フォルダにすでにファイルがあります。新しいフォルダを使うか、このフォルダを空にしてください。 |
| `unsupported input` | フォーマットを判別できませんでした。拡張子を確認するか、`docsvg formats <extension>` を実行してください。 |
| `safety limit exceeded` | ファイルが上限を超えています。メッセージにどの上限かが書かれています。上げるのは、そのファイルを信頼できる場合だけにしてください。 |
| `I/O error` | 入力が存在しないか、フォルダに書き込めません。 |

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **出力フォルダは新しいものか空のものにする。** docsvg はファイルを上書きも削除もしません。フォルダに何か入っていれば、書き込む前に `invalid input: output directory must be empty` で停止します。

> [!WARNING]
> **1 回の実行で入力は 1 つ。** 複数のファイルを変換するには、[多数のファイルを変換する](#batch)のように、それぞれに出力フォルダを用意してループします。

> [!WARNING]
> **安全のための上限を上げても解決にはならない。** `--max-input-mib`、`--max-entry-mib`、`--max-xml-events` は、大きすぎるファイルや悪意のあるファイルを止めます。信頼できないアップロードに対しては値を下げ、上げるのは信頼できるファイルのときだけにしてください。

> [!WARNING]
> **`--outline-embedded-pdf-text` はテキストを図形にする。** PDF のページはまったく同じ見た目になり、Word ファイルでは埋め込みフォントの文字が元の形になりますが、テキストは選択できなくなります。フォントのライセンスがこれを許しているか確認してください。

> [!WARNING]
> **`reverse` は Office 文書を再構築しない。** PowerPoint、Word、Excel の出力では、各ページはベクター画像になります。元のレイアウト、段落、数式は再構築されません。[SVG を別のフォーマットに書き戻す](#reverse)を見てください。

## 関連ページ {#related}

- [リファレンス: コマンドライン](https://ryusui-hiro.github.io/document-svg/reference.html#cli): すべてのオプションとそのデフォルト値。
- [変換レポートの読み方](reports.md): `conversion.json` と `--json` の中身。
- [CI と GitHub Actions](ci.md): ワークフローで docsvg を実行し、変更された文書をプレビューします。
- [画像を SVG に](images.md): 写真やスキャン画像のトレースのオプション。
