#!/usr/bin/env python3
"""Render the project site (site/) into static HTML, one folder per language.

Every page is written as complete HTML so search engines and people without
JavaScript see the same content. The copy comes from site/assets/data/
content.json and the format list from formats.json; edit those, then run:

    python3 scripts/build-site.py          # rewrite the generated files
    python3 scripts/build-site.py --check  # fail if they are out of date

English lives at the site root, Japanese under ja/ and Chinese under zh/.
assets/app.js only adds behaviour (search, tabs, the sidebar) on top.
"""

import argparse
from html import escape
from html.parser import HTMLParser
import html as html_lib
import json
from pathlib import Path
import re
import sys
import textwrap
from urllib.parse import quote

ROOT = Path(__file__).resolve().parents[1]
SITE = ROOT / "site"
BASE_URL = "https://ryusui-hiro.github.io/document-svg/"
REPO = "https://github.com/ryusui-hiro/document-svg"
REPO_RAW = REPO + "/blob/main/samples/source/"
# Social preview card; assets/og.svg is its source.
OG_IMAGE = BASE_URL + "assets/og.png"
# The standalone browser viewer is staged separately and is currently English-only.
VIEWER_URL = BASE_URL + "viewer/"
# Google Search Console ownership token for the URL-prefix property above; public by design.
GOOGLE_SITE_VERIFICATION = "sye-NAawOjxnr-8EcugowaQyv_USJT87rgJIHBKPo3w"

PAGES = [
    ("home", "index.html"),
    ("useCases", "use-cases.html"),
    ("formats", "formats.html"),
    ("samples", "samples.html"),
    ("examples", "examples.html"),
    ("start", "start.html"),
    ("reference", "reference.html"),
    ("safety", "safety.html"),
    ("ai", "ai.html"),
]
# Language code → folder under site/ and the hreflang / og:locale values.
LANG_DIRS = {"en": "", "ja": "ja/", "zh": "zh/"}
HREFLANG = {"en": "en", "ja": "ja", "zh": "zh-Hans"}
OG_LOCALE = {"en": "en_US", "ja": "ja_JP", "zh": "zh_CN"}
LANG_LABEL = {"en": "EN", "ja": "日本語", "zh": "中文"}

# The top bar: what a first-time visitor looks for, in the order they look.
NAV = [("useCases", "use-cases.html"), ("examples", "examples.html"), ("samples", "samples.html"),
       ("docs", "docs.html"), ("formats", "formats.html")]
# Pages reached from the documentation, so the top bar marks "Docs" on them.
DOC_KEYS = {"docs", "start", "reference", "safety", "ai"}
PACKAGE_PAGES = [
    ("pypi", "https://pypi.org/project/document-svg/", "python -m pip install document-svg"),
    ("npm", "https://www.npmjs.com/package/document-svg", "npm install document-svg"),
    ("crates", "https://crates.io/crates/document-svg", "cargo add document-svg"),
    ("releases", "https://github.com/ryusui-hiro/document-svg/releases/latest", "docsvg --version"),
]
# The few-shot example: two docsvg conversions and the model's answer, copied to the site.
FEW_SHOT_FILES = [("example1", "examples/order-fulfillment.svg"), ("example2", "examples/invoice-approval.svg"),
                  ("answer", "response/return-handling.svg")]
HERO_PAGE = "pptx/page-0002.svg"  # copied from samples/svg by outputs()

HOME_SAMPLES = ["pptx", "xlsx", "drawio", "dxf", "stl", "chart"]
USAGE_TAB_ORDER = ["cli", "node", "python", "rust"]

SAMPLE_SOURCE_FILES = {
    "pdf": "sample.pdf", "pptx": "sample.pptx", "xlsx": "sample.xlsx", "docx": "sample.docx",
    "project-xml": "sample.project.xml", "html": "sample.html", "adoc": "sample.adoc",
    "markdown": "sample-table.md", "drawio": "sample.drawio", "plantuml": "sample.puml",
    "d2": "sample.d2", "dot": "sample-architecture.dot", "mermaid": "sample-sequence.mmd",
    "dxf": "sample.dxf", "gerber": "sample.gbr", "hpgl": "sample.plt", "gcode": "sample.nc",
    "excellon": "sample.drl", "stl": "sample.stl", "obj": "sample.obj", "ply": "sample.ply",
    "step": "sample.step", "ifc": "sample.ifc", "ifczip": "sample.ifczip", "msh": "sample.msh",
    "su2": "sample.su2", "vtk": "sample.vtk", "csv": "sample.csv", "toml": "sample.toml",
    "yaml": "sample.yaml", "generic-xml": "sample-config.xml", "properties": "sample.properties",
    "bpmn": "sample.bpmn", "dmn": "sample.dmn", "cmmn": "sample.cmmn", "reqif": "sample.reqif",
    "xmi": "sample.xmi", "chart": "sample-metrics.chart.json", "tex": "sample-math.tex",
    "qr": "sample-qr.qr", "raster": "sample-signature.png", "esri-grid": "sample-elevation.asc",
    "dbf": "sample-parcels.dbf", "json-text-seq": "sample.jsons", "geojson-seq": "sample.geojsons",
    "topojson": "sample.topojson", "gpkg": "sample.gpkg", "gpkg-tiles": "sample.gpkg",
    "raster-tones": "codex-lighthouse.png",
}
# Gallery card titles for sample keys whose format row has no matching extension token.
SAMPLE_TITLES = {"raster-tones": "PNG (Codex image, 8 tones)"}
# The home page's image-to-SVG section shows this sample's source PNG, copied
# beside its SVG, next to the trace. The command is the one make_samples.py runs.
SHOWCASE_SAMPLE = "raster-tones"
SHOWCASE_PNG = "source.png"
SHOWCASE_COMMAND = "docsvg codex-lighthouse.png --output out --raster-tones 8"

ICON = ("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 100 100'%3E"
        "%3Crect width='100' height='100' rx='20' fill='%233454d1'/%3E%3Ctext x='50' y='62' "
        "font-size='46' text-anchor='middle' fill='white' font-family='sans-serif'%3ES%3C/text%3E%3C/svg%3E")


def e(text):
    return escape(str(text), quote=True)


def ext_tokens(ext):
    return [token.strip() for token in ext.split("/") if token.strip()]


def number(n, lang):
    return f"{n:,}"


