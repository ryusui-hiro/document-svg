"""Consistency checks for the static project site under site/."""

from html.parser import HTMLParser
import importlib.util
import json
import re
from pathlib import Path
from urllib.parse import urlsplit
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
SITE = ROOT / "site"
SPEC = importlib.util.spec_from_file_location("build_site", ROOT / "scripts/build-site.py")
build = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(build)

CONTENT = json.loads((SITE / "assets/data/content.json").read_text(encoding="utf-8"))
FORMATS = json.loads((SITE / "assets/data/formats.json").read_text(encoding="utf-8"))
LANGS = [lang["code"] for lang in CONTENT["languages"]]
HTML_FILES = sorted(p for p in build.outputs() if p.suffix == ".html")


class Collect(HTMLParser):
    def __init__(self):
        super().__init__()
        self.ids = set()
        self.refs = []
        self.links = {}
        self.meta = {}
        self.h1 = 0
        self.title = ""
        self._in_title = False

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if "id" in attrs:
            self.ids.add(attrs["id"])
        for key in ("href", "src"):
            if attrs.get(key) and tag in ("a", "img", "script", "link"):
                self.refs.append(attrs[key])
        if tag == "link":
            self.links.setdefault(attrs.get("rel"), []).append(attrs)
        if tag == "meta" and attrs.get("content"):
            self.meta[attrs.get("name") or attrs.get("property")] = attrs["content"]
        if tag == "h1":
            self.h1 += 1
        self._in_title = tag == "title"

    def handle_data(self, data):
        if self._in_title:
            self.title += data

    def handle_endtag(self, tag):
        self._in_title = False


def parse(path):
    parser = Collect()
    parser.feed(path.read_text(encoding="utf-8"))
    return parser


def shape(value):
    if isinstance(value, dict):
        return {key: shape(item) for key, item in value.items()}
    if isinstance(value, list):
        return [shape(item) for item in value]
    return type(value).__name__


def test_generated_pages_are_up_to_date():
    def encoded(text):
        return text if isinstance(text, bytes) else text.encode("utf-8")

    stale = [str(path.relative_to(ROOT)) for path, text in build.outputs().items()
             if not path.exists() or path.read_bytes() != encoded(text)]
    assert not stale, "run python3 scripts/build-site.py: " + ", ".join(stale)


def test_home_shows_an_image_traced_into_svg():
    folder = SITE / "assets/samples" / build.SHOWCASE_SAMPLE
    source = ROOT / "samples/source" / build.SAMPLE_SOURCE_FILES[build.SHOWCASE_SAMPLE]
    assert (folder / build.SHOWCASE_PNG).read_bytes() == source.read_bytes()
    assert (folder / "page-0001.svg").is_file()
    for lang in LANGS:
        page = SITE / build.LANG_DIRS[lang] / "index.html"
        html = page.read_text(encoding="utf-8")
        assert 'id="image-to-svg"' in html, lang
        refs = parse(page).refs
        prefix = "../" if build.LANG_DIRS[lang] else ""
        for name in (build.SHOWCASE_PNG, "page-0001.svg"):
            assert f"{prefix}assets/samples/{build.SHOWCASE_SAMPLE}/{name}" in refs, (lang, name)
        assert "Codex" in CONTENT["strings"][lang]["home"]["imageToSvg"]["note"], lang


def test_every_language_has_the_same_strings():
    reference = shape(CONTENT["strings"][LANGS[0]])
    for lang in LANGS[1:]:
        assert shape(CONTENT["strings"][lang]) == reference, lang


def test_every_page_exists_in_every_language():
    pages = [filename for _, filename in build.PAGES] + list(build.GUIDE_FILES.values())
    assert len(HTML_FILES) == len(pages) * len(build.LANG_DIRS)
    for lang, folder in build.LANG_DIRS.items():
        for filename in pages:
            assert (SITE / folder / filename).is_file(), (lang, filename)


