# モジュールの地図

`src/` の一番上にあるすべてのエントリについて、役割と読み始める場所を、変換のどの部分に属するかでまとめて示します。

## 始める前に {#before}

- 先に[アーキテクチャ](architecture.md)を読んでください。このページは、その図の各箱の裏にあるコードを示します。
- リポジトリのクローン。下のパスをエディターで開けます。
- 公開 API を rustdoc で横に並べて見たい場合は `cargo doc --open`。

## ツリーの全体 {#overview}

```text
src/
├── lib.rs  main.rs  convert.rs  error.rs     entry points, detection, dispatch, errors
├── plugin.rs  plugin/                        formats registered from outside the repository, plugin folders
├── ir.rs  svg.rs  svg/  svgz.rs              the page model and the SVG writer and reader
├── pdf.rs  pdf/  pdf_base14.rs               PDF
├── ooxml/  document/  drawio/  diagram/       Office, ~200 document and data formats, diagrams
├── cad/  geospatial/  metafile/               CAD, CAM, 3D, simulation, GIS, EMF and WMF
├── chart/  table/  math/  qr/                 shared renderers: charts, tables, formulas, codes
├── vectorize/  jpeg2000.rs  local_resource.rs raster tracing and shared helpers
└── transform/  reverse/  code/  web/  library.rs  after conversion: tidy, go back, code, web, keep
    prompt.rs  check.rs  mcp.rs  mcp/  mcp_cli.rs  for AI: prompt pages, check SVG, MCP server and its transports
    sdk/  sdk_cli.rs  recipe_cli.rs           anchors, annotations and inspection recipes
    sdk/grounding/  grounding_cli.rs          grounded answers checked against documents
    sdk/compare.rs  compare_cli.rs            several models' annotations compared by place
    sdk/remarks.rs  remarks_cli.rs            meeting recording remarks placed by frames and quotes
    binding/  binding_cli.rs                  図面の要素に結び付けた現場の観測
    robotlog/  robotlog_cli.rs                robot recordings read as video, findings placed on a plan
    deck/  deck_cli.rs                        approval decks checked page by page
    workspace/  workspace_cli.rs              a visual workspace for reasoning with geometry
    simtest/  simtest_cli.rs                  simulation test contracts from a drawing
    counterexample/  counterexample_cli.rs    counterexample scenarios varied from a drawing
    failure/  failure_cli.rs                  hypotheses about a failed run, tried in simulation
    demonstration/  demonstration_cli.rs      draft work cards from a recorded demonstration
    scout/  scout_cli.rs                      looks for conversion defects in public files
    fwtrace/  fwtrace_cli.rs                  drawing elements linked to firmware traces
    kernel_eval/  kernel_eval_cli.rs          geometry kernel quality against cost
    goal/  goal_cli.rs                        improvement goals and scorecards for long runs
    action_sketch/  sketch_cli.rs             action sketches for robot policies
    work_ir/  work_cli.rs                     work plans for drawing and capture machines
    workcard/  workcard_cli.rs                robot work cards with evidence from documents
```