class Page:
    """Renders one page in one language."""

    def __init__(self, content, formats, lang, key, filename):
        self.content = content
        self.formats = formats
        self.lang = lang
        self.key = key
        self.filename = filename
        self.s = content["strings"][lang]
        self.prefix = "../" if LANG_DIRS[lang] else ""

    # --- links -------------------------------------------------------------

    def href(self, target):
        """Resolve a link from content.json relative to this page's folder."""
        if target.startswith(("http:", "https:", "#")) or ".html" in target:
            return target
        return self.prefix + target  # assets/…, llms.txt: shared at the site root

    def link(self, target, text, cls=None):
        attrs = f' class="{cls}"' if cls else ""
        rel = ' rel="noopener"' if target.startswith("http") else ""
        return f'<a href="{e(self.href(target))}"{attrs}{rel}>{e(text)}</a>'

    def lang_href(self, lang):
        """This page in another language, relative to this page."""
        return self.prefix + LANG_DIRS[lang] + self.filename

    def url_of(self, filename, lang=None):
        name = "" if filename == "index.html" else filename
        return BASE_URL + LANG_DIRS[lang or self.lang] + name

    def url(self, lang=None):
        lang = lang or self.lang
        name = "" if self.filename == "index.html" else self.filename
        return BASE_URL + LANG_DIRS[lang] + name

    # --- shared pieces -----------------------------------------------------

    def head(self):
        meta = self.s[self.key]["meta"]
        alternates = "\n".join(
            f'<link rel="alternate" hreflang="{HREFLANG[lang]}" href="{self.url(lang)}" />' for lang in LANG_DIRS
        )
        site = self.s["site"]
        crumbs = [{"@type": "ListItem", "position": 1, "name": "document-svg", "item": self.url_of("index.html")}]
        if self.key != "home":
            crumbs.append({"@type": "ListItem", "position": 2, "name": site["nav"][self.key], "item": self.url()})
        structured = ('\n<script type="application/ld+json">'
                      + json.dumps({"@context": "https://schema.org", "@type": "BreadcrumbList",
                                    "itemListElement": crumbs}, ensure_ascii=False) + "</script>")
        if self.key == "home":
            data = {
                "@context": "https://schema.org",
                "@type": "SoftwareApplication",
                "name": "document-svg",
                "alternateName": "docsvg",
                "description": meta["description"],
                "url": self.url(),
                "inLanguage": HREFLANG[self.lang],
                "applicationCategory": "DeveloperApplication",
                "operatingSystem": "Windows, macOS, Linux",
                "license": REPO + "/blob/main/LICENSE",
                "isAccessibleForFree": True,
                "offers": {"@type": "Offer", "price": "0", "priceCurrency": "USD"},
                "codeRepository": REPO,
                "image": OG_IMAGE,
                "sameAs": [
                    REPO,
                    "https://www.npmjs.com/package/document-svg",
                    "https://pypi.org/project/document-svg/",
                    "https://crates.io/crates/document-svg",
                ],
            }
            structured += ('\n<script type="application/ld+json">'
                           + json.dumps(data, ensure_ascii=False) + "</script>")
        return f"""<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>{e(meta['title'])}</title>
<meta name="description" content="{e(meta['description'])}" />
<link rel="canonical" href="{self.url()}" />
{alternates}
<link rel="alternate" hreflang="x-default" href="{self.url('en')}" />
<meta property="og:type" content="website" />
<meta property="og:site_name" content="document-svg" />
<meta property="og:title" content="{e(meta['title'])}" />
<meta property="og:description" content="{e(meta['description'])}" />
<meta property="og:url" content="{self.url()}" />
<meta property="og:locale" content="{OG_LOCALE[self.lang]}" />
<meta property="og:image" content="{OG_IMAGE}" />
<meta property="og:image:width" content="1200" />
<meta property="og:image:height" content="630" />
<meta property="og:image:alt" content="{e(site['ogImageAlt'])}" />
<meta name="twitter:card" content="summary_large_image" />
<meta name="google-site-verification" content="{GOOGLE_SITE_VERIFICATION}" />
<link rel="icon" href="{ICON}" />
{THEME_SCRIPT}
<link rel="stylesheet" href="{self.prefix}assets/style.css" />
<link rel="alternate" type="text/plain" href="{self.prefix}llms.txt" title="llms.txt" />{structured}
</head>"""

    def header(self):
        nav = self.s["site"]["nav"]
        links = []
        for key, filename in NAV:
            here = key == self.key or (key == "docs" and self.key in DOC_KEYS)
            current = ' aria-current="page"' if here else ""
            links.append(f'<a href="{filename}"{current}>{e(nav[key])}</a>')
        links.append(self.link(REPO, nav["github"]))
        langs = []
        for lang in LANG_DIRS:
            current = ' aria-current="true"' if lang == self.lang else ""
            langs.append(f'<a href="{self.lang_href(lang)}" hreflang="{HREFLANG[lang]}" '
                         f'lang="{HREFLANG[lang]}" data-lang="{lang}"{current}>{LANG_LABEL[lang]}</a>')
        t = SEARCH_LABELS[self.lang]
        data = " ".join(f'data-{k}="{e(v)}"' for k, v in t.items() if k != "open")
        tools = (f'<div class="top-tools">'
                 f'<button type="button" class="search-open" hidden aria-haspopup="dialog" '
                 f'data-index="{self.prefix}assets/search/{self.lang}.json" {data} aria-label="{e(t["open"])}" '
                 f'aria-keyshortcuts="/" title="{e(t["shortcut"])}">'
                 f'{SEARCH_ICON}<span class="search-label">{e(t["open"])}</span><kbd>/</kbd></button>'
                 f'<button type="button" class="theme-toggle" hidden aria-pressed="false" '
                 f'aria-label="{e(THEME_LABEL[self.lang])}" title="{e(THEME_LABEL[self.lang])}">{THEME_ICON}</button></div>')
        return f"""<header id="site-header" class="topbar">
<div class="topbar-inner">
<a class="brand plain" href="index.html">document-svg</a>
<nav class="topnav" aria-label="{e(nav['home'])}">{''.join(links)}</nav>
{tools}
<div class="langswitch" role="group" aria-label="Language">{''.join(langs)}</div>
</div>
</header>"""

    def footer(self):
        f = self.s["site"]["footer"]
        links = [
            self.link(REPO, f["repo"]),
            self.link(REPO + "/releases", f["releases"]),
            self.link(REPO + "/tree/main/docs", f["docs"]),
            self.link(REPO + "/blob/main/docs/SUPPORT.md", f["support"]),
            self.link(REPO + "/blob/main/docs/ARCHITECTURE.md", f["architecture"]),
        ]
        return f"""<footer id="site-footer" class="wrap">
<div class="footer-links">{''.join(links)}</div>
<p>{e(f['tagline'])}</p>
</footer>"""

    def sidebar(self, entries):
        toc = self.s["site"]["toc"]
        items = "".join(f'<li><a href="#{e(i)}" data-target="{e(i)}">{e(label)}</a></li>' for i, label in entries)
        return (f'<details class="sidenav" open><summary>{e(toc)}</summary>'
                f'<nav aria-label="{e(toc)}"><ol>{items}</ol></nav></details>')

    def with_sidebar(self, entries, body):
        return (f'<main id="main" class="wrap page-grid">{self.sidebar(entries)}'
                f'<article class="page-body">{"".join(body)}</article></main>')

    def page_head(self, title, description):
        return f'<div class="page-head"><h1>{e(title)}</h1><p>{e(description)}</p></div>'

    def link_list(self, links):
        links = [link for link in (links or []) if link]
        if not links:
            return ""
        return '<p class="text-links">' + "".join(self.link(l["href"], l["label"] + " →") for l in links) + "</p>"

    def card(self, item, target=None):
        inner = (f'<div class="ico" aria-hidden="true">{e(item["icon"])}</div>'
                 f'<h3>{e(item["title"])}</h3><p>{e(item.get("description") or item["summary"])}</p>')
        if target:
            return f'<a class="usecase-card plain linked" href="{e(target)}">{inner}</a>'
        return f'<div class="usecase-card">{inner}</div>'

    def samples_by_category(self):
        seen = set()
        groups = []
        for cat in self.formats["categories"]:
            cards = []
            for item in cat["items"]:
                keys = item.get("sample") or []
                keys = [keys] if isinstance(keys, str) else keys
                tokens = ext_tokens(item["ext"])
                for i, key in enumerate(keys):
                    if key in seen:
                        continue
                    seen.add(key)
                    if key in SAMPLE_TITLES:
                        title = SAMPLE_TITLES[key]
                    elif len(keys) == 1:
                        title = item["ext"].split()[0]
                    else:
                        title = tokens[i] if i < len(tokens) else key
                    cards.append((key, title, cat))
            if cards:
                groups.append((cat, cards))
        return groups

    def gallery_card(self, key, title, cat):
        s = self.s["samples"]
        svg = f"{self.prefix}assets/samples/{key}/page-0001.svg"
        alt = f"{title} — {cat['name'][self.lang]}"
        links = f'<a href="{svg}" target="_blank" rel="noopener">{e(s["viewSvg"])}</a>'
        if key in SAMPLE_SOURCE_FILES:
            links += (f'<a href="{REPO_RAW + SAMPLE_SOURCE_FILES[key]}" target="_blank" rel="noopener">'
                      f'{e(s["viewSource"])}</a>')
        return (f'<div class="gallery-card"><div class="gallery-thumb">'
                f'<img alt="{e(alt)}" src="{svg}" loading="lazy" width="220" height="165" /></div>'
                f'<div class="gallery-body"><h3>{e(title)}</h3>'
                f'<div class="ext-tag">{e(cat["name"][self.lang])}</div>'
                f'<div class="gallery-links">{links}</div></div></div>')

    def image_to_svg(self):
        """Before/after of the Codex sample: the PNG next to the SVG docsvg traced from it."""
        t = self.s["home"]["imageToSvg"]
        folder = f"{self.prefix}assets/samples/{SHOWCASE_SAMPLE}/"
        png, svg = folder + SHOWCASE_PNG, folder + "page-0001.svg"

        def panel(src, label, meta, cls):
            return (f'<figure class="trace-panel {cls}"><div class="trace-frame">'
                    f'<img src="{src}" alt="{e(label)}" width="512" height="512" loading="lazy" decoding="async" /></div>'
                    f"<figcaption><b>{e(label)}</b><span>{e(meta)}</span></figcaption></figure>")

        def zoom(src, label, cls):
            return (f'<figure class="trace-zoom {cls}"><div class="zoom-frame" aria-hidden="true">'
                    f'<img src="{src}" alt="" width="512" height="512" loading="lazy" decoding="async" /></div>'
                    f"<figcaption>{e(label)}</figcaption></figure>")

        links = self.link_list([
            {"href": f"assets/samples/{SHOWCASE_SAMPLE}/page-0001.svg", "label": t["svgLink"]},
            {"href": REPO_RAW + SAMPLE_SOURCE_FILES[SHOWCASE_SAMPLE], "label": t["sourceLink"]},
            {"href": "reference.html#cli", "label": t["optionsLink"]},
        ])
        return (f'<div class="trace-compare">{panel(png, t["beforeLabel"], t["beforeMeta"], "is-raster")}'
                f'{panel(svg, t["afterLabel"], t["afterMeta"], "is-vector")}</div>'
                f'<h3 class="trace-subhead">{e(t["zoomTitle"])}</h3>'
                f'<div class="trace-zooms">{zoom(png, t["zoomBefore"], "is-raster")}'
                f'{zoom(svg, t["zoomAfter"], "is-vector")}</div>'
                f'<div class="usage-snippet trace-command"><h3>{e(t["commandCaption"])}</h3>'
                f"{code_block_html(SHOWCASE_COMMAND, 'bash')}</div>"
                + callout_html("note", "<p>" + e(t["note"]) + "</p>", self.lang) + links)

    def tier_legend(self):
        chips = "".join(
            f'<div class="tier-chip"><div class="tier-badge {t}">{t}</div>'
            f'<span>{e(self.formats["tiers"][t][self.lang])}</span></div>' for t in "ABCD")
        return f'<div class="tier-legend">{chips}</div>'

    @staticmethod
    def tier_pill(value):
        if not value:
            return '<span class="tier-pill none">—</span>'
        letter = value.strip()[0]
        cls = letter if letter in "ABCD" else "none"
        return f'<span class="tier-pill {cls}">{e(value)}</span>'

    # --- pages -------------------------------------------------------------

    def home(self):
        h = self.s["home"]
        items = [item for cat in self.formats["categories"] for item in cat["items"]]
        extensions = {t.lower() for item in items if item["forward"] for t in ext_tokens(item["ext"]) if t.startswith(".")}
        stats = [
            (sum(1 for i in items if i["forward"]), h["stats"]["formats"]),
            (len(extensions), h["stats"]["extensions"]),
            (sum(1 for i in items if i["reverse"]), h["stats"]["reverse"]),
            (0, h["stats"]["uploads"]),
        ]
        stat_html = "".join(f'<div class="stat"><b>{number(n, self.lang)}</b><span>{e(label)}</span></div>' for n, label in stats)
        by_key = {key: (key, title, cat) for _, cards in self.samples_by_category() for key, title, cat in cards}

        def section(sid, title, description, inner, cls=""):
            desc = f"<p>{e(description)}</p>" if description else ""
            return (f'<section id="{sid}" class="wrap{cls}"><div class="section-head"><h2>{e(title)}</h2>{desc}</div>'
                    f"{inner}</section>")

        hero = h["hero"]
        figure = (f'<figure class="hero-figure"><div class="hero-frame">'
                  f'<img src="{self.prefix}assets/samples/{HERO_PAGE}" alt="{e(hero["figureLabel"])}" '
                  f'width="960" height="540" /></div><figcaption><code>{e(hero["figureLabel"])}</code></figcaption></figure>')
        out = [f"""<main id="main">
<header class="wrap hero hero-split">
<div class="hero-copy">
<span class="eyebrow">{e(hero['eyebrow'])}</span>
<h1>{e(hero['title'])}</h1>
<p>{e(hero['description'])}</p>
<div class="hero-ctas">{self.link('quickstart.html', hero['ctaPrimary'], 'btn primary')}{self.link('examples.html', hero['ctaSecondary'], 'btn')}{self.link('formats.html', hero['ctaTertiary'], 'btn')}</div>
</div>
{figure}
</header>
<div class="wrap"><div class="stats">{stat_html}</div></div>"""]

        agents = h["agents"]
        agent_cards = "".join(
            f'<div class="step-card"><h3>{e(a["title"])}</h3><p>{e(a["text"])}</p>'
            f'{code_block_html(a["code"], a["lang"])}</div>' for a in agents["items"])
        out.append(section("agents", agents["title"], agents["description"],
                           f'<div class="step-grid">{agent_cards}</div>'
                           + self.link_list([{"href": "guide-llm-input.html", "label": agents["compare"]},
                                             {"href": "guide-ai.html", "label": agents["more"]}])))

        steps = h["steps"]
        step_cards = "".join(
            f'<div class="step-card"><h3>{e(st["title"])}</h3><p>{e(st["text"])}</p>'
            f'{code_block_html(st["code"], st["lang"])}</div>' for st in steps["items"])
        out.append(section("steps", steps["title"], steps["description"],
                           f'<div class="step-grid">{step_cards}</div>'
                           + self.link_list([{"href": "installation.html", "label": steps["more"]}])))

        ex = self.s["examples"]
        ex_cards = "".join(
            f'<a class="usecase-card plain linked" href="examples.html#{e(i["id"])}">'
            f'<div class="ico" aria-hidden="true">{e(i["icon"])}</div><h3>{e(i["title"])}</h3><p>{e(i["scene"])}</p></a>'
            for i in ex["items"])
        out.append(section("examples", h["examples"]["title"], h["examples"]["description"],
                           f'<div class="usecases">{ex_cards}</div>'
                           + self.link_list([{"href": "examples.html", "label": h["examples"]["more"]}])))

        out.append(section("image-to-svg", h["imageToSvg"]["title"], h["imageToSvg"]["description"],
                           self.image_to_svg()))
        out.append(section("few-shot", h["fewShot"]["title"], h["fewShot"]["description"], self.few_shot()))
        out.append(section("why", h["why"]["title"], h["why"]["description"],
                           '<div class="usecases">' + "".join(self.card(i) for i in h["why"]["items"]) + "</div>"))
        out.append(section("samples", h["samples"]["title"], h["samples"]["description"],
                           '<div class="gallery">' + "".join(self.gallery_card(*by_key[k]) for k in HOME_SAMPLES if k in by_key)
                           + "</div>" + self.link_list([{"href": "samples.html", "label": h["samples"]["more"]}])))
        out.append(section("packages", h["packages"]["title"], h["packages"]["description"], self.package_links()))
        jumps = [("agents", agents["title"]), ("steps", steps["title"]), ("examples", h["examples"]["title"]), ("image-to-svg", h["imageToSvg"]["title"]),
                 ("few-shot", h["fewShot"]["title"]), ("why", h["why"]["title"]), ("samples", h["samples"]["title"]),
                 ("packages", h["packages"]["title"]), ("docs", h["docs"]["title"])]
        toc = self.s["site"]["toc"]
        out.insert(1, f'<nav class="wrap page-jump" aria-label="{e(toc)}"><span class="page-jump-label">{e(toc)}</span>'
                      + "".join(f'<a href="#{i}">{e(label)}</a>' for i, label in jumps) + "</nav>")
        docs = "".join(f'<a class="next-card plain" href="{e(n["href"])}"><h3>{e(n["title"])} →</h3>'
                       f'<p>{e(n["description"])}</p></a>' for n in h["docs"]["items"])
        out.append(section("docs", h["docs"]["title"], h["docs"]["description"], f'<div class="next-grid">{docs}</div>'))
        out.append("</main>")
        return "\n".join(out)

    def few_shot(self, compact=False):
        """The two docsvg conversions given as examples and the SVG the model wrote back."""
        t = self.s["home"]["fewShot"]
        figures = "".join(
            f'<figure class="fewshot-panel{" is-answer" if key == "answer" else ""}"><div class="fewshot-frame">'
            f'<img src="{self.prefix}assets/samples/few-shot/{Path(name).name}" alt="{e(t[key])}" loading="lazy" '
            f'width="595" height="300" /></div><figcaption>{e(t[key])}</figcaption></figure>'
            for key, name in FEW_SHOT_FILES)
        links = [] if compact else [{"href": "guide-ai.html#few-shot", "label": t["link"]}]
        links.append({"href": REPO + "/blob/main/samples/few-shot/prompt.md", "label": t["prompt"]})
        return f'<div class="fewshot">{figures}</div>' + self.link_list(links)

    def package_links(self):
        p = self.s["home"]["packages"]
        cards = "".join(
            f'<a class="package-card plain" href="{e(url)}" rel="noopener"><h3>{e(p[key])} ↗</h3>'
            f'<code>{e(cmd)}</code></a>' for key, url, cmd in PACKAGE_PAGES)
        return f'<div class="package-grid">{cards}</div>'

    def examples_page(self):
        x = self.s["examples"]
        lab = x["labels"]
        body = [self.page_head(x["title"], x["description"])]
        for item in x["items"]:
            if item["id"] == "few-shot":
                images = self.few_shot(compact=True)
            else:
                images = '<div class="example-shots">' + "".join(
                    f'<a href="{self.prefix}assets/samples/{k}/page-0001.svg" target="_blank" rel="noopener" class="example-shot">'
                    f'<img src="{self.prefix}assets/samples/{k}/page-0001.svg" alt="{e(item["title"])}" loading="lazy" /></a>'
                    for k in item["images"]) + "</div>"
            links = [{"href": item["guide"], "label": lab["guide"]}]
            if item.get("source"):
                links.append({"href": REPO_RAW + item["source"], "label": lab["source"]})
            body.append(
                f'<section id="{e(item["id"])}" class="doc-section example">'
                f'<h2><span class="h-ico" aria-hidden="true">{e(item["icon"])}</span>{e(item["title"])}</h2>'
                f'<dl class="detail-grid"><dt>{e(lab["scene"])}</dt><dd>{e(item["scene"])}</dd></dl>'
                f'<div class="usage-snippet"><h3>{e(lab["run"])}</h3>'
                f'{code_block_html(item["code"], item["lang"])}</div>'
                f'<dl class="detail-grid"><dt>{e(lab["result"])}</dt><dd>{e(item["result"])}</dd></dl>'
                f'{images}{self.link_list(links)}</section>')
        return self.with_sidebar([(i["id"], i["title"]) for i in x["items"]], body)

    def use_cases(self):
        u = self.s["useCases"]
        body = [self.page_head(u["title"], u["description"])]
        for item in u["items"]:
            rows = "".join(f"<dt>{e(u['labels'][k])}</dt><dd>{e(item[k])}</dd>" for k in ("who", "problem", "after", "start"))
            body.append(f'<section id="{e(item["id"])}" class="doc-section">'
                        f'<h2><span class="h-ico" aria-hidden="true">{e(item["icon"])}</span>{e(item["title"])}</h2>'
                        f'<p class="lead">{e(item["summary"])}</p><dl class="detail-grid">{rows}</dl>'
                        f"{self.link_list([item['link']])}</section>")
        return self.with_sidebar([(i["id"], i["title"]) for i in u["items"]], body)

    def formats_page(self):
        f = self.s["formats"]
        groups = []
        total = 0
        for cat in self.formats["categories"]:
            rows = []
            for item in cat["items"]:
                total += 1
                # The row's own text is searched too; this adds the category and,
                # on translated pages, the English wording people may type.
                extra = [cat["name"][self.lang], *item.get("keywords", [])]
                if self.lang != "en":
                    extra += [item["note"]["en"], cat["name"]["en"]]
                search = " ".join(extra).lower()
                exts = " ".join(f"<code>{e(t)}</code>" for t in ext_tokens(item["ext"]))
                reverse = ' data-reverse="1"' if item["reverse"] else ""
                label = {c: e(f[c]) for c in ("colExt", "colForward", "colReverse", "colNotes")}
                rows.append(f'<tr data-search="{e(search)}"{reverse}><td class="ext" data-label="{label["colExt"]}">{exts}</td>'
                            f'<td data-label="{label["colForward"]}">{self.tier_pill(item["forward"])}</td>'
                            f'<td data-label="{label["colReverse"]}">{self.tier_pill(item["reverse"])}</td>'
                            f'<td class="notes-cell" data-label="{label["colNotes"]}">{e(item["note"][self.lang])}</td></tr>')
            head = "".join(f"<th>{e(f[c])}</th>" for c in ("colExt", "colForward", "colReverse", "colNotes"))
            groups.append(f'<section id="{e(cat["id"])}" class="doc-section format-group">'
                          f'<h2>{e(cat["name"][self.lang])}<span class="count-chip">{len(cat["items"])}</span></h2>'
                          f'<div class="table-scroll"><table class="formats stack"><thead><tr>{head}</tr></thead>'
                          f'<tbody>{"".join(rows)}</tbody></table></div></section>')
        how = "".join(f"<li>{e(t)}</li>" for t in f["how"])
        count = f["count"].replace("{n}", number(total, self.lang))
        chips = "".join(
            f'<button type="button" data-category="{e(cid)}" aria-pressed="{"true" if not cid else "false"}">{e(label)}</button>'
            for cid, label in [("", f["allCategories"])]
            + [(c["id"], c["name"][self.lang]) for c in self.formats["categories"]])
        body = [
            self.page_head(f["title"], f["description"]),
            callout_html("note", f'<div class="how-box"><ul>{how}</ul>'
                         f'<h3>{e(f["legendTitle"])}</h3>{self.tier_legend()}</div>', self.lang, f["howTitle"]),
            self.format_matrix(),
            f'<div class="search-bar" id="format-tools" hidden>'
            f'<label for="format-search">{e(f["searchLabel"])}</label>'
            f'<input type="search" id="format-search" placeholder="{e(f["searchPlaceholder"])}" autocomplete="off" />'
            f'<div class="category-filter" role="group" aria-label="{e(f["categoryLabel"])}">{chips}</div>'
            f'<label class="check" for="reverse-only"><input type="checkbox" id="reverse-only" />{e(f["reverseOnly"])}</label>'
            f'<span class="result-count" aria-live="polite" data-template="{e(f["count"])}">{e(count)}</span></div>',
            f'<p class="empty-note" id="format-empty" hidden>{e(f["none"])}</p>',
            '<div id="format-groups">' + "".join(groups) + "</div>",
            self.link_list([{"href": REPO + "/issues", "label": f["request"]}]),
        ]
        return self.with_sidebar([("matrix", f["matrixTitle"])]
                                 + [(c["id"], c["name"][self.lang]) for c in self.formats["categories"]], body)

    def format_matrix(self):
        """Per field: how many formats, how many at each tier, and how many go back from SVG."""
        f = self.s["formats"]

        def counts(items):
            tiers = [sum(1 for i in items if (i["forward"] or " ")[0] == t) for t in "ABCD"]
            pills = " ".join(f'<span class="tier-pill {t}" title="{t}">{n}</span>' if n else
                             '<span class="tier-pill none">—</span>' for t, n in zip("ABCD", tiers))
            return (f"<td>{number(sum(1 for i in items if i['forward']), self.lang)}</td>"
                    f'<td class="tier-counts">{pills}</td>'
                    f"<td>{number(sum(1 for i in items if i['reverse']), self.lang)}</td>")

        rows = "".join(
            f'<tr><th scope="row"><a href="#{e(c["id"])}" data-category="{e(c["id"])}">{e(c["name"][self.lang])}</a></th>'
            f'{counts(c["items"])}</tr>' for c in self.formats["categories"])
        everything = [i for c in self.formats["categories"] for i in c["items"]]
        head = "".join(f'<th scope="col">{e(f[k])}</th>' for k in ("colCategory", "colCount", "colTiers", "colReverseCount"))
        return (f'<section id="matrix" class="format-matrix"><h2>{e(f["matrixTitle"])}</h2>'
                f'<p>{e(f["matrixDescription"])}</p><div class="table-scroll"><table class="formats matrix">'
                f"<thead><tr>{head}</tr></thead><tbody>{rows}</tbody>"
                f'<tfoot><tr><th scope="row">{e(f["total"])}</th>{counts(everything)}</tr></tfoot></table></div></section>')

    def samples_page(self):
        s = self.s["samples"]
        groups = self.samples_by_category()
        body = [self.page_head(s["title"], s["description"])]
        for cat, cards in groups:
            body.append(f'<section id="{e(cat["id"])}" class="doc-section"><h2>{e(cat["name"][self.lang])}</h2>'
                        f'<div class="gallery">{"".join(self.gallery_card(*c) for c in cards)}</div></section>')
        return self.with_sidebar([(cat["id"], cat["name"][self.lang]) for cat, _ in groups], body)

    def usage_block(self):
        tabs, panels = [], []
        for i, key in enumerate(USAGE_TAB_ORDER):
            selected = "true" if i == 0 else "false"
            tabs.append(f'<button type="button" role="tab" id="tab-{key}" aria-controls="panel-{key}" '
                        f'aria-selected="{selected}">{e(self.s["usageTabs"][key])}</button>')
            snippets = "".join(
                f'<div class="usage-snippet"><h3>{e(sn["caption"][self.lang])}</h3>'
                f'{code_block_html(sn["code"], sn["lang"])}</div>' for sn in self.content["usageSnippets"][key])
            hidden = "" if i == 0 else " hidden"
            panels.append(f'<div class="usage-panel" role="tabpanel" id="panel-{key}" aria-labelledby="tab-{key}"{hidden}>{snippets}</div>')
        return f'<div class="usage"><div class="usage-tabs" role="tablist">{"".join(tabs)}</div>{"".join(panels)}</div>'

    def section_page(self):
        p = self.s[self.key]
        body = [self.page_head(p["title"], p["description"])]
        for sec in p["sections"]:
            parts = [f"<h2>{e(sec['title'])}</h2>"]
            parts += [f"<p>{e(t)}</p>" for t in sec.get("paras", [])]
            if sec.get("cards"):
                cards = "".join(
                    f'<div class="info-card"><h3>{e(c["title"])}</h3><p>{e(c["text"])}</p>'
                    + (code_block_html(c["code"], c["lang"]) if c.get("code") else "") + "</div>"
                    for c in sec["cards"])
                parts.append(f'<div class="info-grid">{cards}</div>')
            if sec.get("code"):
                parts.append(code_block_html(sec["code"], sec["lang"]))
            for tbl in sec.get("tables", []):
                parts.append(self.data_table(tbl))
            if sec.get("bullets"):
                parts.append('<ul class="bullets">' + "".join(f"<li>{e(t)}</li>" for t in sec["bullets"]) + "</ul>")
            if sec.get("usage"):
                parts.append(self.usage_block())
            if sec.get("contract"):
                parts.append('<ol class="contract-list">' + "".join(f"<li>{e(t)}</li>" for t in p["contractItems"]) + "</ol>")
            parts.append(self.link_list(sec.get("links")))
            body.append(f'<section id="{e(sec["id"])}" class="doc-section">{"".join(parts)}</section>')
        return self.with_sidebar([(s["id"], s["title"]) for s in p["sections"]], body)

    @staticmethod
    def data_table(tbl):
        code = set(tbl.get("codeColumns", []))
        head = "".join(f"<th>{e(c)}</th>" for c in tbl["columns"])
        rows = "".join(
            "<tr>" + "".join(f'<td data-label="{e(tbl["columns"][i])}">{soft_breaks("<code>" + e(v) + "</code>")}</td>' if i in code
                             else f'<td data-label="{e(tbl["columns"][i])}">{e(v)}</td>'
                             for i, v in enumerate(row)) + "</tr>"
            for row in tbl["rows"])
        caption = f"<h3>{e(tbl['caption'])}</h3>" if tbl.get("caption") else ""
        return (f'{caption}<div class="table-scroll"><table class="formats ref-table stack">'
                f"<thead><tr>{head}</tr></thead><tbody>{rows}</tbody></table></div>")

    def render(self):
        main = {
            "home": self.home, "useCases": self.use_cases, "formats": self.formats_page,
            "samples": self.samples_page, "examples": self.examples_page, "start": self.section_page, "reference": self.section_page,
            "safety": self.section_page,
            "ai": self.section_page,
            "docs": lambda: self.render_main(),
        }[self.key]()
        return f"""<!doctype html>
<html lang="{HREFLANG[self.lang]}">
{self.head()}
<!-- Generated by scripts/build-site.py from assets/data/*.json. Do not edit by hand. -->
<body data-page="{self.key}" data-lang="{self.lang}">
<a class="skip-link" href="#main">{e(self.s['site']['skip'])}</a>
{self.header()}
{main}
{self.footer()}
<script src="{self.prefix}assets/app.js" defer></script>
</body>
</html>
"""