def test_local_links_and_anchors_resolve():
    ids = {path: parse(path).ids for path in HTML_FILES}
    for path in HTML_FILES:
        for ref in parse(path).refs:
            parts = urlsplit(ref)
            if parts.scheme or ref.startswith("data:"):
                continue
            target = (path.parent / parts.path).resolve() if parts.path else path
            if target == (SITE / "viewer").resolve():
                continue  # the browser viewer demo is built by scripts/stage-pages.sh at deploy time
            assert target.is_file(), f"{path.relative_to(SITE)} → {ref}"
            if parts.fragment and target.suffix == ".html":
                assert parts.fragment in ids[target], f"{path.relative_to(SITE)} → {ref}"


def test_pages_carry_search_metadata():
    for path in HTML_FILES:
        page = parse(path)
        rel = path.relative_to(SITE)
        assert page.title.strip() and page.h1 == 1, rel
        canonical = page.links["canonical"][0]["href"]
        assert canonical.startswith(build.BASE_URL), rel
        hreflangs = {link["hreflang"] for link in page.links["alternate"] if "hreflang" in link}
        assert hreflangs == set(build.HREFLANG.values()) | {"x-default"}, rel


def test_sitemap_lists_every_page():
    ns = {"sm": "http://www.sitemaps.org/schemas/sitemap/0.9", "xhtml": "http://www.w3.org/1999/xhtml"}
    urls = ET.parse(SITE / "sitemap.xml").findall("sm:url", ns)
    locations = [url.findtext("sm:loc", namespaces=ns) for url in urls]
    viewer_url = build.BASE_URL + "viewer/"
    expected = []
    for path in HTML_FILES:
        page = Collect()
        page.feed(path.read_text(encoding="utf-8"))
        expected.append(page.links["canonical"][0]["href"])
    assert sorted(locations) == sorted(expected + [viewer_url])
    viewer = urls[locations.index(viewer_url)]
    assert not viewer.findall("xhtml:link", ns)  # no translated viewer is published


def test_staged_viewer_has_search_and_sharing_metadata():
    viewer = Collect()
    viewer.feed((ROOT / "examples/static-viewer/index.html").read_text(encoding="utf-8"))
    url = build.BASE_URL + "viewer/"
    assert [link["href"] for link in viewer.links["canonical"]] == [url]
    assert viewer.h1 == 1 and "PDF" in viewer.title and "Office" in viewer.title
    assert build.BASE_URL in viewer.refs
    assert build.BASE_URL + "guide-web.html" in viewer.refs
    assert viewer.meta["og:url"] == url
    assert viewer.meta["og:title"] == viewer.title
    assert viewer.meta["og:description"] == viewer.meta["description"]
    assert viewer.meta["og:image"] == build.OG_IMAGE
    for extension in ("PDF", "DOCX", "XLSX", "PPTX"):
        assert extension in viewer.meta["description"]


def test_every_referenced_sample_is_published():
    for category in FORMATS["categories"]:
        assert set(category["name"]) >= set(LANGS), category["id"]
        for item in category["items"]:
            samples = item.get("sample") or []
            for key in [samples] if isinstance(samples, str) else samples:
                assert (SITE / "assets/samples" / key / "page-0001.svg").is_file(), key
            assert set(item["note"]) >= set(LANGS), item["ext"]
    for tier in ("A", "B", "C", "D"):
        assert set(FORMATS["tiers"][tier]) >= set(LANGS)


def test_structured_data_and_social_card():
    assert (SITE / "assets/og.png").is_file()
    for path in HTML_FILES:
        text = path.read_text(encoding="utf-8")
        assert f'<meta property="og:image" content="{build.OG_IMAGE}" />' in text, path.name
        blocks = text.split('<script type="application/ld+json">')[1:]
        types = [json.loads(block.split("</script>", 1)[0])["@type"] for block in blocks]
        assert "BreadcrumbList" in types, path.name


def test_api_docs_are_generated_for_every_language():
    for lang, name in build.MD_FILES.items():
        text = (ROOT / name).read_text(encoding="utf-8")
        assert text.startswith("# ") and "Do not edit by hand" in text, name
        for section in CONTENT["strings"][lang]["reference"]["sections"]:
            assert f"## {section['title']}" in text, (name, section["id"])


