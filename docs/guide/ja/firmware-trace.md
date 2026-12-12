# 図面の要素とファームウェアのトレース

`docsvg trace` は、SVG 図面の要素、それを処理した機械の動作ログ、同じ実行のファームウェア命令トレースを結ぶ索引を作ります。線の途中の停止から作業・そのとき動いた関数・アドレスへたどり、逆に関数やアドレスから、それが動いていた線へ戻れます。

索引は「観測されたもの」と「時刻が重なっただけのもの」を分けて持ちます。ファームウェアが命令に作業の ID を付けていた対応は confirmed、ある作業の時間窓の中で命令が動いた対応は probable、複数の作業に当てはまる区間は ambiguous として、どれも選びません。どの対応にも根拠が付きます。索引が示すのは同じ実行で同じ頃に何が起きたかで、故障の原因ではありません。

## はじめる前に {#before}

- 2.3.0 より新しい docsvg、またはリポジトリのチェックアウト。[インストール](installation.md)を参照してください。
- 機械が処理する要素ごとに `id` が付いた図面と、その document revision・display revision(`docsvg simtest bind` が記録します。[シミュレーションテスト](simtest.md)を参照)。
- 1 回の実行の記録済みログ: その要素 ID に対する作業の動作ログ、コアごとの命令トレース、ファームウェアの ELF から書き出したシンボル表(たとえば `llvm-objdump` や `nm` と `addr2line` で作ります)。docsvg はこれらのファイルを読むだけで、ファームウェア・エミュレーター・デバッガー・逆アセンブラーを実行しません。
- `docsvg trace schema` が JSON Schema を出力します。リポジトリの [`schemas/fwtrace-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/fwtrace-1.0.schema.json) と同じものです。

## 実行を索引にして問い合わせる {#quick}

<!-- tabs -->
### コマンドライン

```bash
# 索引を作る。図面の revision、実行、calibration、ビルドが違えば拒否(終了コード 3)
docsvg trace index stop/session.json --actions stop/actions.jsonl --instructions stop/cpu0.jsonl \
  --symbols symbols.json --svg plot.svg --output index.json

# 図面の要素から、作業、そのイベント、ファームウェアの区間へ
docsvg trace query index.json --element stroke-b

# コードから作業と要素へ戻る
docsvg trace query index.json --function limit_switch_isr --build-id fw-xy-1.4.0+a1b2c3
docsvg trace query index.json --pc 0x80000304
docsvg trace query index.json --time 3.07..3.095

# 関数が動いていた要素を図面の上に描く
docsvg trace overlay index.json --svg plot.svg --output overlay.svg --function limit_switch_isr
```

### Rust

```rust
use document_svg::fwtrace::{build_index, query_element, IndexSources, QueryOptions, TraceInput};

let (session, actions, trace) = (std::fs::read("session.json")?, std::fs::read("actions.jsonl")?, std::fs::read("cpu0.jsonl")?);
let (symbols, svg) = (std::fs::read("symbols.json")?, std::fs::read("plot.svg")?);
let index = build_index(&IndexSources {
    session: &session, actions: &actions,
    instructions: vec![TraceInput { stream: None, bytes: &trace }],
    symbols: Some(&symbols), svg: Some(&svg), cancel: None,
}).map_err(|refusals| format!("{refusals:?}"))?;
let answer = query_element(&index, "stroke-b", &QueryOptions::default());
for link in &answer.links {
    println!("{} {:?} {:?} {}", link.span_id, link.method, link.status, link.provenance.evidence);
}
```
<!-- /tabs -->

リポジトリの停止 fixture(リミットスイッチが 2 本目の線を長さの 60 % で止めた実行)では次のようになります。

```text
Run plot-stop (complete): 2 operations on 2 elements, 7 spans from 1 instruction stream, drawing checked
6 confirmed, 0 probable, 0 ambiguous links; 1 unresolved
```

`query --function limit_switch_isr` は作業 `op-2` を通じて `stroke-b` を返し、`path_at` 0.6 の停止イベントと、`exact_id`・`confirmed`・confidence 1 で結ばれた区間を示します。`query --element stroke-c` は理由 `no_operations` 付きの `empty` を返します。機械はその線を始めておらず、近い時刻に動いた命令を代わりに出すことはしません。fixture は `tests/fixtures/fwtrace/` にあります: `normal/`、`stop/`、`skew/`(100 s 進んでドリフトのあるデバイス時計、作業マーカーなし、動作ログの欠落、同期が失われた区間、重複行と順序の入れ替わった行)。

## 入力 {#inputs}

| 入力 | 内容 |
|---|---|
| セッション(`session.json`) | `run_id`、図面の `source`(`sha256`、`rendition`)と任意の `scene_revision`、`robot`、`firmware`(`build_id`、任意の `binary_sha256` と `symbols_sha256`、`isa`、`target`)、`geometry`(`frame_id`、`unit`、`transform` の参照、`calibration`)、`clocks`、`streams`、`correlation` の窓、`limits` |
| 時計 | `simulation`、`device_monotonic`、`host_receive` のいずれか。`sync` を持たない時計がちょうど 1 つあり、それが基準時計です。ほかの時計は `offset + t × (1 + drift_ppm × 10⁻⁶)` で ± `error` 秒以内に基準時計へ対応し、`status` は `synced`、`estimated`、`unsynced`、対応しない `lost` 区間を持てます |
| 動作ログ(JSON Lines) | 実行、ストリーム、時計、図面の revision、座標枠、calibration を示すヘッダー。続いて `operation`(`operation_id`、`element_id`、0〜1 の `path` 区間、`start`、`end`、`status` は `done`・`stopped`・`aborted`・`running`)、`event`(`kind`、`t`、`path_at`、任意の座標枠上の `position`)、欠落を示す `gap` |
| 命令トレース(JSON Lines) | 実行、ストリーム、コア、`build_id`、時計を示すヘッダー。続いて `insn`(`pc`、任意の `opcode`・`t`・`cycle`・`instret`)、`marker`(`operation_id`、`edge` は `begin` か `end`)、`gap` |
| シンボル表 | `build_id`、バイナリが `stripped` か、アドレス範囲ごとの関数とソース行・インライン展開の範囲 |

ログのどのレコードも `epoch` と `sequence` を持ちます。レコードは `epoch`、次に `sequence` の順に並べ、ホストが受け取った順は使いません。`host_t` は残しますが順序には使いません。sequence はレコードごとに 1 ずつ増えるので、抜けた番号は欠落です。同じ内容の重複は数えて捨て、内容の違う重複は拒否します。sequence は 1 つのストリームの中の順序で、2 つのストリームの間の順序を意味しません。epoch の違う時刻は比べません。

## 対応の作り方 {#links}

命令トレースは区間(span)に分けます。区間は 1 つの関数・1 つの作業文脈の中で、途中に欠落のない命令の連なりです。区間はアドレス(異なるものを 256 個まで、それ以上は範囲)、関数とソース行、sequence・サイクル・命令数の範囲、時刻を持ちます。

- `measured`: すべての命令に時刻がある。
- `anchored`: ストリーム内で前後にある時刻付きレコードで挟まれているだけ。命令ごとの時刻は作りません。
- `none`: どちらもない。

対応は次の順に作ります。

| 方法 | 状態 | 条件 |
|---|---|---|
| `exact_id` | `confirmed`、confidence 1 | ファームウェアの `marker` が区間をこの ID の作業の中に置いている。`time_check` は区間の時刻がログの区間と合うかを示します |
| `time_window` | `probable`、0.8(時計の誤差と窓が必要だったときは 0.6) | 基準時計上の区間の measured 時刻が、両方の時計の `error` とセッションの `correlation.window` で広げた作業区間のちょうど 1 つに入る |
| `inferred` | `probable`、0.4(または 0.3) | 同じことを anchored の時刻で |
| いずれも | `ambiguous`、0 | 複数の作業が当てはまる、または区間が動作ログの `gap` と重なる(このとき `action_log_gap` が `alternatives` の 1 つになります)。候補ごとに 1 つずつ対応を置き、どれも選びません |

時計の対応が estimated のとき、probable の confidence は 0.2 下がります。unsynced の時計、`lost` 区間の中、時刻なし、別の epoch の作業にしか当てはまらない区間は結ばず、索引の `unresolved` に理由(`clock_unsynced`、`no_time`、`no_operation_in_window`、`action_log_gap`、`epoch_mismatch`)とともに載せます。結ばれた区間のない作業は `no_trace`、図面にない要素は `missing_element` です。

## 問い合わせ {#queries}

| 問い合わせ | コマンドライン | 答え |
|---|---|---|
| 要素(queryGeometry) | `--element ID` | 作業とイベント、それに結ばれた区間と各対応 |
| 作業(queryOperation) | `--operation ID` | 要素、イベント、区間、対応 |
| 時刻(queryTimeRange) | `--time FROM..TO [--clock ID]` | 区間に重なる作業・イベント・区間。既定は基準時計で、対応しない時計は拒否します |
| コード(queryInstruction) | `--pc`、`--range LOW..HIGH`、`--function`、`--line FILE:LINE`、`--build-id` | それを実行した区間、その対応・作業・要素 |

区間はページに分けて返します: `total`、`returned`、`omitted`、`next_cursor`(`--limit`、`--cursor`。上限はセッションの `max_results`)。区間のない答えは `reasons` 付きの `empty` で、一部しか読めなかったストリームは `partial_streams` に載ります。Rust では `query`、`query_element`、`query_operation`、`query_time`、`query_address`。AI エージェントは `docsvg mcp` の読み取り専用ツール `firmware_trace` で同じことができます。

## 拒否と分けておくもの {#refusals}

| 拒否 | 条件 |
|---|---|
| `run_mismatch`、`revision_mismatch`、`calibration_mismatch`、`frame_mismatch` | 動作ログやトレースが別の実行、図面 revision(`source.sha256`、`source.rendition`、`scene_revision`)、calibration、座標枠のもの。比べたいときは別の実行として索引にします |
| `build_id_mismatch` | 別ビルドのトレース、または別ビルドのアドレスの問い合わせ。別ビルドの同じアドレスは別のコードです |
| `stale_document`、`stale_display` | `--svg` の図面がセッション(または索引)の revision と違う |
| `host_clock_order`、`clock_mismatch`、`unknown_stream`、`duplicate_stream` | ストリームがホスト受信時計の上にある、宣言と別の時計、未宣言、二重指定 |
| `build_id_required`、`stream_required`、`unsupported_format` | ビルド ID を持たない形式でストリームが宣言していない、ストリーム名を持たない形式を `STREAM=` なしで渡した、この build にないアダプター |

別ビルドのシンボル表や、セッションの `symbols_sha256` と内容の違うシンボル表は拒否せず、使いません。区間はアドレスを残して `symbol` を `symbols_mismatch` とし、関数名を作りません。`stripped`、`unknown_symbol`(どのシンボルもそのアドレスを含まない)、`inlined`(インライン展開された関数名と行付き)も同じように示します。

## 上限、部分的な入力、キャンセル {#limits}

セッションの `limits` は、ファイルごとに読むバイト数(`max_input_bytes`)、ストリームごとのレコード数(`max_records`)、残す区間数(`max_spans`)、1 回の答えの区間数(`max_results`)を決めます。上限に達すると読み取りを止め、ストリームの報告にどの行から何の理由で省いたか(`omitted`)を書きます。壊れた行は飛ばして `corrupt` に載せ、書き込み途中で切れた最終行は `truncated` とし、それで抜けた sequence は `sequence_gaps` になり、隣の区間は `partial` です。このとき索引は `partial`(終了コード 1)で、正しいレコードはすべて残ります。Rust API はキャンセル用の `AtomicBool` を受け取り、読んだところまでを残して索引を `cancelled` にします。区間はストリームと epoch ごとの `chunks` にまとめ、sequence と基準時刻の範囲を持つので、時刻の問い合わせは範囲外の chunk を読み飛ばします。

## アダプター {#adapters}

`InstructionAdapter` は 1 つのトレース形式を命令レコードに読みます。`docsvg trace adapters` が一覧を出します。

| アダプター | 状態 |
|---|---|
| `jsonl` | 上に書いた docsvg 独自の形式。実装済み、テスト済み |
| `renode-text` | Renode の execution tracing の `PC` または `PCAndOpcode` モード(1 行に `0xPC: 0xOPCODE`)。未検証: Renode の資料から書いたもので、Renode の実際の出力では確かめていません。ビルド ID・時刻・マーカーを持たないので、セッションのストリームが `format` と `build_id` を宣言し、索引は `declared_build_id` と `unverified_adapter` を示し、その区間は時刻では結ばれません |
| `itm-swo`、`etm`、`qemu-exec` | 説明のみ、未実装 |

`docsvg trace import TRACE --session SESSION --stream ID --output FILE` は、どのアダプターで読んだものも docsvg の JSON Lines とストリームの報告にして書き出します。ID で正確に結ぶには、ファームウェアが渡された作業 ID を各作業の始めと終わりにマーカーとして出し(たとえば ITM の stimulus 書き込みや semihosting 呼び出し)、それを `marker` レコードに変換します。

## 注意点 {#pitfalls}

> [!WARNING]
> 対応は原因ではありません。`probable` は、命令がある作業の時間窓の中で動いたという意味で、それが機械を止めたという意味ではありません。

> [!WARNING]
> 時計は誤差の範囲とともに宣言してください。unsynced のデバイス時計からは時刻の対応が 1 つもできません。対応を実際より狭く宣言すると、ambiguous のはずのものが誤った probable になります。

> [!WARNING]
> 別の図面 revision、calibration、ファームウェアビルドのログは変換せずに拒否します。別の実行として索引を作り、2 つの索引を比べてください。

> [!WARNING]
> Renode のアダプターは未検証です。使う前に、結果のわかっている実行でストリームの報告と区間を確かめてください。

## 関連ページ {#related}

- [シミュレーションテスト](simtest.md): 同じ図面からのテスト契約と、図面の document revision・display revision。
- [アンカーと注釈](annotations.md): 変換した文書の要素 ID、セレクター、revision。
- [AI プロンプト向けの SVG](ai.md): MCP サーバーとほかのツール。
- [機能一覧](capabilities.md): ランタイムごとにできること。