# --- documentation guides -------------------------------------------------
#
# The guides are Markdown files in docs/guide/<lang>/, readable on GitHub as
# they are, and rendered here into the site with a sidebar that lists every
# guide. Only the Markdown the guides use is understood: headings (with an
# optional {#id}), paragraphs, lists (an item may hold a code block after a
# blank line), fenced code (highlighted, see highlight()), tables, images,
# fenced code may name its source file after the language (```rust src/x.rs),
# block quotes as callouts (GitHub's "> [!NOTE]", "[!TIP]", "[!IMPORTANT]",
# "[!WARNING]" and "[!CAUTION]" give them a kind), a ":::cards" block for the
# overview page, and tabs: "<!-- tabs -->", then one "### Label" per tab, then
# "<!-- /tabs -->". GitHub shows the tabs one after another under their headings.
#
# Most guides follow one order, which tests/test_site.py checks: a one-sentence
# summary, "## … {#before}", a first section with code, the details,
# "## … {#pitfalls}" made of [!WARNING] callouts, and "## … {#related}" as a
# list of "- [Title](link): what it is".

GUIDE_DIR = ROOT / "docs/guide"
GUIDE_LANG_DIRS = {"en": "en", "ja": "ja", "zh": "zh"}
# (group key, [(markdown name, site file name), ...]) in sidebar order.
GUIDE_GROUPS = [
    ("start", [("index", "docs.html"), ("capabilities", "capabilities.html"), ("real-documents", "guide-real-documents.html"), ("installation", "installation.html"),
               ("quickstart", "quickstart.html")]),
    ("guides", [("cli", "guide-cli.html"), ("library", "guide-library.html"), ("python", "guide-python.html"), ("node", "guide-node.html"),
                ("rust", "guide-rust.html"), ("web", "guide-web.html"), ("images", "guide-images.html"),
                ("ai", "guide-ai.html"), ("llm-input", "guide-llm-input.html"), ("responses-api", "guide-responses-api.html"), ("annotations", "guide-annotations.html"), ("bindings", "guide-bindings.html"),
                ("sessions", "guide-sessions.html"),
                ("grounded-answers", "guide-grounded-answers.html"),
                ("model-comparison", "guide-model-comparison.html"),
                ("meeting-remarks", "guide-meeting-remarks.html"),
                ("inspection-recipes", "guide-inspection-recipes.html"),
                ("work-cards", "guide-work-cards.html"),
                ("motion", "guide-motion.html"), ("video-read", "guide-video-read.html"), ("motion-fit", "guide-motion-fit.html"),
                ("layered", "guide-layered.html"),
                ("compose", "guide-compose.html"), ("approval-decks", "guide-approval-decks.html"), ("workspace", "guide-workspace.html"), ("simtest", "guide-simtest.html"),
                ("counterexample", "guide-counterexample.html"),
                ("failure-hypotheses", "guide-failure-hypotheses.html"),
                ("demonstrations", "guide-demonstrations.html"),
                ("firmware-trace", "guide-firmware-trace.html"),
                ("kernel-eval", "guide-kernel-eval.html"),
                ("improvement-goals", "guide-improvement-goals.html"),
                ("scout", "guide-scout.html"),
                ("action-sketches", "guide-action-sketches.html"),
                ("conditions", "guide-conditions.html"),
                ("labelled-images", "guide-labelled-images.html"),
                ("templates", "guide-templates.html"), ("ci", "guide-ci.html"),
                ("format-plugins", "guide-format-plugins.html")]),
    ("formats", [("office", "guide-office.html"), ("diagrams", "guide-diagrams.html"), ("cad", "guide-cad.html"),
                 ("fabrication", "guide-fabrication.html"), ("spatial", "guide-spatial.html"), ("robotlog", "guide-robotlog.html"),
                 ("map-updates", "guide-map-updates.html"),
                 ("work-plans", "guide-work-plans.html"),
                 ("redraw", "guide-redraw.html")]),
    ("recipes", [("recipes", "recipes.html"), ("recipe-fastapi", "recipe-fastapi.html"),
                 ("recipe-flask", "recipe-flask.html"), ("recipe-node-server", "recipe-node-server.html"),
                 ("recipe-docker", "recipe-docker.html"), ("recipe-serverless", "recipe-serverless.html"),
                 ("recipe-queue", "recipe-queue.html"), ("recipe-static-site", "recipe-static-site.html"),
                 ("recipe-thumbnails", "recipe-thumbnails.html")]),
    ("concepts", [("concepts", "concepts.html"), ("reports", "reports.html"), ("faq", "faq.html")]),
    ("develop", [("internals", "internals.html"), ("architecture", "architecture.html"), ("modules", "modules.html"),
                 ("contributing-format", "contributing-format.html"), ("changelog", "changelog.html")]),
]
GUIDE_FILES = {name: filename for _, pages in GUIDE_GROUPS for name, filename in pages}
# Pages generated from content.json that the guide sidebar also lists.
GUIDE_REFERENCE_LINKS = ["reference", "formats", "safety", "ai"]
GUIDE_GROUP_LABELS = {
    "en": {"start": "Get started", "guides": "How-to guides", "formats": "By file type", "recipes": "Recipes", "concepts": "Concepts", "develop": "Contributing",
           "reference": "Reference"},
    "ja": {"start": "はじめに", "guides": "使い方ガイド", "formats": "ファイル別ガイド", "recipes": "レシピ", "concepts": "しくみ", "develop": "開発に参加する", "reference": "リファレンス"},
    "zh": {"start": "入门", "guides": "使用指南", "formats": "按文件类型", "recipes": "集成示例", "concepts": "原理", "develop": "参与开发", "reference": "参考"},
}
GUIDE_PAGER_LABEL = {"en": ("Previous", "Next"), "ja": ("前へ", "次へ"), "zh": ("上一页", "下一页")}
GUIDE_EDIT_LABEL = {"en": "Edit this page on GitHub", "ja": "このページを GitHub で直す", "zh": "在 GitHub 上编辑此页"}
# The search dialog and the theme switch in the top bar; assets/app.js reads these from data-* attributes.
SEARCH_LABELS = {
    "en": {"open": "Search", "placeholder": "Search the site", "empty": "No page matches “{q}”.",
           "count": "{n} results", "close": "Close", "shortcut": "Press / to search"},
    "ja": {"open": "検索", "placeholder": "サイト内を検索", "empty": "「{q}」に一致するページはありません。",
           "count": "{n} 件", "close": "閉じる", "shortcut": "/ キーで検索"},
    "zh": {"open": "搜索", "placeholder": "搜索本站", "empty": "没有与“{q}”匹配的页面。",
           "count": "{n} 条结果", "close": "关闭", "shortcut": "按 / 键搜索"},
}
THEME_LABEL = {"en": "Dark mode", "ja": "ダークモード", "zh": "深色模式"}
# Shown under a diagram on a phone, where the diagram keeps its size and scrolls sideways.
DIAGRAM_HINT = {"en": "Scroll sideways to see the whole diagram, or tap it to open it full size.",
                "ja": "図は横にスクロールすると全体が見えます。タップすると原寸で開きます。",
                "zh": "左右滑动可查看整张图，点按图片可按原尺寸打开。"}