def test_pages_workflow_stages_the_viewer():
    workflow = (ROOT / ".github/workflows/pages.yml").read_text(encoding="utf-8")
    assert "sh scripts/stage-pages.sh _site" in workflow and "path: _site" in workflow
    stage = (ROOT / "scripts/stage-pages.sh").read_text(encoding="utf-8")
    assert '"$OUT/viewer/web/"' in stage


# --- guides: structure and rendering ------------------------------------------

# Guides that follow the full order: summary, before you begin, a quick example,
# the details, pitfalls and related pages. Pages added later can opt in here.
STRUCTURED_GUIDES = ["installation", "quickstart", "real-documents", "cli", "python", "node", "rust", "web", "images", "ai", "llm-input", "responses-api", "annotations", "bindings", "sessions", "grounded-answers", "model-comparison", "meeting-remarks", "inspection-recipes", "work-cards", "motion", "video-read", "layered", "compose", "approval-decks", "workspace", "simtest", "counterexample", "failure-hypotheses", "demonstrations", "motion-fit", "labelled-images", "redraw", "scout", "firmware-trace", "kernel-eval", "improvement-goals", "action-sketches", "conditions", "templates", "ci",
                     "office", "diagrams", "cad", "fabrication", "spatial", "robotlog", "map-updates", "work-plans", "concepts", "reports", "internals", "architecture",
                     "modules", "contributing-format"]
# Guides that end with related pages without the rest of the order.
RELATED_ONLY_GUIDES = ["capabilities", "faq"]


def guide_html(lang, name):
    return (SITE / build.LANG_DIRS[lang] / build.GUIDE_FILES[name]).read_text(encoding="utf-8")


def h2_ids(html):
    import re
    article = html.split('<article class="page-body guide"', 1)[1].split("</article>", 1)[0]
    return re.findall(r'<h2 id="([^"]+)"', article), article


def test_structured_guides_follow_one_order():
    for lang in LANGS:
        for name in STRUCTURED_GUIDES:
            ids, article = h2_ids(guide_html(lang, name))
            where = (lang, name, ids)
            assert ids[0] == "before" and ids[-2:] == ["pitfalls", "related"], where
            assert '<p class="lead">' in article.split('<h2 id="before"', 1)[0], where
            quick = article.split(f'<h2 id="{ids[1]}"', 1)[1].split("<h2 ", 1)[0]
            assert 'class="code-block"' in quick, (where, "the first section after 'before' shows code")
            pitfalls = article.split('<h2 id="pitfalls"', 1)[1].split("<h2 ", 1)[0]
            assert pitfalls.count('class="callout callout-warning"') >= 2, where
            related = article.split('<h2 id="related"', 1)[1]
            assert related.count("<li>") >= 3, where
        for name in RELATED_ONLY_GUIDES:
            ids, _ = h2_ids(guide_html(lang, name))
            assert ids[-1] == "related", (lang, name, ids)


def test_guide_sources_use_the_same_section_ids_in_every_language():
    import re
    for name in build.GUIDE_FILES:
        ids = {}
        for lang in LANGS:
            source = build.guide_source(lang, name)
            if source.exists():
                ids[lang] = re.findall(r"^#{2,3} .*\{#([A-Za-z0-9_-]+)\}\s*$", source.read_text(encoding="utf-8"), re.M)
        assert len({tuple(v) for v in ids.values()}) == 1, (name, ids)


