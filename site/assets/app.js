// Behaviour for the static pages written by scripts/build-site.py.
// Every page already contains its full content; this only adds the format
// search, the code tabs, the sidebar, "On this page", copy buttons, and
// redirects for older links.
(function () {
  "use strict";

  var body = document.body;
  var page = body.getAttribute("data-page");
  var lang = body.getAttribute("data-lang") || "en";
  var params = new URLSearchParams(location.search);
  var DESKTOP = window.matchMedia("(min-width: 861px)");
  var WIDE = window.matchMedia("(min-width: 1200px)");

  // --- older links -----------------------------------------------------------

  // The first multi-page version chose the language with ?lang=; the pages now
  // live under ja/ and zh/.
  var wanted = params.get("lang");
  if (lang === "en" && (wanted === "ja" || wanted === "zh")) {
    params.delete("lang");
    var rest = params.toString();
    var file = location.pathname.split("/").pop() || "index.html";
    location.replace(wanted + "/" + file + (rest ? "?" + rest : "") + location.hash);
    return;
  }

  // Section anchors of the old single-page site.
  var OLD_ANCHORS = {
    usecases: "use-cases.html",
    "for-ai": "ai.html",
    formats: "formats.html",
    samples: "samples.html",
    install: "start.html#choose",
    usage: "start.html#convert"
  };
  var old = location.hash.slice(1);
  if (page === "home" && OLD_ANCHORS[old]) {
    location.replace(OLD_ANCHORS[old]);
    return;
  }

  // --- sidebar ---------------------------------------------------------------

  var sidenav = document.querySelector(".sidenav");
  if (sidenav) {
    sidenav.open = DESKTOP.matches;
    DESKTOP.addEventListener("change", function () { sidenav.open = DESKTOP.matches; });
    sidenav.addEventListener("click", function (event) {
      if (event.target.tagName === "A" && !DESKTOP.matches) sidenav.open = false;
    });
  }

  // "On this page" on the guides: beside the text on wide screens, folded above it otherwise.
  var pageToc = document.querySelector(".page-toc details");
  if (pageToc) {
    pageToc.open = WIDE.matches;
    WIDE.addEventListener("change", function () { pageToc.open = WIDE.matches; });
    pageToc.addEventListener("click", function (event) {
      if (event.target.tagName === "A" && !WIDE.matches) pageToc.open = false;
    });
  }

  // Mark the section being read in the sidebar or in "On this page".
  var links = document.querySelectorAll(".sidenav a[data-target], .page-toc a[data-target]");
  if (links.length && "IntersectionObserver" in window) {
    var observer = new IntersectionObserver(function (entries) {
      entries.forEach(function (entry) {
        if (!entry.isIntersecting) return;
        links.forEach(function (a) {
          a.setAttribute("aria-current", String(a.getAttribute("data-target") === entry.target.id));
        });
      });
    }, { rootMargin: "0px 0px -70% 0px" });
    links.forEach(function (a) {
      var target = document.getElementById(a.getAttribute("data-target"));
      if (target) observer.observe(target);
    });
  }

  // --- code tabs -------------------------------------------------------------

  document.querySelectorAll(".usage").forEach(function (usage) {
    var tabs = usage.querySelectorAll('[role="tab"]');
    tabs.forEach(function (tab) {
      tab.addEventListener("click", function () {
        tabs.forEach(function (other) {
          var selected = other === tab;
          other.setAttribute("aria-selected", String(selected));
          document.getElementById(other.getAttribute("aria-controls")).hidden = !selected;
        });
      });
    });
  });

  // --- tabbed examples in the guides ---------------------------------------------

  // Without this script every tab is shown, one after another, under its heading.
  // Choosing a tab chooses the tab with the same name in every group on the page,
  // and is remembered for the next page.
  var TAB_KEY = "docsvg-tab";
  var groupsOfTabs = document.querySelectorAll(".code-tabs");
  var selectTab = function (label) {
    groupsOfTabs.forEach(function (group) {
      var tabs = group.querySelectorAll('[role="tab"]');
      var match = Array.prototype.some.call(tabs, function (t) { return t.textContent === label; });
      if (!match) return;
      tabs.forEach(function (t) {
        var selected = t.textContent === label;
        t.setAttribute("aria-selected", String(selected));
        t.tabIndex = selected ? 0 : -1;
        document.getElementById(t.getAttribute("aria-controls")).hidden = !selected;
      });
    });
  };
  groupsOfTabs.forEach(function (group) {
    var list = group.querySelector('[role="tablist"]');
    var tabs = Array.prototype.slice.call(group.querySelectorAll('[role="tab"]'));
    tabs.forEach(function (tab, n) {
      tab.tabIndex = n === 0 ? 0 : -1;
      document.getElementById(tab.getAttribute("aria-controls")).hidden = n !== 0;
      tab.addEventListener("click", function () {
        selectTab(tab.textContent);
        try { localStorage.setItem(TAB_KEY, tab.textContent); } catch (err) { /* storage may be off */ }
      });
      tab.addEventListener("keydown", function (event) {
        var step = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
        if (!step) return;
        var next = tabs[(n + step + tabs.length) % tabs.length];
        next.focus();
        next.click();
      });
    });
    list.hidden = false;
    group.classList.add("is-ready");
  });
  if (groupsOfTabs.length) {
    var remembered = null;
    try { remembered = localStorage.getItem(TAB_KEY); } catch (err) { /* storage may be off */ }
    var linked = location.hash && document.getElementById("tab-" + location.hash.slice(1));
    if (linked) selectTab(linked.textContent);
    else if (remembered) selectTab(remembered);
  }

  // --- format search ---------------------------------------------------------

  var tools = document.getElementById("format-tools");
  if (tools) {
    var input = document.getElementById("format-search");
    var reverse = document.getElementById("reverse-only");
    var count = tools.querySelector(".result-count");
    var empty = document.getElementById("format-empty");
    var groups = document.querySelectorAll(".format-group");
    var chips = tools.querySelectorAll(".category-filter button");
    var locale = lang === "zh" ? "zh-CN" : lang;
    var category = params.get("category") || "";

    // The filters are kept in the address, so a filtered list can be shared.
    var remember = function () {
      var query = new URLSearchParams(location.search);
      var set = function (key, value) { if (value) query.set(key, value); else query.delete(key); };
      set("q", input.value.trim());
      set("category", category);
      set("reverse", reverse.checked ? "1" : "");
      var rest = query.toString();
      history.replaceState(null, "", location.pathname + (rest ? "?" + rest : "") + location.hash);
    };

    var filter = function () {
      var words = input.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
      var total = 0;
      chips.forEach(function (chip) {
        chip.setAttribute("aria-pressed", String(chip.getAttribute("data-category") === category));
      });
      groups.forEach(function (group) {
        if (category && group.id !== category) {
          group.hidden = true;
          return;
        }
        var shown = 0;
        group.querySelectorAll("tbody tr").forEach(function (row) {
          var text = (row.textContent + " " + row.getAttribute("data-search")).toLowerCase();
          var match = (!reverse.checked || row.hasAttribute("data-reverse")) &&
            words.every(function (word) { return text.indexOf(word) >= 0; });
          row.hidden = !match;
          if (match) shown += 1;
        });
        group.hidden = shown === 0;
        group.querySelector(".count-chip").textContent = String(shown);
        total += shown;
      });
      count.textContent = count.getAttribute("data-template").replace("{n}", total.toLocaleString(locale));
      empty.hidden = total > 0;
    };
    var update = function () { filter(); remember(); };
    var choose = function (value) {
      category = value;
      update();
    };

    if (!document.getElementById(category)) category = "";
    reverse.checked = params.get("reverse") === "1";
    input.value = params.get("q") || "";
    input.addEventListener("input", update);
    reverse.addEventListener("change", update);
    chips.forEach(function (chip) {
      chip.addEventListener("click", function () { choose(chip.getAttribute("data-category")); });
    });
    // A row of the summary table shows only that field, then jumps to it.
    document.querySelectorAll(".format-matrix a[data-category]").forEach(function (link) {
      link.addEventListener("click", function () { choose(link.getAttribute("data-category")); });
    });
    // The sidebar can point at a field the filter hides: show every field again.
    document.querySelectorAll(".sidenav a[data-target]").forEach(function (link) {
      link.addEventListener("click", function () {
        var target = document.getElementById(link.getAttribute("data-target"));
        if (target && target.hidden && target.classList.contains("format-group")) choose("");
      });
    });
    tools.hidden = false;
    filter();
  }

  // --- copy buttons on guide code blocks ---------------------------------------

  var COPY_LABELS = { en: ["Copy", "Copied"], ja: ["コピー", "コピーしました"], zh: ["复制", "已复制"] };
  var copyLabels = COPY_LABELS[document.body.getAttribute("data-lang")] || COPY_LABELS.en;
  // Pages opened from a file or over plain HTTP have no navigator.clipboard;
  // the older copy command still works there.
  var copyText = function (text) {
    if (navigator.clipboard && window.isSecureContext) return navigator.clipboard.writeText(text);
    return new Promise(function (resolve, reject) {
      var area = document.createElement("textarea");
      area.value = text;
      area.setAttribute("readonly", "");
      area.style.position = "fixed";
      area.style.opacity = "0";
      document.body.appendChild(area);
      area.select();
      var ok = false;
      try { ok = document.execCommand("copy"); } catch (err) { ok = false; }
      document.body.removeChild(area);
      if (ok) resolve(); else reject(new Error("copy failed"));
    });
  };
  if (navigator.clipboard || document.queryCommandSupported && document.queryCommandSupported("copy")) {
    document.querySelectorAll(".code-block").forEach(function (block) {
      var code = block.querySelector("code");
      if (!code) return;
      var button = document.createElement("button");
      button.type = "button";
      button.className = "copy-code";
      button.textContent = copyLabels[0];
      button.setAttribute("aria-live", "polite");
      button.addEventListener("click", function () {
        copyText(code.textContent).then(function () {
          button.textContent = copyLabels[1];
          button.classList.add("is-done");
          setTimeout(function () {
            button.textContent = copyLabels[0];
            button.classList.remove("is-done");
          }, 1500);
        }, function () {
          // Leave the code selected so it can be copied by hand.
          var range = document.createRange();
          range.selectNodeContents(code);
          var selection = window.getSelection();
          selection.removeAllRanges();
          selection.addRange(range);
        });
      });
      block.appendChild(button);
    });
  }
})();