SEARCH_ICON = ('<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true" fill="none" stroke="currentColor" '
               'stroke-width="1.6" stroke-linecap="round"><circle cx="7" cy="7" r="4.75"/><path d="m10.5 10.5 3.75 3.75"/></svg>')
THEME_ICON = ('<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true" fill="none" stroke="currentColor" '
              'stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">'
              '<path class="moon" d="M13.25 9.6A5.5 5.5 0 0 1 6.4 2.75a5.5 5.5 0 1 0 6.85 6.85z"/>'
              '<g class="sun"><circle cx="8" cy="8" r="3"/><path d="M8 1.25v1.5M8 13.25v1.5M1.25 8h1.5M13.25 8h1.5'
              'M3.2 3.2l1.06 1.06M11.74 11.74l1.06 1.06M3.2 12.8l1.06-1.06M11.74 4.26l1.06-1.06"/></g></svg>')
# Runs before the first paint so a saved choice of theme never flashes the other one.
THEME_SCRIPT = ('<script>try{var t=localStorage.getItem("docsvg-theme");'
                'if(t==="dark"||t==="light")document.documentElement.dataset.theme=t}catch(e){}</script>')
GUIDE_TOC_LABEL = {"en": "On this page", "ja": "このページの内容", "zh": "本页内容"}
# Labels of the GitHub alert syntax (> [!NOTE] …), in each language.
CALLOUT_LABELS = {
    "en": {"note": "Note", "tip": "Tip", "important": "Important", "warning": "Warning", "caution": "Caution"},
    "ja": {"note": "メモ", "tip": "ヒント", "important": "重要", "warning": "注意", "caution": "警告"},
    "zh": {"note": "说明", "tip": "提示", "important": "重要", "warning": "警告", "caution": "小心"},
}
# 16 x 16 outline icons, drawn here so the pages need nothing from elsewhere.
CALLOUT_ICONS = {
    "note": '<circle cx="8" cy="8" r="6.25"/><path d="M8 7.25v4M8 4.75v.01"/>',
    "tip": '<path d="M5.75 12.25h4.5M6.5 14.25h3M8 1.75a4.25 4.25 0 0 0-2.5 7.7c.5.4.75.9.75 1.5v.3h3.5v-.3c0-.6.25-1.1.75-1.5A4.25 4.25 0 0 0 8 1.75z"/>',
    "important": '<path d="M2.25 2.75h11.5v8.5H8.5l-3.25 2.5v-2.5h-3z"/><path d="M8 4.75v3M8 9.5v.01"/>',
    "warning": '<path d="M8 1.75 14.75 13.75H1.25z"/><path d="M8 6.25v3.5M8 11.75v.01"/>',
    "caution": '<path d="M5.4 1.75h5.2l3.65 3.65v5.2l-3.65 3.65H5.4L1.75 10.6V5.4z"/><path d="M8 4.75v3.5M8 10.75v.01"/>',
}