def test_report_ci_example_checks_the_document_and_every_page():
    import shutil
    import subprocess
    from unittest import SkipTest

    examples = set()
    for lang in LANGS:
        source = build.guide_source(lang, "reports").read_text(encoding="utf-8")
        acting = source.split("{#acting}", 1)[1].split("{#keeping}", 1)[0]
        examples.add(acting.split("```bash\n", 1)[1].split("```", 1)[0])
    assert len(examples) == 1
    example = examples.pop()
    assert "> report.json || exit 1" in example
    gate = re.search(r"jq -es '([^']+)' report.json .*?\|\| \{[^}]*exit 1", example, re.S)
    assert gate
    if not shutil.which("jq"):
        raise SkipTest("jq is optional for the guide examples")

    # Exercise the documented filter, without running the shell block or a converter.
    page = {"warning_count": 0, "warnings": []}
    clean = {"converter": "document-svg", "warnings": [], "page_count": 1, "pages": [page]}
    good = json.dumps(clean)
    skipped = json.dumps({**clean, "warnings": ["sheet skipped"]})

    def passes(data):
        return subprocess.run(["jq", "-es", gate[1]], input=data, text=True, capture_output=True,
                              timeout=5).returncode == 0

    assert passes(good)
    for data in ("", "{", skipped, skipped + "\n" + good, good + "\n" + good):
        assert not passes(data), data
    for change in ({"warnings": None}, {"page_count": 0, "pages": []}, {"page_count": 2},
                   {"pages": [{**page, "warning_count": 1, "warnings": ["partial"]}]},
                   {"pages": [{**page, "warnings": ["partial"]}]}, {"pages": [{"warnings": []}]}):
        assert not passes(json.dumps({**clean, **change})), change


def render(text, lang="en"):
    md = build.Markdown(text, lambda href: href, lang)
    return md.render(), md


def test_callouts_render_with_a_localized_label_and_an_icon():
    for lang, label in (("en", "Warning"), ("ja", "注意"), ("zh", "警告")):
        html, _ = render("> [!WARNING]\n> Do **not** do this.\n>\n> - a list item", lang)
        assert html.startswith('<div class="callout callout-warning" role="note"><p class="callout-title"><svg'), html
        assert f"<span>{label}</span>" in html and "<b>not</b>" in html and "<li>a list item</li>" in html
    for kind in ("NOTE", "TIP", "IMPORTANT", "CAUTION"):
        html, _ = render(f"> [!{kind}]\n> text")
        assert f"callout-{kind.lower()}" in html
    html, _ = render("> A plain quote.")
    assert html == '<div class="callout"><p>A plain quote.</p></div>'


def test_code_is_highlighted_at_build_time():
    import re
    cases = {
        "bash": ("docsvg report.pdf --output out  # convert", ['<span class="hl-f">docsvg</span>',
                                                               '<span class="hl-o">--output</span>',
                                                               '<span class="hl-c"># convert</span>']),
        "python": ('from x import y\ndef f():\n    return "s"', ['<span class="hl-k">from</span>',
                                                               '<span class="hl-f">f</span>',
                                                               '<span class="hl-s">&quot;s&quot;</span>']),
        "javascript": ("const a = await f('x') // c", ['<span class="hl-k">const</span>', '<span class="hl-f">f</span>',
                                                        '<span class="hl-s">&#x27;x&#x27;</span>',
                                                        '<span class="hl-c">// c</span>']),
        "json": ('{"a": 1, "b": true}', ['<span class="hl-p">&quot;a&quot;</span>', '<span class="hl-n">1</span>',
                                         '<span class="hl-n">true</span>']),
        "toml": ('[package]\nname = "x"', ['<span class="hl-t">[package]</span>', '<span class="hl-p">name</span>']),
        "yaml": ("on:\n  push: # c\n    run: ${{ x }}", ['<span class="hl-p">push</span>', '<span class="hl-c"># c</span>',
                                                          '<span class="hl-v">${{ x }}</span>']),
        "html": ('<img src="a.svg">', ['<span class="hl-t">&lt;img</span>', '<span class="hl-p">src</span>',
                                       '<span class="hl-s">&quot;a.svg&quot;</span>']),
        "rust": ("fn main() { println!(\"{}\", Path::new(1)); }", ['<span class="hl-k">fn</span>',
                                                                     '<span class="hl-f">println!</span>',
                                                                     '<span class="hl-t">Path</span>']),
    }
    for lang, (code, spans) in cases.items():
        html, _ = render(f"```{lang}\n{code}\n```")
        for span in spans:
            assert span in html, (lang, span, html)
    html, _ = render("```text\nplain <b>\n```")
    assert "hl-" not in html and "plain &lt;b&gt;" in html
    # Highlighting adds markup only: without the spans, the block is the escaped source again.
    source = "for f in *.pdf; do\n  docsvg \"$f\" --output \"out/${f%.pdf}\" # <b>\ndone"
    html, _ = render(f"```bash\n{source}\n```")
    code = html.split("<code", 1)[1].split(">", 1)[1].split("</code>", 1)[0]
    assert re.sub(r'<span class="hl-[a-z]">|</span>', "", code) == build.e(source)


