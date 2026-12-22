# 公開資料で変換の不具合を探す

`docsvg scout` は公開されたファイルを順に変換し、おかしなところを記録します。それをモデルが読んで書いた Issue の下書きのうち、作り物の小さなファイルで同じ症状が出たものだけを残します。

変換の不具合の多くは、誰かが自分の資料を変換して初めて見つかります。これを先に探します。公開ファイルの一覧を用意すれば、docsvg が決めた上限の中で一晩かけて試し、どれが不具合らしいかは手元で動かすモデルが判断します。公開ファイルはキャッシュから出ません。docsvg はダウンロードもモデルの呼び出しも、Issue の起票もしません。

## 始める前に {#before}

- 自分で書いた一覧（コーパス）。URL、SHA-256、ライセンスだけを書き、ファイルそのものは入れません。
- リポジトリの外に置くキャッシュ用のフォルダー。ファイル名は `SHA256.形式` です。リポジトリの `scripts/fetch-scout-corpus.py` が https で取得し、ハッシュが一覧と合うものだけを残します。別のツールで置いてもかまいません。
- インターネットのファイルを開いてもよいコンピューター。

```json
{"schema": "document-svg/scout-corpus", "schema_version": "1.0",
 "files": [
   {"id": "r-17", "url": "https://example.org/data/budget.xlsx",
    "sha256": "…64 hex digits…", "license": "CC-BY-4.0", "format": "xlsx",
    "expects": ["text", "ink"]}
 ]}
```

ライセンスが不明なファイルは受け付けません。`expects` には、ファイルにあると分かっているものを書きます。`text` は文字、`ink` は全ページに何か描かれていることです。書いておかないと、文字の欠落や白紙のページには気づけません。

## 変換する {#run}

```bash
python3 scripts/fetch-scout-corpus.py corpus.json --cache ~/.cache/docsvg-scout
docsvg scout run corpus.json --cache ~/.cache/docsvg-scout \
  --max-files 200 --max-seconds 28800 --output record.json
```

```text
many_warnings r-17.1 x24: drawio shape '…' comes from a shape library; …
blank_page r-31.1 x2
200 files in 912.4 s, 2 suspicious, 41 untried; stopped: max_files
```

ファイルごとに別のプロセスで変換します。異常終了や停止も一つの信号として記録し、次のファイルに進みます。

| 信号 | 起きたこと |
|---|---|
| `crashed` | 結果を出さずにプロセスが終わった。パニックなら、そのソースファイル名も残る |
| `timed_out` | `--file-seconds`（60）を超えたので終わらせた |
| `convert_failed` | docsvg がファイルを拒否した |
| `many_warnings` | 同じ種類の警告が `--many-warnings`（10）件以上出た |
| `no_text` | 文字があるはずなのに、一つも出なかった |
| `blank_page` | 最初の 10 ページの中に、一色だけのページがある |
| `unlike_reference` | 別のソフトが描いた絵と似ていない。`--min-structure`（0.6）未満 |

メッセージの中の名前、パス、数値は伏せます。記録にファイルの中の言葉は残らず、同じ症状なら別のファイルでも同じ文になります。

最後の信号を使うには、先に LibreOffice と poppler で Office のファイルを描いておきます。なければ、この確認だけを省きます。

```bash
python3 scripts/fetch-scout-corpus.py corpus.json --cache ~/.cache/docsvg-scout --render references
docsvg scout run corpus.json --cache ~/.cache/docsvg-scout --references references --output record.json
```

比べるのは同じ番号のページどうしです。表計算ファイルは改ページの位置がソフトによって違うことがあるので、この信号が出たら両方のページを見てください。

## Issue の下書きを作る {#draft}

```bash
docsvg scout context corpus.json record.json --output context.json
# Give context.json to your model; it answers in answer_schema
docsvg scout draft corpus.json record.json --answer answer.json \
  --cache ~/.cache/docsvg-scout --output drafts
```

```text
reproduced one-shape: its made-up file shows the same symptom
  drafts/issues/one-shape.md
not_reproduced no-shape: its made-up file does not show the symptom
open r-31.1: called a defect, but no draft shows it
1 of 2 drafts kept. Nothing was filed; read each one first.
```