def guide_source(lang, name):
    return GUIDE_DIR / GUIDE_LANG_DIRS[lang] / f"{name}.md"


def guide_title(lang, name):
    md = Markdown(guide_source(guide_lang(lang, name), name).read_text(encoding="utf-8"), lambda h: h)
    md.render()
    return md.title


def guide_lang(lang, name):
    """The language a guide is actually written in: English stands in for a missing translation."""
    return lang if guide_source(lang, name).exists() else "en"


# --- changelog page ------------------------------------------------------------
# changelog.html is docs/guide/<lang>/changelog.md followed by CHANGELOG.md sorted by format. The entries stay
# in English, as they are written; an entry that names several formats is listed under each, and one that
# names none under "other".
CHANGELOG = ROOT / "CHANGELOG.md"
CHANGELOG_GROUPS = [  # (id, pattern matched against the whole entry)
    ("pdf", r"\bPDFs?\b|\blopdf\b|\bCID\w*|\bType[01]\b|\bCFF\b|ToUnicode|\bCalGray\b|ShadingType|ASCIIHexDecode"
            r"|OCProperties|\bOCMD\b|/BBox|/Border|Identity-[HV]|\bAFM\b|\bPFB\b|\bIndexed color space\b|ZapfDingbats"),
    ("word", r"\bWord\b|\bDOCX\b|\.docx?\b|\bRTF\b"),
    ("excel", r"\bExcel\b|\bXLSX\b|\.xls[xmb]?\b|\bworkbooks?\b|\bspreadsheets?\b"),
    ("powerpoint", r"\bPowerPoint\b|\bPPTX\b|\.pptx?\b|\bslide decks?\b|showMasterSp"),
    ("office", r"\bOffice\b|\bOOXML\b|\bOpenDocument\b|\biWork\b|\bAbiWord\b|DrawingML|<c:|\bcharts?\b"),
    ("drawio", r"draw\.io|\bdrawio\b|\bmxGraph\b|\bstencils?\b|shape=|\bconnectors?\b|curvedConnector|perimeter="
               r"|\bswimlane\b|overflow=hidden|glass=1|\bArchiMate\b|\brack units\b|\biOS 7\b|\bUML\b"
               r"|entity-relationship|\bcloud tile\b|mxgraph|\bshape a library\b"),
    ("visio", r"\bVisio\b|\bVSDX\b|\.vs[dx]\b|\.vdx\b"),
    ("diagrams", r"\bMermaid\b|\bGraphviz\b|\bPlantUML\b|\bBPMN\b|\bD2\b|\bExcalidraw\b|\bDOT\b"),
    ("cad", r"\bCAD\b|\bDXF\b|\bDWG\b|\bDWFx\b|\bSTEP\b|\bIGES\b|\bIFC\b|\bSTL\b|\bG-code\b|\bGerber\b|\bKiCad\b"
            r"|\bPCB\b|\bmesh(es)?\b|\b3D\b|\bJT\b|\bNastran\b|\b3DXML\b|\bCGNS\b|\bExodus\b|\bOpenDRIVE\b|\bLandXML\b"),
    ("images", r"\bPNG\b|\bJPE?G\b|\bTIFF\b|\braster\b|\bvectori[sz]\w*|\btrac(e|es|ed|ing)\b|\bJPEG 2000\b"),
    ("data", r"\bAdd (a )?bounded\b|\bcontent-sniffed\b|\bJSON\b"),
    ("transform", r"`(docsvg )?transform`|\bdocsvg transform\b|\btransform_svg\b|\bSVGZ\b|--svgz|\bminif\w*"),
    ("reverse", r"`(docsvg )?reverse`|\bdocsvg reverse\b|\breverse conversions?\b|\bsvg_to_document\b|:reverse`"),
    ("bindings", r"\bPython\b|\bNode\.js\b|\bnpm\b|\bPyPI\b|\bWebAssembly\b|\bWASM\b|\bbindings?\b|\bcrates\.io\b"),
    ("integrations", r"\bGitHub\b|\bworkflows?\b|\bCopilot\b|\bplugins?\b|\bpull requests?\b|\bCI\b|ensure-docsvg"
                     r"|\binstallers?\b|\bcheckout action\b"),
    ("site", r"\bproject site\b|\bsite's\b|\bformats page\b|\bdeveloper docs\b|\bguides?\b|\bREADMEs?\b|samples/|\bfew-shot\b|\bsamples are\b"
             r"|\b(PowerPoint, Excel and Word|PDF/PPTX/XLSX/DOCX) samples\b"),
    ("core", r"\bRust version\b|\blicen[cs]e|\bdependenc|\bmemory\b|\bbuffers?\b|\blimits?\b|\bbounded\b|\bSVG 2\b"
             r"|\bxlink:href\b|\bSVG attribute|\bfont parser\b|\bmillion pixels\b|<style>"),
]
CHANGELOG_LABELS = {
    "en": {"releases": "Releases", "version": "Release", "date": "Date", "entries": "Entries", "unreleased": "Unreleased",
           "pdf": "PDF", "word": "Word and RTF", "excel": "Excel", "powerpoint": "PowerPoint", "drawio": "draw.io",
           "visio": "Visio", "diagrams": "Other diagrams", "cad": "CAD, PCB and 3D", "images": "Images and tracing",
           "transform": "transform", "reverse": "reverse", "bindings": "Python, Node.js, Rust and WebAssembly",
           "site": "Site, guides and samples", "office": "Office in general and charts", "data": "Data, XML and other documents", "integrations": "GitHub, CI and installers", "core": "Limits, output and dependencies", "other": "Everything else"},
    "ja": {"releases": "リリース", "version": "リリース", "date": "日付", "entries": "項目", "unreleased": "未リリース",
           "pdf": "PDF", "word": "Word と RTF", "excel": "Excel", "powerpoint": "PowerPoint", "drawio": "draw.io",
           "visio": "Visio", "diagrams": "その他のダイアグラム", "cad": "CAD、PCB、3D", "images": "画像とトレース",
           "transform": "transform", "reverse": "reverse", "bindings": "Python、Node.js、Rust、WebAssembly",
           "site": "サイト、ガイド、サンプル", "office": "Office 全般とグラフ", "data": "データ、XML などの文書", "integrations": "GitHub、CI、インストーラー", "core": "制限、出力、依存関係", "other": "その他"},
    "zh": {"releases": "版本", "version": "版本", "date": "日期", "entries": "条目", "unreleased": "未发布",
           "pdf": "PDF", "word": "Word 和 RTF", "excel": "Excel", "powerpoint": "PowerPoint", "drawio": "draw.io",
           "visio": "Visio", "diagrams": "其他图表", "cad": "CAD、PCB 和 3D", "images": "图片和描摹",
           "transform": "transform", "reverse": "reverse", "bindings": "Python、Node.js、Rust 和 WebAssembly",
           "site": "网站、指南和示例", "office": "Office 通用与图表", "data": "数据、XML 及其他文档", "integrations": "GitHub、CI 和安装程序", "core": "限制、输出和依赖", "other": "其他"},
}


def changelog_entries():
    """[(release, date, entry text, [sub-entry texts])] in file order; continuation lines are joined."""
    release, date, entries = "", "", []
    for line in CHANGELOG.read_text(encoding="utf-8").splitlines():
        if line.startswith("## "):
            head = line[3:].strip()
            m = re.match(r"(\S+)\s*[-—]\s*(\d{4}-\d{2}-\d{2})", head)
            release, date = (m.group(1), m.group(2)) if m else (head.split()[0], "")
        elif line.startswith("- "):
            entries.append([release, date, line[2:].strip(), []])
        elif line.startswith("  - ") and entries:
            entries[-1][3].append(line[4:].strip())
        elif line.strip() and entries:  # a wrapped line continues the last entry or sub-entry
            if entries[-1][3]:
                entries[-1][3][-1] += " " + line.strip()
            else:
                entries[-1][2] += " " + line.strip()
    return [tuple(entry) for entry in entries]


CHANGELOG_FALLBACK = ("data", "core")  # only for an entry that names no format of its own


def changelog_groups(entry):
    text = " ".join([entry[2], *entry[3]])
    found = [ident for ident, pattern in CHANGELOG_GROUPS if re.search(pattern, text)]
    first = re.split(r"\. (?=[A-Z])", entry[2], maxsplit=1)[0]
    if "site" in found and re.search(r"\b(guides?|project site|site's|README files?|Examples page|formats page|developer docs)\b",
                                    first):
        return ["site"]  # documentation that lists formats is not a change to those formats
    specific = [ident for ident in found if ident not in CHANGELOG_FALLBACK]
    if specific:
        return specific
    return [ident for ident in found if ident in CHANGELOG_FALLBACK][:1] or ["other"]