def test_every_guide_has_an_on_this_page_list_of_its_headings():
    import re
    for lang in LANGS:
        for name in build.GUIDE_FILES:
            html = guide_html(lang, name)
            ids, article = h2_ids(html)
            toc = html.split('<aside class="page-toc">', 1)[1].split("</aside>", 1)[0]
            assert build.GUIDE_TOC_LABEL[lang] in toc, (lang, name)
            targets = re.findall(r'data-target="([^"]+)"', toc)
            assert [t for t in targets if t in ids] == ids, (lang, name)
            for target in targets:
                assert f'id="{target}"' in article, (lang, name, target)
            assert 'class="tab-panel"' not in toc


def test_tabs_render_every_panel_without_javascript():
    html, md = render("<!-- tabs -->\n### Python\n\n```python\nx = 1\n```\n\n### Node.js\n\n```javascript\nx\n```\n<!-- /tabs -->")
    assert html.count('role="tabpanel"') == 2 and '<div class="tab-list" role="tablist" hidden>' in html
    assert 'aria-controls="python"' in html and '<h3 class="tab-label">Node.js</h3>' in html
    assert md.toc == []  # tab labels are not sections


def test_pager_follows_the_sidebar_order():
    import re
    order = [filename for _, pages in build.GUIDE_GROUPS for _, filename in pages]
    for lang in LANGS:
        for i, filename in enumerate(order):
            html = (SITE / build.LANG_DIRS[lang] / filename).read_text(encoding="utf-8")
            pager = html.split('<nav class="guide-pager"', 1)[1].split("</nav>", 1)[0]
            prev = re.search(r'class="pager-prev plain" href="([^"]+)"', pager)
            nxt = re.search(r'class="pager-next plain" href="([^"]+)"', pager)
            assert (prev.group(1) if prev else None) == (order[i - 1] if i else None), (lang, filename)
            assert (nxt.group(1) if nxt else None) == (order[i + 1] if i + 1 < len(order) else None), (lang, filename)


def code_excerpts(text):
    """(info path, lines) of every fenced block whose info string names a repository file."""
    import re
    blocks, lines, i = [], text.splitlines(), 0
    while i < len(lines):
        m = re.fullmatch(r"\s*```\w+ (\S+)\s*", lines[i])
        i += 1
        if not m:
            continue
        body = []
        while i < len(lines) and not lines[i].strip().startswith("```"):
            body.append(lines[i])
            i += 1
        blocks.append((m.group(1), body))
    return blocks


def test_code_excerpts_still_match_the_files_they_name():
    # A block like ```rust src/x.rs must be lines of that file, in order and next to each other, so the
    # walkthrough cannot drift from the code. A line of just "// …" or "# …" marks a cut between pieces.
    checked = {}
    for lang in LANGS:
        checked[lang] = 0
        for source in sorted((build.GUIDE_DIR / build.GUIDE_LANG_DIRS[lang]).glob("*.md")):
            for path, body in code_excerpts(source.read_text(encoding="utf-8")):
                target = ROOT / path
                assert target.is_file(), (source.name, path)
                file_lines = [line.strip() for line in target.read_text(encoding="utf-8").splitlines()]
                pieces, piece = [], []
                for line in body:
                    if line.strip() in ("// …", "# …"):
                        pieces.append(piece)
                        piece = []
                    else:
                        piece.append(line.strip())
                pieces.append(piece)
                for piece in filter(None, pieces):
                    found = any(file_lines[k:k + len(piece)] == piece for k in range(len(file_lines)))
                    assert found, (lang, source.name, path, piece[0])
                checked[lang] += 1
    assert checked["en"] >= 12 and len(set(checked.values())) == 1, checked