モデルが挙げられるのは、記録にある信号とファイルだけです。docsvg が渡すのは信号と URL で、ファイルの中身は渡しません。ページの絵が要るなら、自分で渡してください。

作り物のファイルも同じ方法で変換し、同じ症状が出た下書きだけを残します。一つの症状に下書きがいくつもあれば、いちばん小さいものを残します。次のものは捨てます。

- 64 KiB を超えるファイルと、公開ファイルと形式が違うファイル。
- 公開ファイルと 256 バイト以上続けて同じ部分があるファイル。
- 文字の欠落と白紙については、出るはずの言葉を挙げていないファイル。空のファイルでも同じ症状になるためです。
- `unlike_reference` の下書き。作り物のファイルには、比べる別のソフトの絵がありません。信号は未解決として一覧に残します。

`drafts/issues/ID.md` には、症状、期待される結果、再現用のファイル、公開ファイルの URL とライセンスが入ります。モデルの文は記号を無効にしてあり、`@名前` と書かれていても誰にも通知されません。

## 上限と再開 {#limits}

```bash
docsvg scout run corpus.json --cache ~/.cache/docsvg-scout --resume record.json \
  --next r-203 --next r-88 --tokens 182000 --max-tokens 2000000 \
  --max-files 400 --output record-2.json
```

| オプション | 止まるとき |
|---|---|
| `--max-files`（100） | 試したファイルがこの数に達した |
| `--max-seconds`（3600） | この秒数がたった。途中で切られたファイルは問題ありとせず、未試行に戻す |
| `--max-tokens` | `--tokens` で伝えたトークンの合計が達した。docsvg は数えず、料金も知らない |

再開すると、前の記録の合計も上限に数えます。別のバージョンの docsvg や別の一覧の記録は受け付けません。どこまで進んだかは `stopped` と `untried` で分かります。終了コードは、すべて試せば 0、残りがあれば 1、入力を拒否したときは 3 です。

何時間も働くモデルの動作モードには、予算の上限がないことがあります。ここで上限を決め、提供元の側でも止められるようにしておいてください。

## Rust から使う {#api}

```rust
use document_svg::scout::{Exploration, explore, parse_corpus};

let corpus = parse_corpus(&bytes)?;
let record = explore(&Exploration { corpus: &corpus, program: &docsvg, limits: &limits, /* … */ })?;
println!("{}: {} files", record.stopped.name(), record.totals.files);
```

MCP のツールはありません。スキーマは `schemas/scout-*-1.0.schema.json` です。直したあとの採点には[改善の目標](improvement-goals.md)を使います。

## 確認できていないこと {#unverified}

わざと壊したものを含む作り物のファイルと、作り物の回答で確かめました。モデルは呼んでおらず、長時間の実行もしていません。

- モデルが、不具合と壊れたファイルをどれだけ見分けられるか。
- 一晩でどれだけトークンを使うか。
- 警告 10 件と 0.6 という境目が、実際のファイルに合うか。

## 注意点 {#pitfalls}

> [!WARNING]
> **信号は不具合とは限らず、信号がなくても正しいとは限りません。** 文字も絵もあり、警告も出ない間違ったページは、比べる絵がなければ気づけません。

> [!WARNING]
> **同じ症状でも、原因が同じとは限りません。** 下書きを読み、同じ Issue がないか、作り物のファイルがその形式として正しいかを確かめてください。

> [!WARNING]
> **インターネットのファイルを開きます。** docsvg が抑えるのは大きさと時間で、プロセスのメモリは抑えません。サンドボックスでもありません。信頼できない配布元なら、コンテナか仮想マシンの中で動かしてください。

> [!WARNING]
> **公開ファイルにも個人情報が入っていることがあります。** キャッシュは、リポジトリや他の人が読めるバックアップに入れないでください。

## 関連ページ {#related}

- [改善の目標とスコアカード](improvement-goals.md): 見つけた不具合の修正を採点する。
- [変換レポートの読み方](reports.md): 警告の意味。
- [AI プロンプト向けの SVG](ai.md): 一ページを絵と比べる（`docsvg check`）。