def changelog_html(md, lang):
    """The releases table and one section per format, appended to the page's own Markdown."""
    t = CHANGELOG_LABELS[lang]
    entries = changelog_entries()
    out = []

    def heading(ident, title):
        md.toc.append((2, ident, title))
        out.append(f'<h2 id="{ident}">{e(title)}</h2>')

    heading("releases", t["releases"])
    rows, seen = [], []
    for release, date, *_ in entries:
        if (release, date) not in seen:
            seen.append((release, date))
    for release, date in seen:
        count = sum(1 for r, d, *_ in entries if (r, d) == (release, date))
        name = t["unreleased"] if release == "Unreleased" else release
        rows.append(f'<tr><td data-label="{e(t["version"])}"><b>{e(name)}</b></td>'
                    f'<td data-label="{e(t["date"])}">{e(date or "—")}</td>'
                    f'<td data-label="{e(t["entries"])}">{count}</td></tr>')
    out.append(f'<div class="table-scroll"><table class="formats ref-table cl-releases"><thead><tr><th>{e(t["version"])}</th>'
               f'<th>{e(t["date"])}</th><th>{e(t["entries"])}</th></tr></thead><tbody>{"".join(rows)}</tbody>'
               f'</table></div>')
    for ident in [i for i, _ in CHANGELOG_GROUPS] + ["other"]:
        items = [entry for entry in entries if ident in changelog_groups(entry)]
        if not items:
            continue
        heading(ident, f'{t[ident]} ({len(items)})')
        lis = []
        for release, _, text, subs in items:
            name = t["unreleased"] if release == "Unreleased" else release
            tag = f'<span class="cl-release">{e(name)}</span>'
            cut = next((m for m in re.finditer(r"\. (?=[A-Z`\"(])", text)  # the summary is the first sentence,
                        if text[:m.start()].count("`") % 2 == 0 and text[:m.start()].count("**") % 2 == 0), None)
            first, rest = (text[:cut.start() + 1], text[cut.end():]) if cut else (text, "")
            sub = "".join(f"<li>{md.inline(item)}</li>" for item in subs)
            more = (f"<p>{md.inline(rest)}</p>" if rest else "") + (f"<ul>{sub}</ul>" if sub else "")
            if more:
                lis.append(f'<li><details class="cl-entry"><summary>{tag} {md.inline(first)}</summary>{more}</details></li>')
            else:
                lis.append(f'<li class="cl-entry">{tag} {md.inline(first)}</li>')
        out.append(f'<ul class="cl-list">{"".join(lis)}</ul>')
    return "".join(out)


# --- syntax highlighting -----------------------------------------------------
#
# Code in the guides is coloured when the site is built, so the pages need no
# script or stylesheet from elsewhere. Each language is a list of (class, regex)
# rules tried left to right; the earliest match wins and text no rule matches
# stays plain. The classes are hl-c comment, hl-s string, hl-k keyword,
# hl-n number or literal, hl-f function or command, hl-v variable, hl-o option,
# hl-p key or attribute, hl-t type or tag and hl-m decorator or attribute macro.
# The rules only need to be right for the code the guides show.

def _words(*words):
    return r"\b(?:" + "|".join(words) + r")\b"


_STRINGS = r'"(?:\\.|[^"\\\n])*"|\'(?:\\.|[^\'\\\n])*\''
_NUMBER = r"\b(?:0x[0-9a-fA-F_]+|\d[\d_]*(?:\.\d+)?(?:[eE][+-]?\d+)?)\b"
_CALL = r"\b[A-Za-z_]\w*(?=\()"
_BASH_KEYWORDS = ("if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "until", "case",
                  "esac", "function", "export", "return", "local")
HIGHLIGHT_RULES = {
    "bash": [
        ("c", r"(?:^|(?<=\s))#[^\n]*"),
        ("s", r'"(?:\\.|[^"\\])*"|\'[^\']*\''),
        ("v", r"\$\{[^}\n]*\}|\$[A-Za-z_]\w*|\$[0-9@#?*!$]"),
        ("k", r"(?<![\w./-])(?:" + "|".join(_BASH_KEYWORDS) + r")(?![\w./-])"),
        ("f", r"(?:^|(?<=[|;&(]))[ \t]*(?!(?:" + "|".join(_BASH_KEYWORDS)
         + r")(?![\w./-]))[A-Za-z_.~/][\w./~-]*"),
        ("o", r"(?<![\w./-])--?[A-Za-z][\w-]*"),
    ],
    "powershell": [
        ("c", r"#[^\n]*"),
        ("s", _STRINGS),
        ("v", r"\$[\w:]+"),
        ("f", r"\b[A-Z][a-z]+-[A-Z]\w*\b|(?:^|(?<=[|;]))[ \t]*[a-z][\w.-]*"),
        ("o", r"(?<![\w-])-[A-Za-z]\w*"),
    ],
    "python": [
        ("c", r"#[^\n]*"),
        ("s", r'(?<!\w)[rRbBfFuU]{0,2}(?:"""[\s\S]*?"""|\'\'\'[\s\S]*?\'\'\'|' + _STRINGS + ")"),
        ("m", r"^[ \t]*@[\w.]+"),
        ("k", _words("def", "class", "return", "if", "elif", "else", "for", "while", "in", "not", "and", "or",
                     "is", "import", "from", "as", "with", "try", "except", "finally", "raise", "lambda", "yield",
                     "pass", "break", "continue", "async", "await", "global", "nonlocal", "assert", "del")),
        ("n", _words("None", "True", "False") + "|" + _NUMBER),
        ("f", r"(?<=def )\w+|(?<=class )\w+|" + _CALL),
    ],
    "js": [
        ("c", r"//[^\n]*|/\*[\s\S]*?\*/"),
        ("s", _STRINGS + r"|`(?:\\.|[^`\\])*`"),
        ("k", _words("const", "let", "var", "function", "return", "if", "else", "for", "while", "of", "in",
                     "new", "class", "extends", "import", "export", "from", "default", "async", "await", "try",
                     "catch", "finally", "throw", "typeof", "instanceof", "this", "yield")),
        ("n", _words("null", "undefined", "true", "false") + "|" + _NUMBER),
        ("f", _CALL),
    ],
    "json": [
        ("p", r'"(?:\\.|[^"\\\n])*"(?=\s*:)'),
        ("s", r'"(?:\\.|[^"\\\n])*"'),
        ("n", _words("true", "false", "null") + r"|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?"),
    ],
    "toml": [
        ("c", r"#[^\n]*"),
        ("t", r"^[ \t]*\[\[?[^\]\n]+\]\]?"),
        ("p", r"^[ \t]*[\w.\"-]+(?=[ \t]*=)"),
        ("s", r'"""[\s\S]*?"""|' + _STRINGS),
        ("n", _words("true", "false") + "|" + _NUMBER),
    ],
    "yaml": [
        ("c", r"(?:^|(?<=\s))#[^\n]*"),
        ("v", r"\$\{\{[^}\n]*\}\}"),
        ("p", r"[\w][\w./-]*(?=:(?:[ \t]|$))"),
        ("s", _STRINGS),
        ("n", r"(?<=: )(?:true|false|null|~|-?\d+(?:\.\d+)?)[ \t]*$"),
    ],
    "html": [
        ("c", r"<!--[\s\S]*?-->"),
        ("t", r"</?[A-Za-z][\w:-]*|/?>"),
        ("p", r"(?<=\s)[A-Za-z_:][\w:.-]*(?==)"),
        ("s", r'"[^"]*"|\'[^\']*\''),
    ],
    "rust": [
        ("c", r"//[^\n]*|/\*[\s\S]*?\*/"),
        ("s", r'b?"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\\n])\''),
        ("m", r"#!?\[[^\]\n]*\]"),
        ("k", _words("fn", "let", "mut", "pub", "use", "mod", "struct", "enum", "impl", "trait", "for", "in",
                     "if", "else", "match", "return", "where", "as", "ref", "move", "async", "await", "loop",
                     "while", "break", "continue", "const", "static", "crate", "self", "super", "type", "unsafe",
                     "dyn", "extern")),
        ("n", _words("true", "false") + "|" + _NUMBER),
        ("f", r"\b[a-z_]\w*!|" + _CALL),
        ("t", r"\b[A-Z][A-Za-z0-9]*\b"),
    ],
}
HIGHLIGHT_ALIASES = {
    "sh": "bash", "shell": "bash", "zsh": "bash", "console": "bash", "ps1": "powershell", "py": "python",
    "javascript": "js", "typescript": "js", "ts": "js", "tsx": "js", "jsx": "js", "mjs": "js", "jsonc": "json", "yml": "yaml",
    "xml": "html", "svg": "html", "rs": "rust",
}
HIGHLIGHTERS = {
    lang: re.compile("|".join(f"(?P<{cls}{i}>{rx})" for i, (cls, rx) in enumerate(rules)), re.M)
    for lang, rules in HIGHLIGHT_RULES.items()
}


def highlight(code, lang):
    """Escaped HTML for a code block, with <span class="hl-…"> around the tokens of known languages."""
    rx = HIGHLIGHTERS.get(HIGHLIGHT_ALIASES.get(lang, lang))
    if rx is None:
        return e(code)
    out, pos = [], 0
    for m in rx.finditer(code):
        if m.end() == m.start():
            continue
        out.append(e(code[pos:m.start()]))
        out.append(f'<span class="hl-{m.lastgroup.rstrip("0123456789")}">{e(m.group())}</span>')
        pos = m.end()
    out.append(e(code[pos:]))
    return "".join(out)


def callout_html(kind, inner, lang, title=None):
    """A callout as every page shows it: a tinted box with an icon and its kind (or a title) on top."""
    label = title or CALLOUT_LABELS.get(lang, CALLOUT_LABELS["en"])[kind]
    icon = (f'<svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true" fill="none" stroke="currentColor" '
            f'stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">{CALLOUT_ICONS[kind]}</svg>')
    named = " is-named" if title else ""
    return (f'<div class="callout callout-{kind}" role="note"><p class="callout-title{named}">{icon}'
            f'<span>{e(label)}</span></p>{inner}</div>')


def soft_breaks(cell):
    """Let code in a table cell wrap after ::, /, _ and ., or before <, rather than inside a word."""
    def soften(code):
        code = re.sub(r"(::|/|_|\.)(?=[\w<&])", r"\1<wbr>", code)
        return re.sub(r"(?<=\w)(?=&lt;)", "<wbr>", code)
    return re.sub(r"<code>(.*?)</code>", lambda m: "<code>" + soften(m.group(1)) + "</code>", cell)


def code_block_html(code, lang="", path=""):
    """A code block as every page shows it: highlighted, its language (and source file) top left, a copy button."""
    where = (f'<a class="code-path" href="{e(REPO)}/blob/main/{e(path)}" rel="noopener">{e(path)}</a>'
             if path else "")
    tag = f'<span class="lang-tag">{e(lang)}{where}</span>' if lang else ""
    cls = f' class="language-{e(lang)}"' if lang else ""
    return f'<div class="code-block">{tag}<pre><code{cls}>{highlight(code, lang)}</code></pre></div>'