def test_excerpts_show_and_link_their_source_file():
    html, _ = render("```rust src/convert.rs\nfn main() {}\n```")
    assert '<span class="lang-tag">rust<a class="code-path" href="https://github.com/ryusui-hiro/document-svg/blob/main/src/convert.rs"' in html
    assert '<code class="language-rust">' in html


def test_architecture_diagrams_are_drawn_from_their_sources():
    import subprocess
    import sys
    result = subprocess.run([sys.executable, str(ROOT / "scripts/make-diagrams.py"), "--check"],
                            capture_output=True, text=True)
    assert result.returncode == 0, result.stderr
    manifest = json.loads((SITE / "assets/diagrams/manifest.json").read_text(encoding="utf-8"))
    assert manifest["docsvg"].startswith("docsvg ")
    for lang in LANGS:
        html = guide_html(lang, "architecture")
        for name in ("pipeline", "after"):
            src = f'{build.LANG_DIRS[lang] and "../"}assets/diagrams/{name}.{lang}.svg'
            assert f'<img src="{src}"' in html, (lang, name)
            svg = (SITE / f"assets/diagrams/{name}.{lang}.svg").read_text(encoding="utf-8")
            assert 'data-source-format="drawio"' in svg


def test_formats_page_has_a_summary_matrix_and_field_filters():
    import re
    categories = FORMATS["categories"]
    items = [item for c in categories for item in c["items"]]
    for lang in LANGS:
        html = (SITE / build.LANG_DIRS[lang] / "formats.html").read_text(encoding="utf-8")
        matrix = html.split('<section id="matrix"', 1)[1].split("</section>", 1)[0]
        rows = re.findall(r'<tr><th scope="row"><a href="#([^"]+)" data-category="\1">', matrix)
        assert rows == [c["id"] for c in categories], lang
        total = matrix.split("<tfoot>", 1)[1]
        cells = re.findall(r"<td>([^<]+)</td>", total)
        assert [c.replace(",", "") for c in cells] == [str(sum(1 for i in items if i["forward"])),
                                                       str(sum(1 for i in items if i["reverse"]))], (lang, cells)
        chips = re.findall(r'<button type="button" data-category="([^"]*)" aria-pressed="(true|false)">', html)
        assert chips == [("", "true")] + [(c["id"], "false") for c in categories], lang


def test_search_index_covers_every_page_and_links_resolve():
    from urllib.parse import unquote
    formats_total = sum(len(c["items"]) for c in FORMATS["categories"])
    for lang in LANGS:
        folder = SITE / build.LANG_DIRS[lang]
        index = json.loads((SITE / f"assets/search/{lang}.json").read_text(encoding="utf-8"))
        assert index["lang"] == lang
        entries = index["entries"]
        assert all(len(x) == 4 and all(isinstance(v, str) for v in x) for x in entries)
        pages = {x[2].split("#")[0].split("?")[0] for x in entries}
        expected = {f for _, f in build.PAGES} | set(build.GUIDE_FILES.values())
        assert pages == expected, (lang, expected ^ pages)
        for _, _, link, _ in entries:
            page, _, anchor = link.partition("#")
            if "?" in page:
                page, _, query = page.partition("?")
                assert page == "formats.html" and query.startswith("q=") and unquote(query[2:]), link
            if anchor:
                assert f'id="{anchor}"' in (folder / page).read_text(encoding="utf-8"), (lang, link)
        assert sum(1 for x in entries if "?q=" in x[2]) == formats_total
        # Navigation is not indexed: the sidebar's group labels never become text of a guide section.
        internals = [x for x in entries if x[2] == "internals.html#map"]
        assert internals and "src/convert.rs" in internals[0][3], lang
        assert not any(build.GUIDE_GROUP_LABELS[lang]["develop"] in x[3] for x in entries if x[2] == "internals.html#before")


