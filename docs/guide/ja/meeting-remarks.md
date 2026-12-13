# 会議録画の指摘を注釈にする

設計レビューや稟議では、画面共有した資料への指摘（「この合計はおかしい」「3 ページ目の矢印が逆」）が口頭で出て、議事録には残っても該当するページには残りません。`docsvg annotate import-remarks` は、録画からモデルが拾った指摘の候補を資料の注釈にします（issue [#436](https://github.com/ryusui-hiro/document-svg/issues/436)）。モデルは聞いて見るだけで、ページと位置は docsvg が決めます。

ページは録画のフレームと各ページの描画を比べて決め、位置は指摘が引用した文字列をそのページの中で探して決めます。モデルが申告したページ番号はそれと照らし合わせるだけなので、自信のある誤ったページ番号で注釈が動くことはありません。注釈はすべて人の確認が要る提案（`needs_review`）で、誰かが判断するまで「未確認」として描かれます。フレームと引用で確かめられない指摘は、理由を付けて「位置の決まらない指摘」として残します。docsvg はモデルを呼ばず、どこにも送らず、録画を保存しません。

## はじめる前に {#before}

- 2.3.0 より新しい docsvg、またはリポジトリのチェックアウト。[インストール](installation.md)を参照。
- docsvg が読んだ形の資料：`docsvg manifest --output` が書いたフォルダーか、元のファイル（[アンカーと注釈](annotations.md)を参照）。
- 確かめたい時刻の録画の静止画（PNG か JPEG）と、それを並べたフレーム一覧（後述）。docsvg は動画をデコードしません。静止画はお使いの道具で切り出してください。「録画」が動く SVG のときは、[`docsvg motion read`](video-read.md) の出力フォルダーをそのままフレーム一覧として使えます。
- `schemas/1.0/meeting-remarks.schema.json` の形をしたモデルの指摘候補 JSON（`docsvg annotate import-remarks --schema` で出力）。どう作るかは利用者に任されます。録画をモデルに送るのは、送ると決めたときだけ、組織が認める範囲でだけにしてください。
- リポジトリの合成 fixture `tests/fixtures/meeting-remarks/`（`scripts/generate-meeting-remarks-fixtures.py` が書く）：draw.io で作った架空の 3 ページの稟議資料、その前の版、2 ページ目と 3 ページ目がほぼ同じ資料、フェイクのモデル応答。フレームは `tests/meeting_remarks.rs` がページから描きます。

## 指摘を取り込む {#quick}

<!-- tabs -->
### コマンドライン

```bash
# モデルに渡すスキーマ（Structured Outputs の strict 向け）
docsvg annotate import-remarks --schema > meeting-remarks.schema.json

# ページと位置を決め、注釈・レポート・重ね描きを書く
docsvg annotate import-remarks remarks.json --frames frames.json \
  --manifest anchors/deck/manifest.json \
  --output remarks-annotations.json --report remarks-report.json --overlay remarks-overlay

# セッションのレビュー待ちに入れ、人が承認・却下する
docsvg session open --manifest anchors/deck/manifest.json \
  --session-id s-review --level review --output s-review.json
docsvg annotate import-remarks remarks.json --frames frames.json \
  --manifest anchors/deck/manifest.json --session s-review.json --commands queue.json
docsvg session replay s-review.json queue.json \
  --manifest anchors/deck/manifest.json --output s-review.json
```

### Rust

```rust
use document_svg::sdk::{self, remarks, IndexOptions};

let document = sdk::index_path("deck.drawio".as_ref(), &Default::default(), IndexOptions {
    include_svg: true,
    ..IndexOptions::default()
})?;
let svgs: Vec<_> = document.pages.iter().map(|p| p.svg.clone().map(String::into_bytes)).collect();
let pages = remarks::page_images(&document.manifest, &svgs).map_err(anyhow::Error::msg)?;
let candidates: remarks::RemarkCandidates = serde_json::from_slice(&std::fs::read("remarks.json")?)?;
let frames = vec![remarks::RecordingFrame {
    seconds: 55.0,
    image: image::open("frame-055.png")?.to_rgba8(),
    sha256: "…".into(), // PNG ファイルの SHA-256
    crop: None,
}];
let report = remarks::import_remarks(&candidates, &document.manifest, &document.indexes(),
                                     &pages, &frames, &candidates.recording.sha256,
                                     &remarks::ImportOptions::default());
for placed in &report.annotated {
    println!("{} on {} at {:?}", placed.remark_id, placed.page_id, placed.document_text);
}
```
<!-- /tabs -->

フレーム一覧は、録画を SHA-256 で、静止画をその秒数と一覧のフォルダーからの相対パスで示します：

```json
{
  "schema": "document-svg/recording-frames",
  "schemaVersion": "1.0",
  "recordingSha256": "4c2185cea6bbe306…",
  "frames": [
    {"seconds": 55, "path": "frames/frame-055.png"},
    {"seconds": 135, "path": "frames/frame-135.png", "crop": [45, 159, 704, 402]}
  ]
}
```

fixture（フレームはテストが描いたもの）では次のように出力します（抜粋）：

```text
frame 55 s: matched page-0002 (page-0002 0.9453, page-0001 0.4559)
frame 125 s: no_match (page-0002 0.343, page-0001 0.3391)
annotated r-total on page-0002 at "3,448,000 円"
annotated r-claim-mismatch on page-0002 at "配線工事"; the model said page 3; the frame(s) at 62 s show page-0002
unplaced r-not-on-page (quote_not_found): the frames show page-0002; "保守契約" was not found in the indexed text at any normalisation level
unplaced r-no-page (page_not_found): the model named page 7 and the document has 3 page(s); the remark is kept for a person rather than placed by the frames alone
unplaced r-old (stale_revision): made on revision 1e83960e… of the document, which is now 6fae2d52…; import it against that revision, then carry the annotations over with docsvg annotate reanchor
5 of 14 remark(s) annotated on doc-6fae2d52b28e4a84 (2 flagged), 9 kept without a place; 17 frame(s). Every annotation needs a person's review.
```

終了ステータスは、すべての指摘が注釈になったとき 0、位置の決まらない指摘が残ったとき・候補が拒否されたとき・ファイルを読めなかったときは 1 です。

## 指摘の候補 {#candidates}

すべてのフィールドが必須で、省けるものは `null` にするので、スキーマを Structured Outputs の strict モードに渡せます。`document`・`recording`・`origin` はモデルではなくアプリが埋めます。

| フィールド | 中身 |
| --- | --- |
| `document.revision` | 会議で映した資料の `sourceSha256`。`documentId` は `null` でもよい |
| `recording.sha256` | 録画ファイルの SHA-256。`--recording FILE` を渡すとファイルと照合する（ハッシュを取るために読むだけ） |
| `origin` | `provider`・`model`・`runId`・`promptVersion`。すべての注釈に写す |
| `remarks[].startSeconds`・`endSeconds` | 録画の時刻範囲（先頭からの秒） |
| `remarks[].summary` | 発言の要約を 1 文で。書き起こしではない |
| `remarks[].quote` | 指摘が指しているページ上の文字列をそのまま。文字を指していなければ `null` |
| `remarks[].pages` | モデルが画面に映っていたと考えるページ番号（1 から）。フレームと照らし合わせるだけ |
| `remarks[].observation` | `observed`（聞いて見た）か `inferred`（推定した）。inspection recipe の external ステップと同じ記録の仕方 |
| `remarks[].revision` | 指摘が `document.revision` 以外の版についてのとき、その版 |
| `remarks[].confidence` | モデルの値のまま。変えず、確率としては読まない |

形の目安になるプロンプト（ここではモデルを動かしていません）：

```text
Watch the recording of a review of the attached deck. List every remark about
the deck: when it was made (start and end seconds), what was said in one
sentence, the exact words on the slide it points at (copy them, or null),
which page numbers were on screen, and whether you heard and saw it
(observed) or concluded it (inferred). Do not transcribe the meeting.
```

## ページの決め方 {#pages}

すべてのフレームをすべてのページと比べます。画面共有ではページが縮小され余白付きで（ときには話者の映像と並んで）映るので、まずフレームを切り出します。渡した `crop` があればそれで、なければ四隅の色と違う部分を囲む矩形で切ります。両方を白の上に描き、長い辺を 256 ピクセルに縮め、`render_svg` が参照画像に対して返す構造（SSIM）とエッジの得点の平均を取ります。ページ全体と、ページを中身で切ったものの良いほうを得点にします。

| フレームの判定 | 条件 |
| --- | --- |
| `matched` | 1 つのページが `--min-score`（既定 0.7）以上で、それを超える他のどのページよりも `--min-margin`（既定 0.05）以上高い |
| `ambiguous` | `--min-score` 以上のページが 2 つ以上、互いに `--min-margin` 未満の差。どれも選ばない |
| `no_match` | どのページも `--min-score` に届かない |

指摘は `startSeconds - --slack` から `endSeconds + --slack`（既定 0）までのフレームを見ます。それが 1 つのページを示せばそのページに決まり、曖昧なフレームがあるか、フレームごとに違うページを示すときは、候補を付けて `ambiguous_page` として保留します。fixture では、フレーム幅の 55〜90 % で描いたページが自分自身に 0.93〜0.998、資料の他のページには最大 0.61、ページの映っていないデスクトップには最大 0.35 で、ほぼ同じ 2 ページの差は 0.002 でした。既定値はこの数字だけから決めています。

モデルが申告したページ番号とフレームが示すページが違うときも、注釈はフレームが示すページに付け、レポートとレビュー履歴に `page_claim_mismatch` のフラグを残します。資料にないページ番号を申告した指摘は、そこで止めます。

## 位置の決まらない指摘 {#unplaced}

| `reason` | 条件 |
| --- | --- |
| `invalid`・`duplicate_id`・`outside_recording` | id や要約がない、時刻が逆、同じ id が 2 回、`durationSeconds` を超える |
| `stale_revision` | 別の版の資料についての指摘。その版に対して取り込み、`docsvg annotate reanchor` で持ち越す |
| `page_not_found` | 資料にないページをモデルが申告した |
| `no_frame` | 指摘の時刻にフレームがない。ページをモデルの申告だけでは決めない |
| `frame_unmatched` | その時刻のフレームにこの版のページが映っていない（別のウィンドウ、別の版） |
| `ambiguous_page` | フレームでページを見分けられない、またはフレームごとに違うページ。`candidates` に候補 |
| `no_quote` | ページは決まったが、指摘が何も引用していない。`pageId` にそのページ |
| `quote_not_found`・`quote_not_on_page`・`quote_ambiguous` | 引用がどのページにもない、別のページにある（`foundOn`）、ページに 2 回以上ある。[根拠つき回答](grounded-answers.md#normalization)と同じ探し方（完全一致・空白・NFKC・ハイフネーション） |

レポート（`schemas/1.0/meeting-remarks-report.schema.json`）は、位置の決まらない指摘をそれぞれ要約・引用・時刻・見たフレームとともに残し、各フレームの全ページへの得点も残します。

## 注釈 {#annotations}

注釈は決まったページを、`TextQuoteSelector`（資料自身の文字列と前後の文脈）と `TextPositionSelector` で指します。`origin` は `ai` で、provider・model・run id・prompt version、モデルの `confidence` をそのまま持ち、根拠（evidence）は次のとおりです：

```json
{"kind": "media_time_range", "mediaSha256": "4c2185cea6bbe306…",
 "startSeconds": 52, "endSeconds": 58,
 "note": "the stretch of the recording the model gave for this remark; …"}
```

続いて、ページを決めたフレームごとの `frame`（秒・ハッシュ・得点）と、見つかった `text` が並びます。`media_time_range` は `schemas/1.0/annotation.schema.json` に足した根拠の種類で、`docsvg annotate validate` はハッシュと時刻があることを確かめます。録画・フレーム・書き起こしはサイドカーに書きません。`--into SIDECAR` は、同じ版の既存のサイドカーに、人が作ったものや判断したものを上書きせずに注釈を足します。

注釈はすべて `needs_review` です。既定の描画（`docsvg annotate overlay`、`draw_annotations`、`--overlay`）では、誰も判断していない注釈は破線で、ラベルの末尾に `(unconfirmed)` が付き、グループに `data-review-status` が付きます。レビューの状態を持たない COCO と YOLO の書き出しは、未確認の注釈を警告で示します。人は[セッション](sessions.md)で承認・却下し、資料の次の版には `docsvg annotate reanchor` で持ち越します。

## 未確認の点 {#unverified}

モデルは動かしておらず、実際の録画も使っていません。次の点は確かめていません：

- 動画を読むモデルが受け付ける録画の長さと大きさ（提供元の資料にあるのは画像や音声ごとの上限で、録画全体の上限ではない）。
- 動画の読み取り（例：GPT-6.3 Astra の `video_read`）と Structured Outputs を同じリクエストで使えるか。
- モデルが話者をどこまで聞き分けるか、時刻がどこまで正確か。
- 実際の画面共有で類似度が足りるか：動画の圧縮、カーソル、アプリのツールバー、スライドの切り替えやアニメーションは合成フレームに入っておらず、しきい値はそれだけで決めている。
- 録画を外部の API に送ってよいかは組織の決まりによる。docsvg は何も送らない。送るのは人が明示的に実行したときだけにする。

## 注意点 {#pitfalls}

> [!WARNING]
> 注釈が言うのは「指摘の時刻のフレームにそのページが映り、引用した文字列がそのページにある」ということだけです。モデルが指摘を正しく聞き取ったことも、指摘が正しいことも言いません。すべて確認してください。

> [!WARNING]
> スライドの横に話者の映像やツールバー、別のウィンドウが映ったフレームは、四隅と違う部分すべてを囲んで切るため、どのページにも合いません。そのフレームには `crop` を渡してください。

> [!WARNING]
> よく似た 2 ページは、フレームをいくつ渡しても `ambiguous` のままです。docsvg は引用でどちらかを選びません。資料の側で見分けがつくようにするか、その指摘は手で付けてください。

> [!WARNING]
> `--min-margin` や `--min-score` を下げると、保留していた指摘が当て推量で注釈になります。自分の録画でレポートの得点を見てから変えてください。

## 関連ページ {#related}

- [アンカーと注釈](annotations.md)：サイドカー、セレクター、重ね描き、再アンカー。
- [注釈セッション](sessions.md)：人が提案を承認・却下する場所。
- [根拠つき回答の検証](grounded-answers.md)：文字列を探すときの引用の正規化。
- [SVG のモーションを動画としてモデルに見せる](video-read.md)：動画を読むモデルに、動く SVG のフレームを渡す。
- [機能の一覧](capabilities.md)：各ランタイムの `meeting_remarks` 操作。