class Markdown:
    """A small Markdown renderer for the guides; see the note above GUIDE_DIR."""

    INLINE = re.compile(r"`([^`]+)`|\*\*(.+?)\*\*|!\[([^\]]*)\]\(([^)\s]+)\)|\[([^\]]+)\]\(([^)\s]+)\)")

    def __init__(self, text, resolve, lang="en", ids=None):
        self.lines = text.split("\n")
        self.resolve = resolve  # href in the Markdown -> href on the site
        self.lang = lang  # the language the Markdown is written in, for callout labels
        self.title = ""
        self.lead = ""
        self.toc = []  # (level, id, title) of every ## and ### heading outside tabs
        self.ids = set() if ids is None else ids

    def child(self, lines):
        """Render nested Markdown (a callout or a tab) with the same links and heading ids."""
        return Markdown("\n".join(lines), self.resolve, self.lang, self.ids).render()

    def code_block(self, info, body):
        """A fenced block; "```rust src/x.rs" names the repository file an excerpt comes from."""
        lang, _, path = info.partition(" ")
        return code_block_html(chr(10).join(body), lang, path.strip())

    def callout(self, quote):
        """A block quote; GitHub's > [!NOTE] / [!TIP] / [!IMPORTANT] / [!WARNING] / [!CAUTION] marks its kind."""
        kind = None
        m = re.fullmatch(r"\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]\s*(.*)", quote[0].strip()) if quote else None
        if m:
            kind = m.group(1).lower()
            quote = ([m.group(2)] if m.group(2) else []) + quote[1:]
        inner = self.child(quote)
        if not kind:
            return f'<div class="callout">{inner}</div>'
        return callout_html(kind, inner, self.lang)

    LINK_ITEM = re.compile(r"(\[[^\]]+\]\([^)\s]+\)):\s+(.+)")

    def list_item(self, text):
        """A list item; "[Title](link): what it is" keeps the description apart, for link cards."""
        m = self.LINK_ITEM.fullmatch(text)
        if not m:
            return self.inline(text)
        return (f'{self.inline(m.group(1))}<span class="link-sep">: </span>'
                f'<span class="link-desc">{self.inline(m.group(2))}</span>')

    def tabs(self, lines):
        """<!-- tabs --> … <!-- /tabs -->: every ### heading inside starts a tab, labelled by the heading."""
        panels = []
        for line in lines:
            m = re.match(r"###\s+(.*)", line.strip())
            if m:
                ident, text = self.heading_id(m.group(1))
                panels.append((ident, self.plain(text), []))
            elif panels:
                panels[-1][2].append(line)
        buttons, sections = [], []
        for n, (ident, label, body) in enumerate(panels):
            self.ids.add("tab-" + ident)
            buttons.append(f'<button type="button" role="tab" id="tab-{ident}" aria-controls="{ident}" '
                           f'aria-selected="{"true" if n == 0 else "false"}">{e(label)}</button>')
            sections.append(f'<div class="tab-panel" role="tabpanel" id="{ident}" aria-labelledby="tab-{ident}">'
                            f'<h3 class="tab-label">{e(label)}</h3>{self.child(body)}</div>')
        return (f'<div class="code-tabs"><div class="tab-list" role="tablist" hidden>{"".join(buttons)}</div>'
                f'{"".join(sections)}</div>')

    def inline(self, text):
        out, pos = [], 0
        for m in self.INLINE.finditer(text):
            out.append(e(text[pos:m.start()]))
            code, bold, alt, src, label, href = m.groups()
            if code is not None:
                out.append(f"<code>{e(code)}</code>")
            elif bold is not None:
                out.append(f"<b>{self.inline(bold)}</b>")
            elif src is not None:
                target = e(self.resolve(src))
                img = f'<img src="{target}" alt="{e(alt)}" loading="lazy" />'
                if "assets/diagrams/" in target:  # a diagram opens on its own, where it can be zoomed
                    img = f'<a class="diagram-link" href="{target}">{img}</a>'
                out.append(img)
            else:
                target = self.resolve(href)
                rel = ' rel="noopener"' if target.startswith("http") else ""
                out.append(f'<a href="{e(target)}"{rel}>{self.inline(label)}</a>')
            pos = m.end()
        out.append(e(text[pos:]))
        return "".join(out)

    def heading_id(self, text):
        m = re.search(r"\s*\{#([A-Za-z0-9_-]+)\}\s*$", text)
        if m:
            ident, text = m.group(1), text[:m.start()]
        else:
            ident = re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-") or f"s{len(self.ids) + 1}"
        base, n = ident, 2
        while ident in self.ids:
            ident, n = f"{base}-{n}", n + 1
        self.ids.add(ident)
        return ident, text.strip()

    @staticmethod
    def plain(text):
        return re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", text).replace("**", "").replace("`", "")

    def render(self):
        html, lines, i = [], self.lines, 0
        para = []

        def flush():
            if para:
                text = " ".join(para)
                if not self.lead and self.title:
                    self.lead = self.plain(text)
                    html.append(f'<p class="lead">{self.inline(text)}</p>')
                elif re.fullmatch(r"!\[[^\]]*\]\([^)\s]*assets/diagrams/[^)\s]+\)", text):
                    html.append(f'<p class="diagram">{self.inline(text)}</p>'
                                f'<p class="diagram-hint">{e(DIAGRAM_HINT[self.lang])}</p>')
                else:
                    html.append(f"<p>{self.inline(text)}</p>")
                para.clear()

        while i < len(lines):
            line = lines[i]
            stripped = line.strip()
            if stripped == "<!-- tabs -->":
                flush()
                body = []
                i += 1
                while i < len(lines) and lines[i].strip() != "<!-- /tabs -->":
                    body.append(lines[i])
                    i += 1
                i += 1
                html.append(self.tabs(body))
                continue
            if stripped.startswith("<!--"):
                while "-->" not in lines[i]:
                    i += 1
                i += 1
                continue
            if not stripped:
                flush()
                i += 1
                continue
            if stripped.startswith("```"):
                flush()
                lang = stripped[3:].strip()
                indent = len(line) - len(line.lstrip())
                body = []
                i += 1
                while i < len(lines) and not lines[i].strip().startswith("```"):
                    body.append(lines[i][indent:] if lines[i][:indent].isspace() else lines[i])
                    i += 1
                i += 1
                html.append(self.code_block(lang, body))
                continue
            m = re.match(r"(#{1,4})\s+(.*)", stripped)
            if m:
                flush()
                level = len(m.group(1))
                if level == 1:
                    self.title = self.plain(m.group(2))
                else:
                    ident, text = self.heading_id(m.group(2))
                    if level in (2, 3):
                        self.toc.append((level, ident, self.plain(text)))
                    html.append(f'<h{level} id="{ident}">{self.inline(text)}</h{level}>')
                i += 1
                continue
            if stripped == ":::cards":
                flush()
                cards = []
                i += 1
                while i < len(lines) and lines[i].strip() != ":::":
                    cm = re.match(r"-\s+\[([^\]]+)\]\(([^)]+)\)\s*[:—-]?\s*(.*)", lines[i].strip())
                    if cm:
                        cards.append(f'<a class="next-card plain" href="{e(self.resolve(cm.group(2)))}">'
                                     f'<h3>{e(cm.group(1))} →</h3><p>{self.inline(cm.group(3))}</p></a>')
                    i += 1
                i += 1
                html.append(f'<div class="next-grid">{"".join(cards)}</div>')
                continue
            if stripped.startswith("|"):
                flush()
                rows = []
                while i < len(lines) and lines[i].strip().startswith("|"):
                    cells = [c.strip() for c in re.split(r"(?<!\\)\|", lines[i].strip())[1:-1]]
                    rows.append([c.replace("\\|", "|") for c in cells])
                    i += 1
                head, body = rows[0], [r for r in rows[1:] if not all(re.fullmatch(r":?-+:?", c) for c in r)]
                thead = "".join(f"<th>{self.inline(c)}</th>" for c in head)
                labels = [e(re.sub(r"<[^>]+>", "", html_lib.unescape(self.inline(c)))) for c in head]
                tbody = "".join("<tr>" + "".join(f'<td data-label="{labels[k]}">{soft_breaks(self.inline(c))}</td>'
                                                 for k, c in enumerate(r)) + "</tr>" for r in body)
                html.append(f'<div class="table-scroll"><table class="formats ref-table stack"><thead><tr>{thead}</tr>'
                            f"</thead><tbody>{tbody}</tbody></table></div>")
                continue
            if stripped.startswith(">"):
                flush()
                quote = []
                while i < len(lines) and lines[i].strip().startswith(">"):
                    quote.append(re.sub(r"^ ?", "", lines[i].strip()[1:], count=1))
                    i += 1
                html.append(self.callout(quote))
                continue
            m = re.match(r"(-|\d+\.)\s+(.*)", stripped)
            if m and not line.startswith("  "):
                flush()
                ordered = m.group(1) != "-"
                start = int(m.group(1)[:-1]) if ordered else 1
                items = []
                while i < len(lines):
                    cur = lines[i]
                    lm = re.match(r"(-|\d+\.)\s+(.*)", cur.strip())
                    if lm and not cur.startswith("  ") and (lm.group(1) != "-") == ordered:
                        items.append([lm.group(2)])
                    elif cur.startswith("  ") and cur.strip() and items:
                        items[-1].append(cur)
                    elif (not cur.strip() and items and i + 1 < len(lines) and lines[i + 1].startswith("  ")
                          and lines[i + 1].strip()):
                        items[-1].append("")  # a blank line inside an item: a code block or a second paragraph
                    else:
                        break
                    i += 1
                tag = "ol" if ordered else "ul"
                lis = []
                for first, *rest in items:
                    if "" in rest:
                        lis.append(f"<li>{self.child([first, *textwrap.dedent(chr(10).join(rest)).split(chr(10))])}</li>")
                    else:
                        lis.append(f"<li>{self.list_item(' '.join([first, *(r.strip() for r in rest)]))}</li>")
                start_attr = f' start="{start}"' if start != 1 else ""
                html.append(f'<{tag} class="bullets"{start_attr}>{"".join(lis)}</{tag}>')
                continue
            para.append(stripped)
            i += 1
        flush()
        return "\n".join(html)


class GuidePage(Page):
    """One guide, rendered from docs/guide/<lang>/<name>.md."""

    def __init__(self, content, formats, lang, name, filename):
        super().__init__(content, formats, lang, "docs", filename)
        self.name = name
        self.source_lang = guide_lang(lang, name)
        source = guide_source(self.source_lang, name)
        self.md = Markdown(source.read_text(encoding="utf-8"), self.resolve, self.source_lang)
        self.body = self.md.render()
        if name == "changelog":
            self.body += changelog_html(self.md, lang)
        self.source_path = source.relative_to(ROOT).as_posix()

    def resolve(self, href):
        if href.startswith(BASE_URL):  # a page of this site: the same page in this language
            rest = href[len(BASE_URL):]
            if not rest or rest.startswith("#"):
                return "index.html" + rest
            return rest if rest.split("#")[0].endswith(".html") else self.prefix + rest
        if href.startswith(("http:", "https:", "#", "mailto:")):
            return href
        page, _, anchor = href.partition("#")
        if page.endswith(".md") and Path(page).stem in GUIDE_FILES:
            return GUIDE_FILES[Path(page).stem] + ("#" + anchor if anchor else "")
        if page.startswith("../../../site/"):  # a file the site serves itself, such as a diagram
            return self.prefix + page[len("../../../site/"):] + ("#" + anchor if anchor else "")
        if page.startswith("../../../"):  # a repository file
            return REPO + "/blob/main/" + page[len("../../../"):] + ("#" + anchor if anchor else "")
        return href

    def head(self):
        self.s = dict(self.s)
        self.s["docs"] = {"meta": {"title": f"{self.md.title} — document-svg", "description": self.md.lead[:300]}}
        return super().head()

    def guide_nav(self):
        labels = GUIDE_GROUP_LABELS[self.lang]
        nav = self.s["site"]["nav"]
        groups = []
        for group, pages in GUIDE_GROUPS:
            items = []
            for name, filename in pages:
                title = Markdown(guide_source(guide_lang(self.lang, name), name).read_text(encoding="utf-8"),
                                 lambda h: h)
                title.render()
                current = ' aria-current="page"' if filename == self.filename else ""
                items.append(f'<li><a href="{filename}"{current}>{e(title.title)}</a></li>')
            groups.append(f'<p class="guide-group">{e(labels[group])}</p><ol>{"".join(items)}</ol>')
        refs = "".join(f'<li><a href="{dict(PAGES)[k]}">{e(nav[k])}</a></li>' for k in GUIDE_REFERENCE_LINKS)
        groups.append(f'<p class="guide-group">{e(labels["reference"])}</p><ol>{refs}</ol>')
        label = nav["docs"]
        return (f'<details class="sidenav guide-nav" open><summary>{e(label)}</summary>'
                f'<nav aria-label="{e(label)}">{"".join(groups)}</nav></details>')

    def page_toc(self):
        """"On this page": the ## and ### headings, beside the guide on wide screens and above it on narrow ones."""
        if not self.md.toc:
            return ""
        label = GUIDE_TOC_LABEL[self.lang]
        items = "".join(f'<li class="toc-h{level}"><a href="#{e(i)}" data-target="{e(i)}">{e(t)}</a></li>'
                        for level, i, t in self.md.toc)
        return (f'<aside class="page-toc"><details open><summary>{e(label)}</summary>'
                f'<nav aria-label="{e(label)}"><ol>{items}</ol></nav></details></aside>')

    def pager(self):
        """Links to the guides before and after this one, in sidebar order."""
        order = [(name, filename) for _, pages in GUIDE_GROUPS for name, filename in pages]
        index = [filename for _, filename in order].index(self.filename)
        labels = GUIDE_PAGER_LABEL[self.lang]
        cells = []
        for step, label, cls in ((-1, labels[0], "prev"), (1, labels[1], "next")):
            j = index + step
            if 0 <= j < len(order):
                name, filename = order[j]
                arrow = ("← " + label) if step < 0 else (label + " →")
                cells.append(f'<a class="pager-{cls} plain" href="{filename}" rel="{cls}"><span>{e(arrow)}</span>'
                             f'<b>{e(guide_title(self.lang, name))}</b></a>')
            else:
                cells.append("<span></span>")
        return f'<nav class="guide-pager" aria-label="{e(labels[0])} / {e(labels[1])}">{"".join(cells)}</nav>'

    def render_main(self):
        edit = (f'{self.pager()}'
                f'<p class="guide-edit">{self.link(REPO + "/blob/main/" + self.source_path, GUIDE_EDIT_LABEL[self.lang])}</p>')
        lang_attr = f' lang="{HREFLANG[self.source_lang]}"' if self.source_lang != self.lang else ""
        return (f'<main id="main" class="wrap page-grid guide-grid">{self.guide_nav()}{self.page_toc()}'
                f'<article class="page-body guide"{lang_attr}><h1>{e(self.md.title)}</h1>{self.body}{edit}</article></main>')


