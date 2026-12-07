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
    var locale = lang === "zh" ? "zh-CN" : lang;

    var filter = function () {
      var words = input.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
      var total = 0;
      groups.forEach(function (group) {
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

    reverse.checked = params.get("reverse") === "1";
    input.addEventListener("input", filter);
    reverse.addEventListener("change", filter);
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