// --- theme switch: follows the system until chosen, then remembered ---------
(function () {
  var button = document.querySelector(".theme-toggle");
  if (!button) return;
  var root = document.documentElement;
  var system = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;
  var isDark = function () {
    return root.dataset.theme ? root.dataset.theme === "dark" : !!(system && system.matches);
  };
  var show = function () { button.setAttribute("aria-pressed", isDark() ? "true" : "false"); };
  button.hidden = false;
  show();
  button.addEventListener("click", function () {
    var next = isDark() ? "light" : "dark";
    root.dataset.theme = next;
    try { localStorage.setItem("docsvg-theme", next); } catch (err) { /* private mode: this page only */ }
    show();
  });
  if (system && system.addEventListener) system.addEventListener("change", show);
})();

// --- site search: an index built with the site, loaded on first use ---------
(function () {
  var opener = document.querySelector(".search-open");
  if (!opener || !window.fetch || typeof HTMLDialogElement !== "function") return;
  var t = opener.dataset;
  var entries = null, loading = null, dialog, input, status, list;
  var norm = function (text) { return (text || "").normalize("NFKC").toLowerCase(); };
  var escape = function (text) {
    return text.replace(/[&<>"]/g, function (c) { return { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]; });
  };

  function load() {
    if (!loading) {
      loading = fetch(t.index).then(function (r) { return r.json(); }).then(function (data) {
        entries = data.entries.map(function (x) {
          return { page: x[0], section: x[1], href: x[2], text: x[3],
                   head: norm(x[0] + " " + x[1]), body: norm(x[3]) };
        });
      });
    }
    return loading;
  }

  var whole = function (text, word) {
    // A Latin word counts as whole when no letter or digit touches it; CJK has no spaces to check.
    if (!/^[a-z0-9_-]+$/.test(word)) return false;
    return new RegExp("(^|[^a-z0-9])" + word.replace(/[-]/g, "\\-") + "($|[^a-z0-9])").test(text);
  };

  // Every word must appear; the page and section titles count most, a whole word in them more.
  // One format's row ranks below a guide section unless the query looks like an extension.
  function rank(query) {
    var words = norm(query).split(/\s+/).filter(Boolean);
    if (!words.length) return [];
    var extension = words.some(function (w) { return w.charAt(0) === "."; });
    var found = [];
    entries.forEach(function (x, order) {
      var score = 0;
      for (var i = 0; i < words.length; i++) {
        var w = words[i], inHead = x.head.indexOf(w) >= 0, inBody = x.body.indexOf(w) >= 0;
        if (!inHead && !inBody) return;
        score += (inHead ? 10 : 0) + (inHead && whole(x.head, w) ? 5 : 0) + (inBody ? 1 : 0) +
          (norm(x.section) === w ? 20 : 0);
      }
      if (!extension && x.href.indexOf("?q=") >= 0) score -= 3;
      found.push({ x: x, score: score, order: order });
    });
    found.sort(function (a, b) { return b.score - a.score || a.order - b.order; });
    return found.map(function (f) { return f.x; });
  }

  function mark(text, words) {
    var lower = norm(text), out = "", pos = 0;
    // NFKC can change lengths; only highlight when the folded text still lines up.
    if (lower.length !== text.length) return escape(text);
    var spans = [];
    words.forEach(function (w) {
      for (var at = lower.indexOf(w); at >= 0; at = lower.indexOf(w, at + w.length)) spans.push([at, at + w.length]);
    });
    spans.sort(function (a, b) { return a[0] - b[0]; });
    spans.forEach(function (s) {
      if (s[0] < pos) return;
      out += escape(text.slice(pos, s[0])) + "<mark>" + escape(text.slice(s[0], s[1])) + "</mark>";
      pos = s[1];
    });
    return out + escape(text.slice(pos));
  }

  function snippet(text, words) {
    var lower = norm(text), at = -1;
    words.some(function (w) { at = lower.indexOf(w); return at >= 0; });
    var start = Math.max(0, at < 0 ? 0 : at - 50);
    var cut = text.slice(start, start + 170);
    return (start > 0 ? "…" : "") + mark(cut, words) + (start + 170 < text.length ? "…" : "");
  }

  function render() {
    var query = input.value.trim();
    var words = norm(query).split(/\s+/).filter(Boolean);
    if (!entries) { status.textContent = ""; list.innerHTML = ""; return; }
    if (!words.length) { status.textContent = t.shortcut; list.innerHTML = ""; return; }
    var results = rank(query);
    status.textContent = results.length ? t.count.replace("{n}", results.length) : t.empty.replace("{q}", query);
    list.innerHTML = results.slice(0, 40).map(function (x) {
      var where = x.section ? mark(x.section, words) + " <small>— " + escape(x.page) + "</small>" : mark(x.page, words);
      return '<li><a href="' + escape(x.href) + '"><span class="sr-where">' + where + '</span><span class="sr-text">' +
        snippet(x.text, words) + "</span></a></li>";
    }).join("");
  }

  function build() {
    dialog = document.createElement("dialog");
    dialog.className = "search-dialog";
    dialog.setAttribute("aria-label", opener.textContent.replace("/", "").trim());
    dialog.innerHTML = '<form method="dialog" role="search">' + opener.querySelector("svg").outerHTML +
      '<input type="search" autocomplete="off" spellcheck="false" />' +
      '<button type="button" class="search-close"></button></form>' +
      '<p class="search-status" aria-live="polite"></p><ol class="search-results"></ol>';
    input = dialog.querySelector("input");
    input.placeholder = t.placeholder;
    input.setAttribute("aria-label", t.placeholder);
    var close = dialog.querySelector(".search-close");
    close.textContent = t.close;
    close.addEventListener("click", function () { dialog.close(); });
    status = dialog.querySelector(".search-status");
    list = dialog.querySelector(".search-results");
    input.addEventListener("input", render);
    // A search box clears itself on the first Escape; here Escape always closes the dialog.
    input.addEventListener("keydown", function (ev) {
      if (ev.key === "Escape") { ev.preventDefault(); dialog.close(); }
    });
    dialog.querySelector("form").addEventListener("submit", function (ev) {
      // Enter opens the first result.
      var first = list.querySelector("a");
      ev.preventDefault();
      if (first) first.click();
    });
    dialog.addEventListener("keydown", function (ev) {
      if (ev.key !== "ArrowDown" && ev.key !== "ArrowUp") return;
      var links = Array.prototype.slice.call(list.querySelectorAll("a"));
      if (!links.length) return;
      var at = links.indexOf(document.activeElement);
      ev.preventDefault();
      if (ev.key === "ArrowDown") (links[at + 1] || links[0]).focus();
      else if (at <= 0) input.focus();
      else links[at - 1].focus();
    });
    list.addEventListener("click", function (ev) {
      var link = ev.target.closest("a");
      if (!link) return;
      // A result on this page only moves the page; close the dialog so it can be seen.
      var url = new URL(link.href, location.href);
      if (url.pathname === location.pathname) dialog.close();
    });
    dialog.addEventListener("click", function (ev) { if (ev.target === dialog) dialog.close(); });
    document.body.appendChild(dialog);
  }

  function open() {
    if (!dialog) build();
    if (!dialog.open) dialog.showModal();
    input.focus();
    input.select();
    status.textContent = entries ? t.shortcut : "…";
    load().then(render, function () { status.textContent = t.empty.replace("{q}", input.value); });
  }

  opener.hidden = false;
  opener.addEventListener("click", open);
  document.addEventListener("keydown", function (ev) {
    var typing = /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement.tagName) || document.activeElement.isContentEditable;
    if ((ev.key === "/" && !typing && !ev.metaKey && !ev.ctrlKey && !ev.altKey) ||
        (ev.key.toLowerCase() === "k" && (ev.metaKey || ev.ctrlKey))) {
      ev.preventDefault();
      open();
    }
  });
})();
