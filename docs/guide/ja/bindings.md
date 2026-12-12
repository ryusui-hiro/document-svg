# 設備図に現場の観測を重ねる

`docsvg binding` は、設備図の計器・表示器・弁を設備と計測点に結び付け、記録された現場の観測を図面の上に表示し、どの計測点をもう一度観測すべきかを追跡します。

binding 文書には、図面のどの要素（SDK の[セレクタ](annotations.md)で探します。たいていは図面に印字された計器タグ）がどの設備のどの計測点か、単位は何か、どの範囲や状態が正常かを書きます。`binding evaluate` は観測（値や状態、取得時刻と受信時刻、画像、値の由来）を当てはめ、結び付けた要素をそれぞれの状態の色でページの上に描きます。値が無い、読めない、古い、単位を変換できない、図面上で見つからない計測点は値と区別され、再観測要求が出ます。図面が改訂されたら、`binding reanchor` が binding を新しい版へ移し、人が置き直すべきものは保留にします。

## 始める前に {#before}

- `PATH` が通った `docsvg`。[インストール](installation.md#cli)を見てください。
- docsvg が読める図面（SVG、PDF など）。SVG と PDF は変換で要素の id を保たないので、binding は計器タグの文字を `TextQuoteSelector` として要素を探します。
- 1 行に 1 件の JSON Lines で書いた観測（巡回、ヒストリアン、テストデータなど）。docsvg は読むだけで、ロボット・カメラ・読取モデルとは通信しません。

## 図面に観測を表示する {#evaluate}

```bash
docsvg binding evaluate binding.json --drawing skid-rev-a.svg \
  --observations observations.jsonl --now 2026-12-01T10:00:00Z \
  --capability gauge-photo --output state
```

```text
4 binding(s) at 2026-12-01T10:00:00Z: 1 missing, 1 ok, 1 stale, 1 unreadable; 3 re-observation request(s) ready, 0 held; drawing current; written to state
  PG-101           unreadable   unreadable (glare) (inferred)
  LG-201           stale        55 % (inferred)
  TI-301           ok           61.2 degC (device_reported)
  XV-401.position  missing      no observation (no observation)
  set aside obs-030: foreign_site
```

フォルダには次のファイルができます。

| ファイル | 内容 |
|---|---|
| `state.json` | binding ごとに、要素の位置、状態、binding の単位での値、使った観測（時刻、由来、画像、校正版）、経過時間、今の読みが使えないときの最後に使えた値。取り除いた観測とその理由も。 |
| `requests.json` | 再観測要求。送れるもの（ready）と保留（held）。 |
| `overlay-page-0001.svg` | 変えていないページの上に、結び付けた要素を状態の色で囲み、値・由来・経過時間を添えたもの。破線は推定値か古い値です。置けなかった binding はページ下端に並べます。 |
| `annotations.json` | 同じ状態を SDK の注釈サイドカーにしたもの。`docsvg annotate` などで使えます。 |

`docsvg binding check binding.json --drawing skid-rev-a.svg` は、観測なしで文書を検査し、各要素を図面上で探します。

## binding 文書 {#document}

```json
{
  "format": "document-svg/observation-binding", "version": "1.0",
  "binding_revision": 3, "site": "plant-a",
  "drawing": {"document_id": "pump-skid-1", "source_sha256": "61837d7b…", "display_revision": "Rev A"},
  "view": {"revision": "thresholds-2", "stale_after_seconds": 3600, "locale": "en"},
  "bindings": [{
    "binding_id": "b-pg-101", "equipment_id": "P-101", "point_id": "PG-101",
    "selectors": [{"type": "TextQuoteSelector", "exact": "PG-101"}],
    "kind": "number", "unit": "kPa", "decimals": 0, "expected": {"min": 300, "max": 500},
    "observe_with": "gauge-photo",
    "basis": {"method": "tag-text", "confirmed": true, "by": "inspector-1"},
    "revision": 2
  }]
}
```

- **版。** 図面の SHA-256 と表示版、binding の集合（`binding_revision`）、各 binding（`revision`）、表示設定（`view.revision`）がそれぞれ版を持ちます。新しい読みはどれも変えません。閾値を変えたときは表示設定の版だけが変わります。
- **サイト。** 設備 ID はサイトに属します。別サイトの観測は、設備 ID が同じでも取り除きます。
- **1 計測点に 1 要素。** 同じ設備・計測点への binding が 2 つあるとエラーです。図面上の複数の場所に当たるタグは曖昧として未解決のままにし、推測はしません。
- **状態。** `state` の binding は `states` と `expected_states` を列挙します。一覧に無い読みは読めない扱い、正常な状態以外は `unexpected_state` です。

スキーマは `schemas/observation-binding-1.0.schema.json`（`docsvg binding schema`）です。

## 観測 {#observations}

```json
{"observation_id": "obs-001", "site": "plant-a", "equipment_id": "P-101", "point_id": "PG-101",
 "observed_at": "2026-12-01T09:40:00Z", "received_at": "2026-12-01T09:40:05Z", "clock": "synced",
 "camera_id": "arm-cam", "evidence": [{"kind": "image", "uri": "images/obs-001.jpg"}],
 "value": 4.05, "unit": "bar", "provenance": "inferred", "confidence": 0.82,
 "source": {"adapter": "recorded", "device": "patrol-1", "model": "gauge-reader"}}
```

`provenance` は値の由来です。`measured`（校正されたセンサー）、`device_reported`（デジタル機器の読み出し）、`inferred`（モデルなどで画像から推定）、`manual`（人の入力）。状態、オーバーレイ、サイドカーのどれにも残ります。`status` が `ok` 以外（`unreadable`、`no_image`、`glare`、`occluded`、`target_not_found`、`unit_unknown`）の観測は値を持たず、どの状態も 0 としては表示しません。

## 状態と読みの順序 {#states}

| 状態 | 値 | 意味 |
|---|---|---|
| `ok` | あり | 正常な範囲・状態の内側。 |
| `out_of_range`、`unexpected_state` | あり | その外側。 |
| `stale` | あり（古いと表示） | `stale_after_seconds` より古い。 |
| `missing` | なし | その計測点の観測が無い。 |
| `unreadable` | なし | 最新の観測が読めなかった。最後に使えた値は `last_valid` に分けて残します。 |
| `unit_mismatch` | なし | 単位が無い、知らない単位、種類の違う単位（百分率の液面がメートルで来たなど）。 |
| `unresolved` | 描かない | 要素が見つからない、複数見つかった、または binding を作った版の図面ではない。 |

今の読みは、狂っていると分かっていない時計の `observed_at` が最も新しい観測です。同時刻なら受信の順、次に id で決めます。遅れて届いても先に取得された観測は新しい観測を置き換えず、`arrived_late` に挙がります。受信順で決めるのは、その計測点のどの観測にも使える取得時刻が無いときだけで、そのことを状態に書きます。`--now` は読みを判定する時刻で、それより後に受信した観測は除くので、記録した観測を任意の時点まで再生できます。省略すると最新の `received_at` を使います。単位は固定の表（圧力、温度、長さ、比率、流量、周波数、電圧、電流）で変換し、読み取りの確からしさとは別に判定します。

## binding を図面の新しい版へ移す {#reanchor}

```bash
docsvg binding reanchor binding.json --from skid-rev-a.svg --to skid-rev-b.svg \
  --display-revision "Rev B" --output binding-rev-b.json
```

```text
2 resolved, 1 orphaned, 1 ambiguous of 4; binding revision 3 -> 4; written to binding-rev-b.json
```

各 binding は SDK の再アンカー（ソース id、要素 id、テキスト、変わっていない形状の順）で移し、新しい版で解決し直します。1 か所に見つかった binding は移ります。無くなった（`orphaned`）もの、複数か所に見つかった（`ambiguous`）ものは古いセレクタのまま未確認になり、候補を書いた `anchor_review` が付くので、人が要素を選ぶまで読みは未解決と表示されます。どの binding も版が 1 つ上がります。人の判断が要る binding があると終了コードは 1 です。

## 再観測の要求と結果 {#requests}

要求には、サイト、binding、設備、計測点、理由（`missing`、`unreadable`、`unit_mismatch`、`stale`、`out_of_range`、`unexpected_state`）、必要な種類・単位・能力、要求を作ったときの binding の版と図面、それまでの観測が入ります。id はこれらのハッシュなので、評価し直しても新しい要求にはならず同じ id になります。要素が未解決、対応付けが未確認、図面が変わった、実行側に必要な能力が無い（`--capability`）ときは `held`（保留）です。

```bash
docsvg binding reconcile --binding binding-rev-b.json --ledger ledger.json \
  --requests state/requests.json --results results.jsonl --output ledger.json
```

台帳は id で結果と要求を照合します。同じ要求の再送と 2 回届いた結果は 1 件と数え、同じ要求への別の結果は最初の結果の横に追加し、知らない要求への結果は分けて残します。binding の版や図面が変わった、または binding が無くなった要求は `superseded` になり、送ってはいけません。それでも届いた結果は観測と一緒に記録します。結果は `{"request_id": "rq-…", "status": "completed", "observation_ids": ["obs-101"], "reported_at": "…", "binding_revision": 3}` のような 1 行です。要求を実行する仕組みと、それが持ち帰る観測は利用側が用意します。

## Rust と AI エージェントから {#api}

```rust
use document_svg::binding::{self, EvaluateOptions};

let document = binding::parse_document(&std::fs::read_to_string("binding.json")?)?;
let drawing = binding::index_drawing("skid-rev-a.svg".as_ref(), &document)?;
let observations = binding::read_records("observations", &std::fs::read_to_string("obs.jsonl")?)?;
let evaluated = binding::evaluate_drawing(&document, &drawing, &observations, &EvaluateOptions::default())?;
for state in &evaluated.evaluation.states {
    println!("{} {} {}", state.point_id, state.state.name(), state.display);
}
```

ほかの 2 段階は `binding::reanchor_bindings` と `binding::reconcile` です。`binding::adapter` には `ObservationSource` と `ReobserveExecutor` のトレイト、記録済み JSONL のアダプタ、テスト用の決定的な偽物があります。`docsvg mcp` の `evaluate_bindings` は、オーバーレイを画像で、評価を JSON で返し、何も書き込みません。

## 注意点 {#pitfalls}

> [!WARNING]
> **要求は観測を頼むだけです。** 評価も要求も、設備を操作したりロボットを動かしたりしません。要求を実行するか、どう実行するか、どんな安全確認をするかは、docsvg の外の実行側が決めます。

> [!WARNING]
> **図面上の位置は現場の位置ではありません。** 図面の枠は記号が印刷された場所で、計器がある場所ではありません。計器には設備 ID と、利用側の台帳や地図を通してたどり着いてください。

> [!WARNING]
> **推定値は推定です。** 画像から読んだ値は、範囲内でも間違っていることがあります。人が確かめられるよう由来・確からしさ・画像を残しますが、読み取りの良し悪しは docsvg は判定しません。

> [!WARNING]
> **現場での動作は現場の試験でしか分かりません。** docsvg は合成の図面、記録した観測、偽の実行側で試験しています。ロボット・カメラ・モデルとの連携、現場での時刻同期、校正はここでは検証していません。

## 関連ページ {#related}

- [アンカーと注釈](annotations.md): binding の土台になるマニフェスト、セレクタ、再アンカー。
- [AI プロンプト向けの SVG](ai.md): `evaluate_bindings` とほかの MCP ツール。
- [コマンドライン](cli.md): ほかのコマンドとオプションのすべて。
- [データから制作物を作るテンプレート](templates.md): 数値を書くときの型付きの値とロケール書式。