各読み込み処理は、そのファミリーのフォルダーにあり、`convert` 関数を 1 つ公開します。この関数は[フォーマットを追加する](contributing-format.md#entry)で順にたどっています。

## 入り口 {#entry}

| パス | 役割 | 読み始める場所 |
|---|---|---|
| `src/lib.rs` | 公開 API。Rust の呼び出し側とバインディングが使えるもの | `pub use` の行 |
| `src/main.rs` | `docsvg` コマンドライン。引数、サブコマンド、終了コード | `Cli` 構造体 |
| `src/convert.rs` | `ConvertOptions`、`SourceFormat::detect`、フォーマットから読み込み処理への振り分け、`PageSink`、`convert_path`、`convert_bytes`、`read_limited_file` | `convert_path` |
| `src/error.rs` | `Error` と、各バリアントが表示するメッセージの接頭辞 | `impl Display for Error` |
| `src/plugin.rs` | `Converter`、`ExternalFormat`、`FormatId`、`BoundedInput`、`PageOutput`：リポジトリの外から登録する形式（feature `format-plugins`、不安定） | `Converter::detect` |
| `src/plugin/` | プラグインのフォルダ：`manifest.rs` が `.docsvg-plugin/plugin.json` を読み、コマンドの答えをページにします。`command.rs` がタイムアウトと出力の上限のもとでコマンドを実行し、`settings.rs` が利用者の頼んだプラグインを決めます。`policy.rs` は管理者の管理設定ファイルを読み、そのポリシーは利用者とプロジェクトの設定より優先されます。`folder.rs` は、ポリシーが固定するプラグインのフォルダのハッシュを求めます。`audit.rs` はコマンドの実行ごとに 1 行を書きます | `settings.rs` の `load_plugins` |

## ページモデルと SVG {#model}

| パス | 役割 | 読み始める場所 |
|---|---|---|
| `src/ir.rs` | `Page`、`Node`、`Paint`、`Stroke` など、すべての読み込み処理が作るモデル | `pub struct Page` |
| `src/picture_contents.rs` | 埋め込み画像がページに持ち込めるもの。描かれる部分だけを残し、画像の後ろのデータ、大きなメタデータ、SVG 画像の中のスクリプトを警告付きで除く | `clean` |
| `src/svg.rs` | `write_page` と `SvgOptions`。SVG のテキストを書くのはここだけです | `pub fn write_page` |
| `src/svg/` | SVG の読み戻し（`reader.rs`）、色と形状。`reverse` と `transform` が使います | `reader.rs` |
| `src/svgz.rs` | gzip で圧縮した `.svgz` の読み書き | `encoder` |

## 読み込み処理 {#readers}

| パス | 読むもの |
|---|---|
| `src/pdf.rs`, `src/pdf/`, `src/pdf_base14.rs` | PDF。コンテンツストリーム、フォント、画像、注釈と、14 の標準フォントの文字幅 |
| `src/ooxml/` | PowerPoint、Excel、Word。古い `.xls` とバイナリの `.xlsb` も含みます。ZIP パッケージの読み込み処理 `package.rs` もここにあります |
| `src/document/` | 約 200 の小さなフォーマット。HTML、EPUB、データと設定のファイル、BPMN、科学や医療のフォーマット |
| `src/drawio/` | draw.io の図と、その図形、ラベル、辺、ステンシル |
| `src/fabrication/` | `docsvg fabricate`。SVG や DXF の閉じた輪郭を実寸で取り出して検査し、記録した作成操作で貫通穴のある板に押し出して、STL、OBJ、DXF、プレビューに書き出し、読み戻す |
| `src/spatial/` | `docsvg spatial`。SVG や DXF の平面図を基準点か宣言された単位と縮尺でメートルに校正し、ID、グループ、レイヤーで選んだ領域を Nav2 の占有格子地図（PGM と map_server の YAML）、進入禁止マスク、ゾーンのファイルにして、独立した読み取り側で読み戻す。`plan.rs` は測った点と書き出した地図の比較、`update.rs` は承認された違いからの新しい地図の案 |
| `src/spatial_cli.rs` | `docsvg spatial` のサブコマンド（`map`、`verify`、`locate`、`overlay`、`update`、`schema`） |
| `src/robotlog/` | `docsvg robotlog`。ROS 2 の記録を ROS なしで読む。`mcap.rs` は入れ物（チャンク、圧縮、チェックサム、SHA-256 を取りながらの 1 回の通読）、`cdr.rs` は 5 種類のメッセージ、`mod.rs` は時計の選択、時刻のずれを付けたフレーム、位置、`findings.rs` はモデルの所見を校正した図面に置く処理、`deviations.rs` はレーザーで確かめた図面との違い |
| `src/robotlog_cli.rs` | `docsvg robotlog` のサブコマンド（`topics`、`read`、`findings`、`deviations`、`schema`） |
| `src/diagram/` | Graphviz DOT、Mermaid、D2、PlantUML、Excalidraw と、階層型のレイアウト |
| `src/cad/` | DXF、DWG、STEP、SXF (P21・SFC) 図面（`sxf/`）、IGES、IFC、メッシュ、PCB、G-code、シミュレーションのフォーマットと、`reverse` 用の CAD の出力 |
| `src/geospatial/` | GeoJSON、Shapefile、GeoPackage、KML、GPX などの GIS のフォーマットと、上限のある XML ツリー `xml_tree.rs` |
| `src/metafile/` | Windows の EMF と WMF |
| `src/chart/`, `src/table/`, `src/math/`, `src/qr/` | グラフ、ページ分割付きの表、LaTeX の数式、QR コードとバーコードの共通の描画処理 |
| `src/vectorize/` | PNG、JPEG などのラスター画像をトレースしてベクターのパスにする処理 |
| `src/jpeg2000.rs` | JPEG 2000 の画像のヘッダーを、上限の範囲で読む処理 |
| `src/library.rs` | `docsvg library` の土台になる、変換結果のライブラリ。エントリーのフォルダ、元ファイルの SHA-256 と描画の設定から決める ID、タイトル・タグ・中身での検索 |
| `src/digest.rs` | SHA-256 と小文字の 16 進表記。ライブラリ、マニフェスト、テンプレート、モーション、レビュー、MCP で共通です |
| `src/prompt.rs` | `docsvg prompt` の土台。ページをモデルのプロンプト向けにする。読む順の位置付きテキスト、縮小した SVG、おおよそのトークン数、ページの予算 |
| `src/check.rs`、`src/check/` | `docsvg check` の土台。人やモデルが書いた SVG の確認。マークアップ、危険な内容、ページ外の図形（`<use>` は描かれる位置で）、箱からはみ出す文字や重なる文字（字幕は表示時刻で） |
| `src/layered/` | `docsvg layered` の土台。1 枚の画像から作る編集できるレイヤー素材。版付きのレイヤー素材形式、共通の SVG 検査を通した読み込みと検証、レイヤー ID 付きの合成、定義ごとの部品の取り出し、元画像との並列プレビュー、移動・非表示・再配色・文字・トレースの編集、画像のまま残るものを報告する SVG・PNG・Office 出力、低信頼の文字・未解決フォント・推定した分割のレビュー、元文書のグループの取り込み、評価、推定構造のアダプターのインターフェース |
| `src/layered_cli.rs` | コマンドラインの `docsvg layered` サブコマンド |
| `src/layers.rs` | SVG が描くもの・動くもの・書くもの・鳴らすものを、Qwen-SVG のようなコードとしてのメディアの4つの役割で数える。図形、動く秒数、文字、`<cosine>`/`<band>` の音声の窓。音声を外す処理と、音声・スクリプト・アニメーションを外して静止画にする処理 |
| `src/codeaudio.rs` | Qwen-SVG 形式の SVG にある `<cosine>` と `<band>` の音声コードを、Qwen-SVG のレポートどおりに音へ戻す。1ホップずつ重ねる MDCT のフレーム、まとまりとフレームのゲイン、帯域ノイズ。音が聞こえる区間を求め、WAV を書く。`docsvg media` と `caption-audio` の土台 |
| `src/timeline.rs` | 動く SVG を、指定した秒の状態で描く。SMIL の `set`/`animate`/`animateTransform` と CSS の `@keyframes` をカスケード、タイミング関数、fill モードとともに当て、描画器が無視する CSS の transform を属性に焼き込み、字幕を表示される時間で区切る |
| `src/motion/` | `docsvg motion` の土台。静止 SVG 素材に編集できる動きを付ける。版付きのモーション形式、素材の ID との照合、値の評価とアプリの状態、`timeline.rs` を通したコマの描画、落とした効果を報告するアニメーション SVG（SMIL）と Lottie の書き出し、再配色と文字の差し替え、上限、モデルが作る動きのアダプターのインターフェース。`video.rs` は状態や SVG 自身の時間軸を動画として読ませ（メタデータ、選んだ秒・サイズ・切り出しのコマ、区間の音、読み取りの記録）、時刻付きの指摘を注釈にする |
| `src/motion_cli/` | 時刻付きの指摘とモーションのサンプル索引を読み取り専用で照合。`docsvg motion read` と `findings` |
| `src/motion_cli.rs` | コマンドラインの `docsvg motion` サブコマンド |
| `src/text_encoding.rs` | UTF-16、Shift_JIS、EUC-JP で保存された CSV・TSV・Markdown・テキストを、文字コードを確かに見分けられるときに読む |
| `src/similarity.rs` | `docsvg check --reference` の土台。描いた SVG が目標の絵にどれだけ近いか。画素・構造（SSIM）・輪郭の類似度、画素の点数があてにならない場合の注意、差分の画像 |
| `src/simtest/` | `docsvg simtest` の土台となるシミュレーションテスト契約。図面の revision 付きで SVG 要素に結び付けた条件、単位・座標枠・calibration の不一致や古い図面、未対応の入力を実行前に拒否する検査、アダプターの境界と疑似の運動学アダプター、仮想時間を進めるコーディネーター、トレースの読み取りと判定、結果のオーバーレイ |
| `src/simtest_cli.rs` | コマンドラインの `docsvg simtest` サブコマンド |
| `src/counterexample/` | `docsvg counterexample` の土台となる反例生成。基準の場面と宣言的な変種空間の仕様、単位・座標枠・calibration の不一致、古い図面・契約・asset、未対応のパラメーターと物性を拒否する検査、one-at-a-time・grid・seed 付き random の生成器、配置の検査、simtest アダプターでの実行、縮小探索、manifest とオーバーレイ付きのデータセット、replay |
| `src/counterexample_cli.rs` | コマンドラインの `docsvg counterexample` サブコマンド |
| `src/failure/` | `docsvg failure` の土台となる、失敗した走行の仮説。`recording.rs` が返されたフレームを読んでハッシュを確かめ、`context.rs` がモデルに渡す情報と回答スキーマ、`examine.rs` が仮説ごとの反例仕様と結果の分類、`compare.rs` が再現したケースのモーション化と記録フレームとの比較、`report.rs` が重ね描き・注釈・Markdown、`gap.rs` がモデルの挙げた差を受け持つ |
| `src/failure_cli.rs` | コマンドラインの `docsvg failure` サブコマンド（`context`、`test`、`differences`、`schema`） |
| `src/demonstration/` | `docsvg demonstration` の実演からの下書き。`context.rs` はモデルに伝える内容と回答のスキーマ、`examine.rs` は引用の引き直し、上限の確認、`workcard` によるカードの作成、`place.rs` は地図の立入禁止の領域とスケッチの照合、`report.rs` は Markdown と注釈に付ける秒 |
| `src/demonstration_cli.rs` | コマンドラインの `docsvg demonstration` サブコマンド（`context`、`draft`、`schema`） |
| `src/scout/` | `docsvg scout` の不具合探し。`explore.rs` は上限の中でファイルを試し、`probe.rs` は一つを別のプロセスで変換してメッセージを伏せ、`draft.rs` はモデルが作ったファイルを試して Issue の下書きを書く |
| `src/scout_cli.rs` | コマンドラインの `docsvg scout` サブコマンド（`list`、`run`、`context`、`draft`、`schema`） |
| `src/motion/fit.rs` | `docsvg motion fit` で参考動画に動きを近づける処理。モデルに伝える内容、キーフレームの反映、参考動画のフレームごとの差の測定 |
| `src/labelled/`、`src/labelled_cli.rs` | `docsvg labelled` で図面から正解ラベル付き画像を作る処理。一か所ずつ変えた場面、検品する画像とマスクの用意、合格した画像のデータセット、モデルと人の一致率 |
| `src/redraw/`、`src/redraw_cli.rs` | `docsvg redraw` で描き損じた線だけを描き直す処理。線のある層の取り出し、写真と作業計画の重ね合わせ、線に沿ったインクの測定、残りの作業の記録 |
| `src/fwtrace/` | `docsvg trace` の土台となるファームウェアトレース索引。セッション・シンボル表・動作ログ・命令トレースの形式、上限付きの行読み取りとアダプターの境界(docsvg の JSON Lines、未検証の Renode テキスト)、別の実行・revision・ビルドを拒否して区間を ID の一致、次に範囲を限った時間窓で作業へ結ぶ対応付け、両方向の問い合わせ、動作の重ね描き |
| `src/fwtrace_cli.rs` | コマンドラインの `docsvg trace` サブコマンド |
| `src/kernel_eval/` | `docsvg kernel-eval` の土台となる kernel 評価。計画・レポート・比較のモデル、revision と物理スケールを固定した SVG ケース、計装した twin 付きの組み込み kernel、独立した基準形状と品質指標 (Hausdorff、面積・長さの誤差、トポロジー、ラスター IoU)、Pareto front、外部計測トレースの取り込み、2 つの kernel の比較 |
| `src/kernel_eval_cli.rs` | コマンドラインの `docsvg kernel-eval` サブコマンド |
| `src/goal/` | `docsvg goal` の土台となる改善の目標。目標ファイル、既定の変換・kernel-eval の比較・安全上の上限で測り基準の成績表と比べた成績表、停止条件つきの履歴。コマンドを実行せず、モデルも呼ばない |
| `src/goal_cli.rs` | コマンドラインの `docsvg goal` サブコマンド |
| `src/action_sketch/` | `docsvg sketch` の土台となるアクションスケッチ。RobotSketchDocument のモデルと上限、コード付きの検査、表示の手順と座標の投影、編集用オーバーレイと方策用画像、手での編集をパッチにする SVG の読み取り、版付きのパッチ、受領証と冪等な指令台帳、方策プロファイルと記録・フェイクのバックエンドを持つ Action-Sketcher アダプタ、平面・ピンホールと深度・spatial のキャリブレーションによる座標系での解決、記録とその再生、オフラインの指標 |
| `src/sketch_cli.rs` | コマンドラインの `docsvg sketch` サブコマンド |
| `src/condition/` | `docsvg condition` の土台。選んだ要素の輪郭・マスク・ID マスク画像と座標の manifest、保護した前景とその合成、画像生成モデルのアダプターとの契約 |
| `src/mcp.rs` | `docsvg mcp` の土台になる Model Context Protocol サーバー。要求を読み、パスが渡されたフォルダーの中にあるかを確かめ、ツールの呼び出しを名前で `src/mcp/` のまとまりへ振り分ける |
| `src/mcp/` | 同じツールへのほかの経路。`policy.rs`（提供するツール、`--read-only` と `--allow-tool`、結果の量）、`http.rs`（ループバックの Streamable HTTP。ベアラートークン、Origin と Host の確認、各種の上限）、`responses.rs`（呼び出しログ付きの Responses API 関数ツールの橋渡し）。また `mcp.rs` から切り出したツールのまとまりで、スキーマと処理とテストを同じファイルに置くもの：`workspace.rs`（`workspace_render`、`workspace_query`、`workspace_apply`）、`annotations.rs`（`index_document`、`validate_annotations`、`resolve_annotations`、`hit_test`、`draw_annotations`、`reanchor_annotations`）、`recipes.rs`（`validate_recipe`、`plan_recipe`、`validate_work_card`、`validate_action_sketch`、`verify_answer`、`compare_annotations`）、`sessions.rs`（`evaluate_bindings`、`read_session`、`validate_session`）、`machines.rs`（`fabricate_profile`、`simtest`、`counterexample`、`firmware_trace`、`kernel_eval`、`spatial_map`、`plan_work`）、`media.rs`（`play_media`、`animate_svg`、`read_motion_video`）、`generation.rs`（`condition_export`、`condition_composite`、`layered_asset`）、`visual.rs`（`compose_visual`、`render_template`）、`documents.rs`（`convert_document`、`read_pages`、`web_page`、`library_search`）、`svg.rs`（`check_svg`、`render_svg`）、`capabilities.rs`（`capabilities`） |
| `src/mcp_cli.rs` | `docsvg mcp` の経路のオプション |
| `src/sdk/` | `docsvg manifest` と `docsvg annotate` の土台になるアンカーと注釈。変換した文書のマニフェストと要素の索引、セレクター、注釈の取り決め、位置の特定、ヒットテスト、新しい版への引き継ぎ、オーバーレイ、書き出し、実験的な時間とレイヤーのアンカー、テスト用文書での計測、注釈セッション（`session.rs`）、`docsvg recipe` の点検レシピ（`sdk/recipe/`） |
| `src/sdk_cli.rs` | `docsvg manifest`、`docsvg annotate`、`docsvg session` のサブコマンド |
| `src/sdk/grounding/` | `docsvg annotate verify-answer` の土台になる根拠つき回答の検証。答えと報告の型、引用の正規化の段階（exact、whitespace、NFKC、hyphenation）とページ本文への対応、数値と単位、computed の主張の式、注釈と同じ解決器で引用を引いて主張を判定し根拠を残すか落とす照合 |
| `src/grounding_cli.rs` | `docsvg annotate verify-answer` と `answer-schema` のサブコマンド |
| `src/sdk/compare.rs` | `docsvg annotate compare` の土台になる、複数のモデルのサイドカーと根拠つき回答の突き合わせ。1 つの版での解決、テキスト範囲・要素・矩形の重なりによる対応、完全一致と正規化した一致、agree・disagree・only_in・unresolved・set apart の分類、レビュー待ちとセッションへのコマンド、色分けしたオーバーレイ |
| `src/compare_cli.rs` | `docsvg annotate compare` のサブコマンド |
| `src/sdk/remarks.rs` | `docsvg annotate import-remarks` の土台になる、会議録画の指摘の取り込み。指摘の候補、画面共有の部分に切ったフレームと各ページの描画の比較、フレームとページの判定、根拠つき回答の検証器による引用の照合、`media_time_range` を根拠に持つ注釈、位置の決まらない指摘、レポートとそのセッションコマンド |
| `src/remarks_cli.rs` | `docsvg annotate import-remarks` のサブコマンド。フレーム一覧と `docsvg motion read` の記録、ページの画像、録画のハッシュの照合 |
| `src/recipe_cli.rs` | `docsvg recipe` サブコマンド。点検レシピの検証、計画、ドライラン、適用、再実行 |
| `src/workcard/` | `docsvg workcard` のロボット作業カード。カードと仕様のモデル、レシピと注釈からの生成、今の版でのすべての根拠の検証、内容のダイジェストに結び付いたレビューと署名、観察結果による判定、`RobotAdapter` の境界とフェイクアダプターによる再開できる実行、印刷用のカード（`card.template.json`） |
| `src/workcard_cli.rs` | `docsvg workcard` サブコマンド |
| `src/workspace_cli.rs` | `docsvg workspace` のサブコマンド |
| `src/binding/` | `docsvg binding` の土台になる観測 binding。図面の要素と設備の計測点を結ぶ取り決め、観測を当てはめて状態と再観測要求を決める評価、単位換算、状態のオーバーレイ、図面の新しい版への引き継ぎ、要求の台帳、記録済みと偽の観測アダプタ、点検動画からの読み取り（`video.rs`：正常範囲を含めない動画読み取りモデルへの問い、その答えを録画のハッシュと秒を根拠にした推定の観測にする取り込み、要求を次に撮るものの一覧にする処理） |
| `src/binding_cli.rs` | コマンドラインの `docsvg binding` サブコマンド（`video-question`、`import-video`、`video-requests` と録画のハッシュ計算を含む） |
| `src/work_cli.rs` | `docsvg work` サブコマンド。検証、計画、検査、シミュレーション、突き合わせ、G-code の書き出し |
| `src/capabilities.rs`、`src/capabilities/` | 各実行環境（Rust、Node.js、Python、ブラウザ、CLI、MCP）にできること。`docsvg capabilities` とすべての `capabilities()` の土台。操作、パスとメモリからのフォーマット、テキストの位置、上限、安定したエラーコードを、対応の段階と理由つきで示す |
| `src/review.rs` | Node.js と Python のパッケージ向けに `check`、`render_png`、`similarity`、`prompt` を値として返す。完成した SVG から推定するテキストの範囲 |
| `src/text_encoding.rs` | UTF-16、Shift_JIS、EUC-JP で保存したテキスト入力（CSV、TSV、Markdown、テキスト）。文字コードがはっきりわかるときだけ変換し、警告で知らせる |
| `src/local_resource.rs` | 入力が自分からの相対パスで指すファイルを、そのフォルダーの外に出ずに解決する処理 |
| `src/xml_escape.rs` | XML と SVG に書く文字列のエスケープ。すべての書き出しで共通です。SVG 用の `text` と `attr`、オーバーレイ・draw.io・テンプレート・`reverse` 用の `markup`、`quoted`、`single_line` があり、XML で使えない文字は落とします |

> [!TIP]
> ある拡張子の読み込み処理を探すには、`src/convert.rs` でその拡張子を引用符付きで検索します。たとえば `"dxf" =>` です。そのあと、`convert_path_with` の `match format` の分岐が、読み込み処理のモジュール名を示します。

## 変換のあと {#after}

| パス | 役割 |
|---|---|
| `src/transform/` | `transform_svg`。縮小、数値の丸め、色の変更、レスポンシブ化。`docsvg transform` は `src/svgz.rs` を通して SVGZ の読み書きもします |
| `src/reverse/` | `svg_to_document`。SVG のページを Office、PDF、draw.io、画像にします。`src/cad/` を通して CAD と 3D のファイルにもします。`scene.rs` は `--editable` のために SVG を図形、テキスト、画像に読み分け、`pptx.rs`、`docx.rs`、`xlsx.rs`、`drawio_shapes.rs` がそれを書き出します |
| `src/code/` | SVG を React（JSX または TSX）、Vue、Svelte、HTML のコードや、データ URI にします |
| `src/visual_spec/` | `docsvg compose` のビジュアル仕様からの作図：版付きのモデル、理由付きの検査、レイアウト、ページモデルへの変換、サイドカー、変更の適用、モデル接続の境界、PNG・PDF・PPTX 出力のレポート |
| `src/templates/` | `docsvg template` の制作テンプレート：テンプレートのモデル、CSV と JSON のレコード、ロケールに従って書く型付きの値（数値・金額・日付）、差し込み、表示と繰り返しのルール、チャネルごとの仕様、全レコードを描いてマニフェストを書く処理 |
| `src/deck/` | `docsvg compose deck` の稟議スライド：デッキのモデルと記録した答え、ページの種類とひな形、数値の直書きの検査、ページの検査（テンプレートと同じ差し込み、描いた文字、ワークスペースの重なり・余白・そろいのクエリ）、visual spec のやり直しの流れでの実行、デッキの PPTX と PDF と編集できるもの・絵になったもののレポート、変換したスライドからの色とフォントの読み出し、受け入れた指摘を完成したデッキに反映してほかが変わっていないことを確かめる `revise.rs` |
| `src/deck_cli.rs` | `docsvg compose deck` サブコマンド |
| `src/web/` | `docsvg web`。文書の 1 ページをレスポンシブな Web のプロジェクトにします。`scene.rs` がページの中身を一覧にし、`structure.rs` が見出し、段落、図、パネル、リンク、操作を見つけ、`assets.rs` が図を SVG として切り出し、`html.rs` が組み込みのアダプター、`layout.rs` が各幅でのレイアウトを確かめ、`validate.rs` が任意の HTML をページと照らし合わせます |
| `src/workspace/` | `docsvg workspace` の視覚ワークスペース：revision 付きのビジュアル仕様シーン、型付き操作とその差分、競合、スナップショット、分岐、再現、exactness 付きの正確な幾何クエリ、台紙への配置課題、切り抜きと上限付きのビュー、フェイクエージェントと実行指標を備えたエージェント接続の境界 |
| `src/work_ir/` | `docsvg work`。SVG の線、図形、曲線を、校正済みの 2 軸の機械の作業計画（MotionRecipe）にします。SVG から作業面、機械への明示的な座標変換、物理的な許容差での平坦化、書き出す前の拒否、実行 ID・操作 ID・入力ダイジェストで識別して二度実行しない再開、トレースとオーバーレイ付きのシミュレーション、機械プロファイルに従う G-code |

## src/ の外 {#outside}

| パス | 役割 |
|---|---|
| `bindings/python`, `bindings/node`, `bindings/wasm` | 薄いバインディングです。オプション、レポート、エラーを変換して、同じ Rust の関数を呼び出します |
| `tests/*.rs` | Rust の結合テスト。たとえば `conversion.rs`、`reverse.rs`、`visual_verification.rs` |
| `tests/test_*.py` | スクリプト、サイト、サンプル、リリースのチェック |
| `scripts/` | サンプル、サイト、図のビルド、インストーラー、リリースのチェック |
| `site/assets/data/formats.json` | `docsvg formats`、サイト、テストが読むフォーマットの一覧 |

## どこを見ればよいか {#where}

| 変えたいもの | 見る場所 |
|---|---|
| ファイルをどの読み込み処理に渡すか | `src/convert.rs` の `SourceFormat::detect` |
| 1 つのフォーマットが何を描き、何を警告するか | `src/<family>/` にあるその読み込み処理と、`formats.json` のエントリ |
| すべてのページの SVG の書き方 | `src/svg.rs` |
| 上限のデフォルト値 | `src/convert.rs` の `ConvertOptions`。読み込み処理ごとの上限は、その `MAX_*` 定数 |
| コマンドラインのオプション | `src/main.rs`。そのあと `content.json` の開発者向けリファレンス |
| Python や Node.js のオプション | `bindings/python/src/lib.rs` または `bindings/node/src/lib.rs` と、それぞれの型定義 |
| `reverse` が書き出すもの | `src/reverse/mod.rs`。CAD と 3D の出力は `src/cad/` |

## 形式ごとの変更箇所 {#by-format}

それぞれの表は、1 つの形式のファイルと、それを確かめるテストです。表のテストは、ファイルと括弧の中の語で実行します。

```bash
cargo test --locked --test conversion drawio
```

### draw.io {#by-format-drawio}

| 変えたいもの | 見る場所 |
|---|---|
| ページ、セル、レイヤーの読み込み | `src/drawio/mod.rs` の `convert` |
| 図形の描き方 | `src/drawio/shapes.rs`。BPMN の図形は `src/drawio/bpmn.rs` |
| コネクターと矢印 | `src/drawio/edge.rs` |
| ラベルの文字と折り返し | `src/drawio/label.rs` |
| 形状ライブラリ（`--stencils`） | `src/drawio/stencil.rs` |
| テスト | `tests/conversion.rs`（`drawio`）、`tests/reverse.rs`（`drawio`） |
| サンプル | `samples/source/sample.drawio`。`scripts/make_samples.py` の `build_drawio` で作ります |

### Visio {#by-format-visio}

| 変えたいもの | 見る場所 |
|---|---|
| `.vsdx`、`.vsdm`、`.vstx`、`.vstm` | `src/document/vsdx.rs` の `parse_page` と `render_page` |
| `.vdx`（Visio XML） | `src/document/vdx.rs`。各ページは同じ `render_page` で描きます |
| `.vsd` などのバイナリ形式 | `src/document/legacy_visio.rs`。概要のページだけで、図そのものは読みません |
| どのファイルをどの読み込み処理に渡すか | `src/convert.rs` の `SourceFormat::Visio` の分岐 |
| テスト | `tests/conversion.rs`（`visio`）、`tests/visual_verification.rs`（`vsdx`、`vdx`、`visio`） |

### PDF {#by-format-pdf}

| 変えたいもの | 見る場所 |
|---|---|
| ページ、コンテンツストリーム、文字、画像、注釈 | `src/pdf.rs`。ファイルは `convert`、メモリ上のデータは `convert_bytes` |
| コンテンツストリームの解釈器。ページの上限内での演算の実行と演算子の振り分け。ほかのメソッドは演算子の種類ごとに 1 ファイル | `src/pdf/interpreter.rs`、`src/pdf/interpreter/` |
| 解釈器の文字の演算子。文字の位置の移動、文字列の表示と送り幅、Type3 の字形、文字によるクリップ | `src/pdf/interpreter/text.rs` |
| 解釈器のパスを塗る演算子。現在のパスの塗りと線、`W` と `W*` が付けるクリップ | `src/pdf/interpreter/path.rs` |
| 解釈器の色の演算子。色空間、現在の色、模様から作る塗り（グラデーション、関数とメッシュのシェーディング、タイルの模様） | `src/pdf/interpreter/color.rs` |
| 解釈器のシェーディングの演算子 `sh`。現在のクリップを塗るグラデーション、関数、円が互いに含まれない放射状、メッシュのシェーディング | `src/pdf/interpreter/shading.rs` |
| 解釈器の `Do` で描くフォーム XObject。探し方、オプションコンテンツ、行列、クリップ、グループ、ソフトマスクの中でフォームを描く処理 | `src/pdf/interpreter/xobject.rs` |
| 解釈器の `Do` とインライン画像で描く画像。フィルターと色空間ごとのサンプルの復号、JPX 画像とそのソフトマスク、画像マスク、画像のノード | `src/pdf/interpreter/image.rs` |
| 解釈器の注釈。リンクをハイパーリンクとして記録し枠を描く処理、注釈の矩形に置く外観ストリーム、外観のない注釈と入力欄の代わりの描画 | `src/pdf/interpreter/annotation.rs` |
| 解釈器の `d` と `gs` で決まるグラフィックス状態。破線の模様、ExtGState の項目、ExtGState が付けるソフトマスク | `src/pdf/interpreter/ext_gstate.rs` |
| 解釈器の名前付きリソース。現在のコンテンツストリームのリソース辞書を内側から順に名前で引く処理 | `src/pdf/interpreter/resource.rs` |
| 解釈器のオプションコンテンツ。グループやメンバーシップ辞書が見えるかどうか（可視性の式を含む）を、マークされたコンテンツ、XObject、注釈について判定する処理 | `src/pdf/interpreter/optional_content.rs` |
| 解釈器の、`/ActualText` を持つマークされたコンテンツ。そのまとまりが描いたノードと、代わりに抽出するテキストを記録する処理 | `src/pdf/interpreter/actual_text.rs` |
| 標準 14 フォントの文字幅 | `src/pdf_base14.rs` |
| フォント。エンコーディング、文字幅、CMap から文字の読み方を組み立て、埋め込みフォントの字形を輪郭にする | `src/pdf/font.rs` |
| フォント名。サブセットの印を外した名前、CSS のフォントの並び、記号フォントの代わり、文字を輪郭で描くかどうか | `src/pdf/font_name.rs` |
| 入力欄。選択肢、表示用の文字列、既定の外観の文字列とその塗りの色 | `src/pdf/form.rs` |
| 読み込みと壊れたファイルの修復。相互参照表の作り直し、ストリームの長さ、暗号フィルター | `src/pdf/load.rs` |
| 外観を持たない注釈に描く外観。フリーテキスト、線、多角形、インク、線の端 | `src/pdf/annotation.rs` |
| 描いたノードの描画モード、ノックアウトグループ、輝度マスク | `src/pdf/blend.rs` |
| CMap。ToUnicode の対応表と埋め込みの CID CMap | `src/pdf/cmap.rs` |
| 色空間。成分の数と sRGB への変換 | `src/pdf/color.rs` |
| コンテンツストリーム。ASCIIHex とページの上限内での寛容な復号、長いストリームを演算子の境目で区切る処理、コメント、トークンの検索 | `src/pdf/content.rs` |
| 文書とページの情報。継承されるページの箱、ユーザー単位、リソースとページの行列、隠すオプションコンテンツ、地理空間のビューポート、埋め込みファイル、署名、XFA | `src/pdf/document.rs` |
| シェーディング、転送関数、色合いに使う関数（サンプル、指数、つなぎ合わせ、計算機） | `src/pdf/function.rs` |
| 画像のサンプル。PNG 予測子、大きさまでの補い、ステンシルマスク、JPX のマット、ソフトマスク付きの縮小拡大 | `src/pdf/image.rs` |
| 画像のデータ。インライン画像、CCITT ファクスと壊れた行の修復、JBIG2、JPEG、カラーキーのマスク、ソフトマスクとその転送関数 | `src/pdf/codec.rs` |
| メッシュのシェーディング。三角形とパッチのメッシュを読み、三角形に分ける | `src/pdf/mesh.rs` |
| シェーディング。軸方向と放射状のグラデーションの延長、関数によるシェーディングをセルで描く処理、円が互いに含まれない放射状のシェーディング、メッシュの三角形のノード | `src/pdf/shading.rs` |
| 単体テスト用のフォント | `src/pdf/font_test_data.rs` |
| テスト | `tests/conversion.rs`（`pdf`）、`tests/visual_verification.rs`（`pdf`）、`tests/reverse.rs`（`pdf`） |
| サンプル | `samples/source/sample.pdf`。`scripts/make_samples.py` の `build_pdf` で作ります |

### Excel（XLSX） {#by-format-xlsx}

| 変えたいもの | 見る場所 |
|---|---|
| シート、セル、印刷範囲、ページ | `src/ooxml/xlsx.rs` の `convert` と `convert_bytes` |
| シート上のグラフ | `src/ooxml/chart.rs` |
| ZIP パッケージを開く処理 | `src/ooxml/package.rs` |
| `.xls` と `.xlsb` | `src/ooxml/xls.rs`、`src/ooxml/xlsb.rs` |
| テスト | `tests/conversion.rs`（`xlsx`）、`tests/reverse.rs`（`xlsx`） |
| サンプル | `samples/source/sample.xlsx`。`scripts/make_samples.py` の `build_xlsx` で作ります |

### reverse {#by-format-reverse}

| 変えたいもの | 見る場所 |
|---|---|
| どの拡張子でどの形式を書き出すか | `src/reverse/mod.rs` の `ReverseFormat` |
| SVG ページの読み込み | `src/svg/reader.rs` |
| PowerPoint、Word、Excel、PDF | `src/reverse/mod.rs` の `write_pptx`、`write_docx`、`write_xlsx`、`write_pdf` |
| draw.io と、埋め込まれたソースからの編集できる図形 | `src/reverse/mod.rs` の `write_drawio`。`src/svg/reader.rs` の `extract_embedded_source` |
| ページにソースを入れる処理（`--embed-drawio-source`） | `src/svg.rs` の `write_page` |
| CAD と 3D のファイル | `src/cad/` の各形式の `writer` モジュール（例: `src/cad/dxf/`） |
| テスト | `tests/reverse.rs`。`drawio`、`dxf`、`pptx` などの語で 1 つの出力先だけを実行できます。`--editable` は `tests/reverse_editable.rs` と `tests/reverse_roundtrip.rs` |

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **`src/document/` は 1 つのモジュールではない。** 各ファイルがそれぞれ独立した読み込み処理です。フォルダー全体ではなく、自分のフォーマットのファイルを読んでください。

> [!WARNING]
> **非公開のモジュールは公開 API ではない。** `convert`、`drawio`、`ooxml`、`pdf`、`reverse` は `src/lib.rs` で非公開です。呼び出し側とバインディングにとって安定しているのは、`lib.rs` が再公開しているものだけです。

> [!WARNING]
> **このページを完全に保つ。** `src/` のエントリがどれかの言語のこのページから抜けていると、`tests/test_site.py` が失敗します。

## 関連ページ {#related}

- [document-svg の内部](internals.md): 準備、CI が実行するチェック、バインディング、リリース。
- [アーキテクチャ](architecture.md): 変換がこれらのモジュールをどう流れるか。
- [フォーマットを追加する](contributing-format.md): 読み込み処理の追加を、順を追って説明します。
- [リファレンス](https://ryusui-hiro.github.io/document-svg/reference.html): 呼び出し側のための公開 API。