def test_every_page_has_search_a_theme_switch_and_no_theme_flash():
    for path in HTML_FILES:
        html = path.read_text(encoding="utf-8")
        head = html.split("</head>", 1)[0]
        assert build.THEME_SCRIPT in head and head.index(build.THEME_SCRIPT) < head.index("assets/style.css"), path
        assert 'class="theme-toggle" hidden aria-pressed="false"' in html, path
        lang = html.split('data-lang="', 1)[1].split('"', 1)[0]
        assert f'class="search-open" hidden aria-haspopup="dialog" data-index="' in html, path
        target = html.split('data-index="', 1)[1].split('"', 1)[0]
        assert (path.parent / target).resolve() == (SITE / f"assets/search/{lang}.json").resolve(), path


def test_code_callouts_and_tables_look_the_same_on_every_page():
    import re
    for path in HTML_FILES:
        html = path.read_text(encoding="utf-8")
        main = html.split('<main id="main"', 1)[1].split("</main>", 1)[0]
        # Every code block, guide or not, is the highlighted block with the language and a copy button.
        assert main.count("<pre") == main.count('<div class="code-block">'), path
        # Notes outside the guides are the same callouts: no box of their own.
        assert "trace-note" not in main, path
        assert main.count('<div class="how-box">') == len(re.findall(
            r'<div class="callout callout-note" role="note"><p class="callout-title is-named">.*?</p><div class="how-box">',
            main)), path
        # On a phone a stacked table labels each cell with its column.
        for table in re.findall(r'<table class="[^"]*\bstack\b[^"]*">(.*?)</table>', main, re.S):
            cells = re.findall(r"<td(?: [^>]*)?>", table)
            assert cells and all("data-label=" in c for c in cells), path


def test_home_lists_its_sections():
    import re
    for lang in LANGS:
        html = (SITE / build.LANG_DIRS[lang] / "index.html").read_text(encoding="utf-8")
        jump = html.split('<nav class="wrap page-jump"', 1)[1].split("</nav>", 1)[0]
        targets = re.findall(r'<a href="#([^"]+)">', jump)
        assert len(targets) == 9 and all(f'<section id="{t}"' in html for t in targets), (lang, targets)


def test_module_map_lists_every_entry_of_src_in_every_language():
    entries = sorted(f"src/{p.name}/" if p.is_dir() else f"src/{p.name}" for p in (ROOT / "src").iterdir()
                     if not p.name.startswith("."))
    for lang in LANGS:
        text = build.guide_source(lang, "modules").read_text(encoding="utf-8")
        missing = [entry for entry in entries if f"`{entry}`" not in text]
        assert not missing, (lang, missing)


def test_module_map_by_format_tables_name_files_that_exist():
    for lang in LANGS:
        text = build.guide_source(lang, "modules").read_text(encoding="utf-8")
        section = text.split("{#by-format}", 1)[1].split("{#pitfalls}", 1)[0]
        paths = set(re.findall(r"`((?:src|tests|samples|scripts)/[^`<>*]+?)`", section))
        assert len(paths) > 20, lang
        missing = sorted(path for path in paths if not (ROOT / path).exists())
        assert not missing, (lang, missing)


def test_changelog_page_lists_every_entry_under_a_format_in_every_language():
    entries = build.changelog_entries()
    assert len(entries) > 200
    placed = sum(len(build.changelog_groups(entry)) for entry in entries)
    for lang in LANGS:
        html = (SITE / build.LANG_DIRS[lang] / "changelog.html").read_text(encoding="utf-8")
        assert html.count('class="cl-entry"') == placed, lang
        for ident, _ in build.CHANGELOG_GROUPS:
            assert ident in build.CHANGELOG_LABELS[lang], (lang, ident)