def sitemap():
    entries = []
    for filename in [f for _, f in PAGES] + list(GUIDE_FILES.values()):
        name = "" if filename == "index.html" else filename
        alternates = "".join(
            f'\n    <xhtml:link rel="alternate" hreflang="{HREFLANG[l]}" href="{BASE_URL}{LANG_DIRS[l]}{name}"/>'
            for l in LANG_DIRS)
        alternates += f'\n    <xhtml:link rel="alternate" hreflang="x-default" href="{BASE_URL}{name}"/>'
        for lang in LANG_DIRS:
            entries.append(f"  <url>\n    <loc>{BASE_URL}{LANG_DIRS[lang]}{name}</loc>{alternates}\n  </url>")
    entries.append(f"  <url>\n    <loc>{VIEWER_URL}</loc>\n  </url>")
    return ('<?xml version="1.0" encoding="UTF-8"?>\n'
            '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" '
            'xmlns:xhtml="http://www.w3.org/1999/xhtml">\n' + "\n".join(entries) + "\n</urlset>\n")


MD_FILES = {"en": "docs/API.md", "ja": "docs/API.ja.md", "zh": "docs/API.zh-CN.md"}


def reference_markdown(content, lang):
    """The developer reference as Markdown for the repository (docs/API*.md)."""
    ref = content["strings"][lang]["reference"]
    others = " · ".join(f"[{LANG_LABEL[l]}]({Path(MD_FILES[l]).name})" for l in LANG_DIRS if l != lang)
    site = BASE_URL + LANG_DIRS[lang] + "reference.html"
    lines = [f"# {ref['title']}", "",
             f"{others} · [{site.split('//')[1]}]({site})", "",
             "<!-- Generated by scripts/build-site.py from site/assets/data/content.json. Do not edit by hand. -->", "",
             ref["description"], ""]

    def md_link(href):
        if href.startswith("http"):
            return href
        if ".html" in href:  # a page, which exists in every language
            return BASE_URL + LANG_DIRS[lang] + href
        return BASE_URL + href  # shared files at the site root, such as the viewer demo

    def cell(value, code):
        value = str(value).replace("|", "\\|")
        return f"`{value}`" if code else value

    for sec in ref["sections"]:
        lines += [f"## {sec['title']}", ""]
        for para in sec.get("paras", []):
            lines += [para, ""]
        if sec.get("code"):
            lines += ["```", sec["code"], "```", ""]
        for tbl in sec.get("tables", []):
            if tbl.get("caption"):
                lines += [f"### {tbl['caption']}", ""]
            code = set(tbl.get("codeColumns", []))
            lines.append("| " + " | ".join(tbl["columns"]) + " |")
            lines.append("|" + "---|" * len(tbl["columns"]))
            for row in tbl["rows"]:
                lines.append("| " + " | ".join(cell(v, i in code) for i, v in enumerate(row)) + " |")
            lines.append("")
        for bullet in sec.get("bullets", []):
            lines.append(f"- {bullet}")
        if sec.get("bullets"):
            lines.append("")
        for link in sec.get("links", []):
            lines.append(f"- [{link['label']}]({md_link(link['href'])})")
        if sec.get("links"):
            lines.append("")
    return "\n".join(lines).rstrip() + "\n"


# --- site search ----------------------------------------------------------
#
# The search box needs no server: the build writes assets/search/<lang>.json,
# one entry per section of every page in that language, made from the finished
# HTML so the index says exactly what the pages say. assets/app.js fetches it
# the first time the search dialog opens.

SEARCH_SKIP_TAGS = {"header", "nav", "footer", "script", "style", "button", "svg", "aside", "template"}
SEARCH_SKIP_CLASSES = {"sidenav", "page-toc", "guide-pager", "guide-edit", "skip-link", "lang-tag", "tab-list",
                       "diagram-hint"}
SEARCH_INLINE_TAGS = {"a", "b", "strong", "em", "i", "code", "span", "kbd", "mark", "small", "sub", "sup", "wbr"}
VOID_TAGS = {"area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"}
SEARCH_TEXT_LIMIT = 1200


class SearchText(HTMLParser):
    """The title and the (heading, id, text) sections of one generated page, without navigation."""

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.stack = []  # (tag, skipped) for every open element
        self.in_main = False
        self.title = ""
        self.sections = [["", "", []]]  # heading, id, text pieces
        self.heading = None  # (tag, id, pieces) while inside an h1/h2/h3

    def skipped(self):
        return bool(self.stack) and self.stack[-1][1]

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "main":
            self.in_main = True
        if tag not in SEARCH_INLINE_TAGS:
            self.handle_data(" ")  # a block boundary separates words
        if tag in VOID_TAGS:
            return
        classes = set((attrs.get("class") or "").split())
        skip = self.skipped() or tag in SEARCH_SKIP_TAGS or bool(classes & SEARCH_SKIP_CLASSES)
        self.stack.append((tag, skip))
        if not skip and self.in_main and tag in ("h1", "h2", "h3"):
            self.heading = (tag, attrs.get("id", ""), [])

    def handle_endtag(self, tag):
        if tag in VOID_TAGS:
            return
        if tag not in SEARCH_INLINE_TAGS:
            self.handle_data(" ")
        while self.stack:
            open_tag, _ = self.stack.pop()
            if open_tag == tag:
                break
        if tag == "main":
            self.in_main = False
        if self.heading and tag == self.heading[0]:
            level, ident, pieces = self.heading
            text = " ".join("".join(pieces).split())
            if level == "h1":
                self.title = self.title or text
            elif ident:
                self.sections.append([text, ident, []])
            else:
                self.sections[-1][2].append(" " + text + " ")
            self.heading = None

    def handle_data(self, data):
        if not self.in_main or self.skipped():
            return
        (self.heading[2] if self.heading else self.sections[-1][2]).append(data)


def search_index(pages, lang, content, formats):
    """The search entries of one language: [page title, section, link, text], in sidebar order."""
    entries = []
    for filename, html in pages:
        parser = SearchText()
        parser.feed(html)
        title = parser.title or filename
        for heading, ident, pieces in parser.sections:
            if filename == "formats.html" and ident in {c["id"] for c in formats["categories"]}:
                continue  # each format gets its own entry below
            text = " ".join("".join(pieces).split())
            if not text and not heading:
                continue
            link = filename + (f"#{ident}" if ident else "")
            entries.append([title, heading, link, text[:SEARCH_TEXT_LIMIT]])
        if filename == "formats.html":
            for cat in formats["categories"]:
                for item in cat["items"]:
                    first = (ext_tokens(item["ext"]) or [item["ext"]])[0]
                    note = " ".join(item["note"][lang].split())
                    entries.append([title, f'{item["ext"]} · {cat["name"][lang]}', "formats.html?q=" + quote(first),
                                    note[:400]])
    return json.dumps({"lang": lang, "entries": entries}, ensure_ascii=False, separators=(",", ":")) + "\n"


def outputs():
    content = json.loads((SITE / "assets/data/content.json").read_text(encoding="utf-8"))
    formats = json.loads((SITE / "assets/data/formats.json").read_text(encoding="utf-8"))
    files = {}
    for lang, folder in LANG_DIRS.items():
        for key, filename in PAGES:
            files[SITE / folder / filename] = Page(content, formats, lang, key, filename).render()
        for name, filename in GUIDE_FILES.items():
            files[SITE / folder / filename] = GuidePage(content, formats, lang, name, filename).render()
    for lang, folder in LANG_DIRS.items():
        pages = [(path.name, html) for path, html in files.items()
                 if path.suffix == ".html" and path.parent == SITE / folder.rstrip("/")]
        files[SITE / "assets/search" / f"{lang}.json"] = search_index(pages, lang, content, formats)
    # robots.txt is only honoured at the host root, which a project site does not own;
    # submit sitemap.xml in Google Search Console instead.
    files[SITE / "sitemap.xml"] = sitemap()
    for lang, name in MD_FILES.items():
        files[ROOT / name] = reference_markdown(content, lang)
    files[SITE / "assets/samples" / HERO_PAGE] = (ROOT / "samples/svg" / HERO_PAGE).read_bytes()
    for _, name in FEW_SHOT_FILES:
        files[SITE / "assets/samples/few-shot" / Path(name).name] = (ROOT / "samples/few-shot" / name).read_bytes()
    for page in sorted((ROOT / "samples/real/svg").glob("*.svg")):
        files[SITE / "assets/samples/real" / page.name] = page.read_bytes()
    source = ROOT / "samples/source" / SAMPLE_SOURCE_FILES[SHOWCASE_SAMPLE]
    files[SITE / "assets/samples" / SHOWCASE_SAMPLE / SHOWCASE_PNG] = source.read_bytes()
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="fail if generated files are out of date")
    args = parser.parse_args()
    stale = []
    for path, text in outputs().items():
        data = text if isinstance(text, bytes) else text.encode("utf-8")
        current = path.read_bytes() if path.exists() else None
        if current == data:
            continue
        if args.check:
            stale.append(path.relative_to(ROOT))
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
            print(f"wrote {path.relative_to(ROOT)}")
    if stale:
        print("Out of date (run python3 scripts/build-site.py):", *stale, sep="\n  ", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
