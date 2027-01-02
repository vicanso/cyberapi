//! G3: a project rendered as a self-contained, read-only HTML documentation
//! page. Pure data in and HTML out (L0), so `cyberapi-bridge` serves it at
//! `GET /v1/docs/{project}` and unit tests verify it without a server.

use crate::assertions::Subject;
use crate::code::{CodeTarget, code};
use crate::doc_templates::{self, ResponseRef};
use crate::inherit::inherited;
use crate::mcp::{masked, masked_body};
use crate::model::{
    ApiSetting, ApiStatus, Collection, ContentType, Environment, HttpMethod, HttpRequest, KvParam, Variable,
    VariableCategory, path_param_names, replace_path_params, split_env_prefix,
};
use crate::schema_docs::{SchemaField, fields_of_schema_with_schemas};
use crate::send::{PreparedRequest, form_fields};
use crate::tree::{Tree, TreeData};
use std::collections::HashSet;
use std::fmt::Write as _;

const CODE_TARGETS: [CodeTarget; 5] = [
    CodeTarget::Curl,
    CodeTarget::Fetch,
    CodeTarget::Python,
    CodeTarget::Go,
    CodeTarget::Axios,
];

/// Half of the docs `ETag`. Bump it when the page markup changes so a
/// conditional GET does not keep the previous HTML after a deploy.
pub const RENDER: &str = "8";

/// A schema table longer than this starts folded to the first rows.
const SCHEMA_FOLD_AT: usize = 25;
const SCHEMA_PREVIEW: usize = 20;

/// Page behavior: search, folder visibility, one language for every sample,
/// environment substitution of `BASE_URL`, copy, schema folding, scroll spy.
const PAGE_SCRIPT: &str = r##"(function () {
  var search = document.getElementById('doc-search');
  var empty = document.getElementById('doc-empty');
  var count = document.getElementById('doc-count');
  var lang = document.getElementById('doc-lang');
  var env = document.getElementById('doc-env');
  var project = document.body.getAttribute('data-project') || '';
  var timer = 0;
  var total = document.querySelectorAll('article.api-card').length;

  function trimBase(value) {
    return String(value || '').replace(/\/+$/, '');
  }
  function selectedBase() {
    return env && env.value ? trimBase(env.value) : '';
  }
  function applySearch() {
    var q = ((search && search.value) || '').toLowerCase().trim();
    var matched = 0;
    document.querySelectorAll('article.api-card').forEach(function (card) {
      var show = !q || (card.getAttribute('data-search') || '').indexOf(q) !== -1;
      card.classList.toggle('hidden', !show);
      var link = document.querySelector('.nav-item[href="#' + card.id + '"]');
      if (link) link.classList.toggle('hidden', !show);
      if (show) matched += 1;
    });
    document.querySelectorAll('.folder-section').forEach(function (section) {
      var visible = section.querySelector('article.api-card:not(.hidden)');
      section.classList.toggle('hidden', !!q && !visible);
    });
    document.querySelectorAll('#doc-nav details.nav-group:not(.nav-models)').forEach(function (group) {
      var visible = group.querySelector('a.nav-item:not(.hidden)');
      group.classList.toggle('hidden', !!q && !visible);
      if (q && visible) group.open = true;
    });
    if (empty) empty.classList.toggle('hidden', !q || matched !== 0);
    if (count) count.textContent = q ? (matched + ' matching') : (total + ' APIs');
  }
  function sampleText(box, index) {
    var node = box.querySelector('.sample-json');
    var data = [];
    try { data = JSON.parse((node && node.textContent) || '[]'); } catch (err) { data = []; }
    return data[index] || data[0] || '';
  }
  function renderSamples() {
    var index = lang ? (parseInt(lang.value, 10) || 0) : 0;
    var base = selectedBase();
    document.querySelectorAll('.samples').forEach(function (box) {
      var text = sampleText(box, index);
      if (base) text = text.split('BASE_URL').join(base);
      var code = box.querySelector('code');
      if (code) code.textContent = text;
    });
    document.querySelectorAll('.uri-prefix').forEach(function (node) {
      node.textContent = base || node.getAttribute('data-placeholder') || 'BASE_URL';
    });
  }
  function flash(button) {
    var previous = button.getAttribute('data-label') || button.textContent;
    button.setAttribute('data-label', previous);
    button.textContent = 'Copied';
    window.setTimeout(function () { button.textContent = button.getAttribute('data-label') || previous; }, 1200);
  }
  function fallbackCopy(text) {
    try {
      var ta = document.createElement('textarea');
      ta.value = text;
      ta.setAttribute('readonly', '');
      ta.style.position = 'fixed';
      ta.style.left = '-9999px';
      ta.style.top = '-9999px';
      document.body.appendChild(ta);
      ta.focus();
      ta.select();
      var ok = false;
      try { ok = document.execCommand('copy'); } catch (err) { ok = false; }
      document.body.removeChild(ta);
      return ok;
    } catch (err) {
      return false;
    }
  }
  function writeText(button, text) {
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(function () {
        flash(button);
      }, function () {
        if (fallbackCopy(text)) flash(button);
      });
      return;
    }
    if (fallbackCopy(text)) flash(button);
  }
  function readJson(node, fallback) {
    try { return JSON.parse((node && node.textContent) || 'null') || fallback; } catch (err) { return fallback; }
  }
  function applyBase(text) {
    var base = selectedBase();
    return base ? String(text || '').split('BASE_URL').join(base) : String(text || '');
  }
  function promoteHeadings(md) {
    var lines = String(md || '').split('\n');
    var fence = '';
    return lines.map(function (line) {
      var t = line.trimStart();
      var m = t.match(/^(`{3,})/);
      if (m) {
        if (!fence) {
          fence = m[1];
        } else if (t.indexOf(fence) === 0 && t.slice(fence.length).trim() === '') {
          fence = '';
        }
        return line;
      }
      if (fence) return line;
      if (line.indexOf('#### ') === 0) return '### ' + line.slice(5);
      if (line.indexOf('### ') === 0) return '## ' + line.slice(4);
      return line;
    }).join('\n');
  }
  function attachEnvTable(apiMd, meta) {
    if (selectedBase() || !meta.envMarkdown) return apiMd;
    if (apiMd.indexOf('BASE_URL') === -1 && apiMd.indexOf('{{') === -1) return apiMd;
    var envMd = String(meta.envMarkdown || '').trim();
    if (envMd.indexOf('## ') === 0) envMd = '### ' + envMd.slice(3);
    return apiMd.trimEnd() + '\n\n' + envMd + '\n';
  }
  function collectSectionMarkdown(root, includeHeader, meta) {
    var parts = [];
    if (includeHeader) {
      var head = root.querySelector(':scope > .folder-heading h3');
      if (head) parts.push('# ' + head.textContent.trim());
      var desc = root.querySelector(':scope > .folder-heading .folder-desc');
      if (desc && desc.textContent.trim()) parts.push(desc.textContent.trim());
      if (!selectedBase() && meta.envMarkdown) parts.push(meta.envMarkdown.trim());
    }
    function walk(container) {
      Array.prototype.forEach.call(container.children, function (el) {
        if (el.matches && el.matches('.folder-section') && !el.classList.contains('hidden')) {
          var h = el.querySelector(':scope > .folder-heading h3');
          var d = el.querySelector(':scope > .folder-heading .folder-desc');
          if (h) parts.push('## ' + h.textContent.trim());
          if (d && d.textContent.trim()) parts.push(d.textContent.trim());
          walk(el);
        } else if (el.matches && el.matches('article.api-card') && !el.classList.contains('hidden')) {
          var md = readJson(el.querySelector(':scope > .md-json'), '');
          if (md) parts.push(applyBase(md).trim());
        }
      });
    }
    walk(root);
    return parts.join('\n\n') + '\n';
  }
  var foldAll = document.getElementById('nav-fold');
  var unfoldAll = document.getElementById('nav-unfold');
  if (foldAll) foldAll.addEventListener('click', function () {
    document.querySelectorAll('#doc-nav details').forEach(function (item) { item.open = false; });
  });
  if (unfoldAll) unfoldAll.addEventListener('click', function () {
    document.querySelectorAll('#doc-nav details').forEach(function (item) { item.open = true; });
  });
  if (search) search.addEventListener('input', function () {
    window.clearTimeout(timer);
    timer = window.setTimeout(applySearch, 100);
  });
  document.addEventListener('keydown', function (event) {
    var tag = (event.target && event.target.tagName) || '';
    var typing = tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
    if (event.key === '/' && !typing && search) {
      event.preventDefault();
      search.focus();
    }
    if ((event.metaKey || event.ctrlKey) && (event.key === 'k' || event.key === 'K') && search) {
      event.preventDefault();
      search.focus();
    }
    if (event.key === 'Escape' && event.target === search) {
      search.value = '';
      applySearch();
      search.blur();
    }
  });
  if (lang) {
    var savedLang = '';
    try { savedLang = localStorage.getItem('cyberapi-docs-lang') || ''; } catch (err) { savedLang = ''; }
    if (savedLang && lang.querySelector('option[value="' + savedLang + '"]')) lang.value = savedLang;
    lang.addEventListener('change', function () {
      try { localStorage.setItem('cyberapi-docs-lang', lang.value); } catch (err) {}
      renderSamples();
    });
  }
  if (env) {
    var savedEnv = '';
    try { savedEnv = localStorage.getItem('cyberapi-docs-env:' + project) || ''; } catch (err) { savedEnv = ''; }
    Array.prototype.forEach.call(env.options, function (option) {
      if (option.value && option.value === savedEnv) env.value = option.value;
    });
    env.addEventListener('change', function () {
      try { localStorage.setItem('cyberapi-docs-env:' + project, env.value); } catch (err) {}
      renderSamples();
    });
  }
  document.addEventListener('click', function (event) {
    var copy = event.target.closest && event.target.closest('.copy');
    if (copy) {
      var card = copy.closest('article.api-card');
      var kind = copy.getAttribute('data-copy');
      if (kind === 'code') {
        var code = copy.parentNode.querySelector('code');
        writeText(copy, code ? code.textContent : '');
      } else if (card && kind === 'path') {
        var path = card.querySelector('.uri-path');
        writeText(copy, path ? path.textContent : '');
      } else if (card && kind === 'url') {
        var prefix = card.querySelector('.uri-prefix');
        var pathNode = card.querySelector('.uri-path');
        var pathText = pathNode ? pathNode.textContent : '';
        var head = prefix ? prefix.textContent : '';
        writeText(copy, head ? (trimBase(head) + pathText) : pathText);
      } else if (card && kind === 'markdown') {
        var meta = readJson(document.getElementById('doc-md-meta'), {});
        var md = applyBase(promoteHeadings(readJson(card.querySelector(':scope > .md-json'), '')));
        writeText(copy, attachEnvTable(md, meta));
      } else if (kind === 'folder-markdown') {
        var folderSection = copy.closest('.folder-section');
        if (folderSection) {
          var meta = readJson(document.getElementById('doc-md-meta'), {});
          writeText(copy, collectSectionMarkdown(folderSection, true, meta));
        }
      } else if (kind === 'page-markdown') {
        var meta = readJson(document.getElementById('doc-md-meta'), {});
        var parts = [];
        if (meta.title) parts.push('# ' + meta.title);
        if (meta.description) parts.push(meta.description);
        if (!selectedBase() && meta.envMarkdown) parts.push(meta.envMarkdown.trim());
        var main = document.querySelector('main.content');
        var bodyMd = main ? collectSectionMarkdown(main, false, meta).trim() : '';
        if (bodyMd) parts.push(bodyMd);
        if (meta.modelsMarkdown) parts.push(meta.modelsMarkdown.trim());
        writeText(copy, parts.join('\n\n') + '\n');
      }
      return;
    }
    var link = event.target.closest && event.target.closest('a.permalink');
    if (link && navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(new URL(link.getAttribute('href'), location.href).href);
    }
    var fold = event.target.closest && event.target.closest('.fold');
    if (fold) {
      var row = fold.closest('tr');
      var depth = parseInt(row.getAttribute('data-depth') || '0', 10);
      var collapsed = row.classList.toggle('collapsed');
      fold.textContent = collapsed ? '\u25b8' : '\u25be';
      var next = row.nextElementSibling;
      while (next && next.getAttribute('data-depth') !== null && parseInt(next.getAttribute('data-depth'), 10) > depth) {
        next.classList.toggle('folded', collapsed);
        next = next.nextElementSibling;
      }
      return;
    }
    var more = event.target.closest && event.target.closest('.show-fields');
    if (more) {
      var wrap = more.closest('.schema-wrap');
      var closed = wrap.classList.toggle('collapsed');
      var n = more.getAttribute('data-count') || '';
      more.textContent = closed ? ('Show all ' + n + ' fields') : 'Show fewer fields';
      return;
    }
    var bodyTab = event.target.closest && event.target.closest('[data-body]');
    if (!bodyTab) return;
    var box = bodyTab.closest('.body-switch');
    if (!box) return;
    var which = bodyTab.getAttribute('data-body');
    box.querySelectorAll('[data-body]').forEach(function (button) {
      button.classList.toggle('active', button === bodyTab);
    });
    box.querySelectorAll('[data-body-pane]').forEach(function (pane) {
      pane.classList.toggle('hidden', pane.getAttribute('data-body-pane') !== which);
    });
  });
  if ('IntersectionObserver' in window) {
    var current = null;
    var observer = new IntersectionObserver(function (entries) {
      entries.forEach(function (entry) {
        if (!entry.isIntersecting) return;
        if (current) current.classList.remove('active');
        var item = document.querySelector('.nav-item[href="#' + entry.target.id + '"]');
        if (!item) return;
        item.classList.add('active');
        current = item;
      });
    }, { rootMargin: '-15% 0px -70% 0px', threshold: 0 });
    document.querySelectorAll('article.api-card').forEach(function (card) { observer.observe(card); });
  }
  var navToggle = document.getElementById('nav-toggle');
  var sidebar = document.querySelector('.sidebar');
  if (navToggle && sidebar) {
    var closeNav = function () {
      if (!sidebar.classList.contains('nav-open')) return;
      sidebar.classList.remove('nav-open');
      navToggle.setAttribute('aria-expanded', 'false');
    };
    navToggle.addEventListener('click', function () {
      var open = sidebar.classList.toggle('nav-open');
      navToggle.setAttribute('aria-expanded', open ? 'true' : 'false');
    });
    sidebar.addEventListener('click', function (event) {
      if (event.target.closest && event.target.closest('a.nav-item')) {
        closeNav();
      }
    });
    document.addEventListener('click', function (event) {
      if (!sidebar.contains(event.target)) {
        closeNav();
      }
    });
    document.addEventListener('keydown', function (event) {
      if (event.key === 'Escape') {
        closeNav();
      }
    });
  }
  applySearch();
  if ((lang && lang.value !== '0') || selectedBase()) renderSamples();
})();"##;

/// Renders `collection` and its `data`, `environments` and `variables` into a
/// standalone HTML5 document with secrets masked.
pub fn render(
    collection: &Collection,
    data: &TreeData,
    environments: &[Environment],
    variables: &[Variable],
) -> String {
    render_scope(collection, data, None, environments, variables)
}

/// F17: renders a single folder's subtree as a standalone HTML5 document,
/// preserving inherited folder headers and auth from ancestors in `data`.
pub fn render_folder(
    collection: &Collection,
    data: &TreeData,
    folder: &crate::ItemId,
    environments: &[Environment],
    variables: &[Variable],
) -> String {
    render_scope(collection, data, Some(folder), environments, variables)
}

fn render_scope(
    collection: &Collection,
    data: &TreeData,
    folder: Option<&crate::ItemId>,
    environments: &[Environment],
    variables: &[Variable],
) -> String {
    let tree = Tree::build(data);
    let top = match folder {
        Some(id) => tree.get(id).map(|node| node.children().to_vec()).unwrap_or_default(),
        None => tree.top_level_ids(),
    };
    let prefixes = leading_prefixes_in(data, &tree, &top);
    let mut linked_apis = HashSet::new();
    collect_scope_api_ids(data, &tree, &top, &mut linked_apis);
    let ctx = HtmlCtx {
        data,
        tree: &tree,
        variables,
        prefixes: &prefixes,
        linked_apis: &linked_apis,
    };
    let mut nav_html = String::new();
    let mut main_html = String::new();

    render_env_section(data, environments, variables, &prefixes, &mut main_html);
    walk_items(&ctx, &top, &[], &mut nav_html, &mut main_html);
    crate::docs_models::render_models_html(&data.settings.schemas, &mut nav_html, &mut main_html);

    let title_text = folder
        .and_then(|id| tree.get(id))
        .map(|node| node.name())
        .unwrap_or(&collection.name);
    let title = escape(title_text);
    let project_id = escape(collection.id.as_str());
    let api_count = count_apis(data, &tree, &top);
    let lang_options: String = CODE_TARGETS
        .iter()
        .enumerate()
        .map(|(index, target)| format!("<option value=\"{index}\">{}</option>", escape(target.label())))
        .collect();
    let desc = collection.description.trim();
    let desc_html = if desc.is_empty() {
        String::new()
    } else {
        format!("<p class=\"project-desc\">{}</p>", escape(desc))
    };
    let desc_for_meta = match folder {
        Some(id) => data
            .folders
            .iter()
            .find(|f| &f.id == id)
            .map(|f| f.settings.description.trim())
            .unwrap_or(""),
        None => desc,
    };
    let models_md = crate::docs_models::render_models_markdown(&data.settings.schemas, 2);
    let md_meta = serde_json::json!({
        "title": title_text.trim(),
        "description": desc_for_meta,
        "envMarkdown": crate::markdown_docs::render_env_section_md(data, environments, variables, &prefixes),
        "modelsMarkdown": models_md,
    });
    let md_meta_json = serde_json::to_string(&md_meta)
        .unwrap_or_else(|_| "{}".into())
        .replace('<', "\\u003c");

    // The same neutral surfaces, type, and method colors as the app. The
    // renderer does not know the reader's theme, so the page follows the OS.
    // Fonts are the bridge's, two levels up from `/v1/docs/{id}` (and from a
    // `--base-path`); a saved file falls back to the system face.
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} — CyberAPI Docs</title>
<style>
@font-face {{
  font-family: "IBM Plex Sans";
  src: url("../../fonts/IBMPlexSans.ttf") format("truetype");
  font-weight: 400;
  font-style: normal;
  font-display: swap;
}}
@font-face {{
  font-family: "JetBrains Mono";
  src: url("../../fonts/JetBrainsMono-Regular.ttf") format("truetype");
  font-weight: 400;
  font-style: normal;
  font-display: swap;
}}
@font-face {{
  font-family: "JetBrains Mono";
  src: url("../../fonts/JetBrainsMono-Bold.ttf") format("truetype");
  font-weight: 700;
  font-style: normal;
  font-display: swap;
}}
:root {{
  color-scheme: light;
  --bg: #ffffff;
  --sidebar: #f5f5f5;
  --panel: #fafafa;
  --fg: #0a0a0a;
  --muted: #737373;
  --line: #e5e5e5;
  --input: #e5e5e5;
  --hover: #e5e5e5;
  --code-bg: #f5f5f5;
  --tabbar: #f5f5f5;
  --tab-active: #ffffff;
  --get: #06b6d4;
  --post: #22c55e;
  --put: #f59e0b;
  --patch: #6366f1;
  --delete: #ef4444;
  --grpc: #9333ea;
  --ws: #0891b2;
  --warn: #eab308;
  --selection: #bfdbfe;
  --card-shadow: 0 1px 3px rgba(0, 0, 0, 0.05), 0 6px 18px rgba(0, 0, 0, 0.03);
}}
@media (prefers-color-scheme: dark) {{
  :root {{
    color-scheme: dark;
    --bg: #0a0a0a;
    --sidebar: #262626;
    --panel: #171717;
    --fg: #fafafa;
    --muted: #a3a3a3;
    --line: rgba(250, 250, 250, 0.12);
    --input: #2f2f2f;
    --hover: #525252;
    --code-bg: #0a0a0a;
    --tabbar: #0a0a0a;
    --tab-active: #171717;
    --get: #22d3ee;
    --post: #4ade80;
    --put: #fbbf24;
    --patch: #818cf8;
    --delete: #f87171;
    --grpc: #c084fc;
    --ws: #22d3ee;
    --warn: #facc15;
    --selection: #1d4ed8;
    --card-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.07), 0 4px 16px rgba(0, 0, 0, 0.35);
  }}
}}
* {{ box-sizing: border-box; }}
html {{ font-size: 14px; }}
body {{
  margin: 0;
  font-family: system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Noto Sans SC", "IBM Plex Sans", sans-serif;
  font-size: 14px;
  font-variant-numeric: tabular-nums;
  font-feature-settings: "tnum";
  background: var(--bg);
  color: var(--fg);
  line-height: 1.5;
  -webkit-font-smoothing: antialiased;
}}
::selection {{ background: var(--selection); }}
.layout {{
  display: flex;
  align-items: flex-start;
  min-height: 100vh;
}}
.sidebar {{
  width: 280px;
  flex-shrink: 0;
  background: var(--sidebar);
  border-right: 1px solid var(--line);
  padding: 12px;
  position: sticky;
  top: 0;
  height: 100vh;
  overflow-y: auto;
}}
.sidebar h1 {{
  font-size: 14px;
  font-weight: 600;
  line-height: 1.3;
  letter-spacing: -0.01em;
  margin: 2px 4px 10px;
  word-break: break-word;
}}
.search {{
  width: 100%;
  height: 30px;
  padding: 0 10px;
  border: 1px solid var(--input);
  border-radius: 6px;
  background: var(--bg);
  color: var(--fg);
  font: inherit;
  font-size: 13px;
  margin-bottom: 10px;
}}
.search::placeholder {{ color: var(--muted); }}
.search:focus {{
  border-color: var(--muted);
}}
.search:focus-visible {{
  outline: 2px solid var(--fg);
  outline-offset: 1px;
  border-color: var(--fg);
}}
.nav-folder {{
  font-size: 12px;
  font-weight: 600;
  color: var(--muted);
  margin: 14px 8px 4px;
}}
.nav-item {{
  display: flex;
  align-items: flex-start;
  gap: 6px;
  padding: 4px 8px;
  border-radius: 6px;
  text-decoration: none;
  color: var(--fg);
  font-size: 13px;
  line-height: 1.35;
  transition: background-color 0.14s ease, transform 0.12s cubic-bezier(0.22, 1, 0.36, 1);
}}
.nav-item:hover {{ background: var(--hover); color: var(--fg); }}
.nav-item:active {{
  background: var(--hover);
  transform: scale(0.985);
}}
.nav-name {{
  min-width: 0;
  text-wrap: pretty;
  word-break: break-word;
}}
.nav-item.deprecated .nav-name {{
  text-decoration: line-through;
  color: var(--muted);
}}
.content {{
  flex: 1;
  max-width: 1080px;
  padding: 24px 32px 48px;
  min-width: 0;
}}
.project-header {{
  margin-bottom: 20px;
  padding-bottom: 14px;
  border-bottom: 1px solid var(--line);
}}
.project-header-row, .folder-heading-row {{
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}}
.project-header h2 {{ margin: 0 0 4px 0; font-size: 20px; font-weight: 600; line-height: 1.25; letter-spacing: -0.02em; }}
.project-desc {{ margin: 0; color: var(--muted); font-size: 13px; white-space: pre-wrap; }}
.base-urls {{ margin: 4px 0 8px; }}
.base-urls .section-title {{ margin-top: 0; }}
.base-note {{ margin: 10px 0 4px; color: var(--muted); font-size: 13px; }}
.base-note code {{
  font-family: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 12px;
  color: var(--fg);
}}
.folder-heading {{
  margin: 28px 0 12px 0;
  padding-bottom: 6px;
  border-bottom: 1px solid var(--line);
}}
.folder-heading h3 {{ margin: 0; font-size: 16px; font-weight: 600; line-height: 1.3; letter-spacing: -0.015em; }}
.folder-desc {{ margin: 4px 0 0 0; color: var(--muted); font-size: 13px; white-space: pre-wrap; }}
.api-card, .model-card {{
  background: var(--panel);
  border: 1px solid var(--line);
  border-radius: 8px;
  padding: 16px 18px;
  margin-bottom: 16px;
  box-shadow: var(--card-shadow);
  content-visibility: auto;
  contain-intrinsic-size: auto 320px;
}}
.api-head {{ margin-bottom: 8px; }}
.address {{
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  flex: 0 1 auto;
  width: fit-content;
  max-width: 100%;
  min-width: 0;
  min-height: 30px;
  padding: 3px 10px;
  border: 1px solid var(--input);
  border-radius: 6px;
  background: var(--bg);
}}
.method {{
  flex: none;
  width: 4rem;
  font-family: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 12px;
  font-weight: 700;
  line-height: 1.35;
}}
.method-get {{ color: var(--get); }}
.method-post {{ color: var(--post); }}
.method-put {{ color: var(--put); }}
.method-patch {{ color: var(--patch); }}
.method-delete {{ color: var(--delete); }}
.nav-item .method {{
  width: 3.4rem;
  font-size: 11px;
}}
.method-grpc {{ color: var(--grpc); }}
.method-ws {{ color: var(--ws); }}
.uri {{
  font-family: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 13px;
  min-width: 0;
  word-break: break-all;
}}
.api-title {{
  font-size: 16px;
  font-weight: 600;
  line-height: 1.3;
  letter-spacing: -0.015em;
  margin: 0 0 8px 0;
}}
.auth {{
  flex: none;
  font-size: 12px;
  line-height: 1.4;
  color: var(--get);
  background: color-mix(in srgb, var(--get) 14%, transparent);
  border-radius: 6px;
  padding: 2px 8px;
}}
.api-title-row {{
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  margin: 0 0 8px 0;
}}
.api-title-row .api-title {{ margin: 0; }}
.api-title.deprecated {{
  text-decoration: line-through;
  color: var(--muted);
}}
.status-badge {{
  display: inline-flex;
  align-items: center;
  font-size: 11px;
  font-weight: 600;
  line-height: 1.4;
  padding: 2px 8px;
  border-radius: 999px;
}}
.status-developing {{
  color: var(--put);
  background: color-mix(in srgb, var(--put) 14%, transparent);
}}
.status-released {{
  color: var(--post);
  background: color-mix(in srgb, var(--post) 14%, transparent);
}}
.status-deprecated {{
  color: var(--delete);
  background: color-mix(in srgb, var(--delete) 16%, transparent);
  border: 1px solid color-mix(in srgb, var(--delete) 35%, transparent);
}}
.api-tags {{
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  margin: 8px 0 0 0;
}}
.tag-chip {{
  display: inline-flex;
  align-items: center;
  font-size: 11px;
  line-height: 1.4;
  padding: 1px 8px;
  border-radius: 999px;
  border: 1px solid var(--line);
  background: var(--bg);
  color: var(--muted);
}}
.api-desc {{
  color: var(--muted);
  font-size: 13px;
  white-space: pre-wrap;
  margin: 8px 0 12px 0;
}}
.section-title {{
  font-size: 13px;
  font-weight: 600;
  color: var(--fg);
  margin: 16px 0 6px 0;
}}
table {{
  width: 100%;
  border-collapse: collapse;
  font-size: 12px;
  margin-bottom: 8px;
}}
th, td {{
  text-align: left;
  padding: 6px 8px;
  border-bottom: 1px solid var(--line);
  vertical-align: top;
}}
th {{ color: var(--muted); font-weight: 600; font-size: 12px; }}
.params td.dim, .schema td:nth-child(2) {{ color: var(--muted); }}
.mono {{ font-family: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 12px; }}
.req {{ color: var(--warn); font-weight: 600; }}
.schema .req {{ margin-left: 6px; }}
.opt {{ color: var(--muted); }}
pre {{
  background: var(--code-bg);
  border: 1px solid var(--line);
  padding: 12px;
  border-radius: 6px;
  overflow-x: auto;
  font-family: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 13px;
  line-height: 1.45;
  margin: 0 0 8px 0;
}}
.tabs {{
  display: flex;
  flex-wrap: wrap;
  width: fit-content;
  max-width: 100%;
  gap: 2px;
  padding: 2px;
  margin: 0 0 8px 0;
  background: var(--tabbar);
  border-radius: 8px;
}}
.tab-btn {{
  border: 0;
  background: transparent;
  color: var(--muted);
  font: inherit;
  font-size: 12px;
  padding: 4px 10px;
  border-radius: 6px;
  cursor: pointer;
  transition: color 0.14s ease, background-color 0.14s ease, transform 0.12s cubic-bezier(0.22, 1, 0.36, 1);
}}
.tab-btn:hover {{ color: var(--fg); }}
.tab-btn.active {{
  background: var(--tab-active);
  color: var(--fg);
}}
.hidden {{ display: none !important; }}
.nav-tools {{
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0 0 8px;
}}
.nav-tools button, .copy, .show-fields, .fold {{
  border: 1px solid var(--input);
  background: var(--bg);
  color: var(--muted);
  font: inherit;
  font-size: 12px;
  border-radius: 6px;
  padding: 3px 8px;
  cursor: pointer;
  transition: color 0.14s ease, background-color 0.14s ease, transform 0.12s cubic-bezier(0.22, 1, 0.36, 1);
}}
.nav-tools button:active, .copy:active, .show-fields:active, .tab-btn:active, .nav-toggle:active {{
  transform: scale(0.975);
}}
.nav-tools button:hover, .copy:hover, .show-fields:hover {{ color: var(--fg); }}
#doc-count {{ margin-left: auto; color: var(--muted); font-size: 12px; }}
.lang-switch, .env-switch {{
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0 0 10px;
  color: var(--muted);
  font-size: 12px;
}}
.lang-switch select, .env-switch select {{
  font: inherit;
  font-size: 12px;
  color: var(--fg);
  background: var(--bg);
  border: 1px solid var(--input);
  border-radius: 6px;
  padding: 3px 8px;
  max-width: 100%;
}}
.nav-group {{ margin: 2px 0; }}
.nav-group > summary {{
  display: flex;
  align-items: baseline;
  gap: 6px;
  list-style: none;
  cursor: pointer;
}}
.nav-group > summary::-webkit-details-marker {{ display: none; }}
.nav-folder {{
  margin: 8px 4px 2px;
}}
.nav-folder-name {{
  color: inherit;
  text-decoration: none;
  min-width: 0;
}}
.nav-folder-name:hover {{ color: var(--fg); }}
.nav-count {{
  margin-left: auto;
  color: var(--muted);
  font-size: 11px;
  font-weight: 600;
}}
.nav-items {{ margin-left: 8px; }}
.nav-item.active {{ background: var(--hover); }}
.permalink {{
  opacity: 0;
  margin-right: 6px;
  color: var(--muted);
  text-decoration: none;
  font-weight: 600;
}}
.api-title:hover .permalink, .permalink:focus {{ opacity: 1; }}
.ref-link {{
  color: inherit;
  font-weight: 600;
  text-decoration: underline;
  text-underline-offset: 2px;
}}
.ref-link:hover {{ color: var(--get); }}
.ref-notes {{
  margin: 6px 0 8px;
  padding-left: 18px;
  font-size: 12px;
  color: var(--muted);
}}
.ref-notes li {{ margin: 2px 0; }}
.code-block {{ position: relative; }}
.code-block .copy {{ position: absolute; top: 6px; right: 6px; }}
.code-block pre {{ padding-right: 72px; }}
.guide {{
  display: inline-block;
  width: calc(var(--d) * 12px);
  height: 0.85em;
  border-left: 1px solid var(--line);
  margin-right: 6px;
  vertical-align: -0.05em;
}}
.fold {{
  border: 0;
  background: transparent;
  padding: 0 4px 0 0;
}}
tr.folded {{ display: none; }}
.schema-wrap.collapsed .schema-extra {{ display: none; }}
.schema-wrap.collapsed {{ position: relative; }}
.schema-wrap.collapsed::after {{
  content: "";
  position: absolute;
  left: 0;
  right: 0;
  bottom: 28px;
  height: 40px;
  background: linear-gradient(transparent, var(--panel));
  pointer-events: none;
}}
.show-fields {{ border: 0; background: transparent; color: var(--get); padding: 4px 0 8px; }}
.empty {{ color: var(--muted); font-size: 13px; margin: 12px 0; }}
.sidebar-head {{
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}}
.sidebar-head h1 {{ margin-bottom: 10px; }}
.nav-toggle {{
  display: none;
  flex-shrink: 0;
  height: 28px;
  padding: 0 10px;
  border: 1px solid var(--input);
  border-radius: 6px;
  background: var(--bg);
  color: var(--fg);
  font: inherit;
  font-size: 12px;
  cursor: pointer;
  transition: background-color 0.14s ease, transform 0.12s cubic-bezier(0.22, 1, 0.36, 1);
}}
.nav-toggle:hover {{ background: var(--hover); }}
@media (max-width: 860px) {{
  .layout {{ flex-direction: column; }}
  .sidebar {{
    width: 100%;
    height: auto;
    position: sticky;
    top: 0;
    z-index: 20;
    border-right: 0;
    border-bottom: 1px solid var(--line);
    padding: 12px 16px;
    overflow: visible;
  }}
  @supports (backdrop-filter: blur(12px)) {{
    .sidebar {{
      background: color-mix(in srgb, var(--sidebar) 84%, transparent);
      backdrop-filter: blur(12px);
      -webkit-backdrop-filter: blur(12px);
    }}
  }}
  .nav-toggle {{ display: inline-flex; align-items: center; }}
  .sidebar #doc-nav {{
    max-height: 0;
    opacity: 0;
    margin-top: 0;
    overflow: hidden;
    visibility: hidden;
    pointer-events: none;
    transition: max-height 0.2s cubic-bezier(0.22, 1, 0.36, 1), opacity 0.16s ease, margin-top 0.2s ease, visibility 0s linear 0.2s;
  }}
  .sidebar.nav-open #doc-nav {{
    max-height: 55vh;
    opacity: 1;
    overflow-y: auto;
    margin-top: 8px;
    visibility: visible;
    pointer-events: auto;
    transition: max-height 0.2s cubic-bezier(0.22, 1, 0.36, 1), opacity 0.16s ease, margin-top 0.2s ease, visibility 0s linear 0s;
  }}
  .content {{
    padding: 16px;
    max-width: 100%;
    width: 100%;
  }}
  table {{
    display: block;
    overflow-x: auto;
    max-width: 100%;
  }}
  .api-head {{ flex-wrap: wrap; }}
}}
@media (prefers-reduced-motion: reduce) {{
  .nav-tools button, .copy, .show-fields, .tab-btn, .nav-toggle, .nav-item, .sidebar #doc-nav, .sidebar.nav-open #doc-nav {{
    transition: none;
  }}
  .nav-tools button:active, .copy:active, .show-fields:active, .tab-btn:active, .nav-toggle:active, .nav-item:active {{
    transform: none;
  }}
}}
@media (prefers-contrast: more) {{
  :root {{
    --line: #525252;
    --input: #525252;
    --muted: #404040;
  }}
  .api-card, .search, .nav-tools button, .copy, .show-fields, .nav-toggle {{
    border-width: 1.5px;
  }}
}}
@media (prefers-color-scheme: dark) and (prefers-contrast: more) {{
  :root {{
    --line: #a3a3a3;
    --input: #a3a3a3;
    --muted: #d4d4d8;
  }}
}}
@media (prefers-reduced-transparency: reduce) {{
  .sidebar {{
    background: var(--sidebar);
    backdrop-filter: none;
    -webkit-backdrop-filter: none;
  }}
}}
</style>
</head>
<body data-project="{project_id}">
<div class="layout">
  <aside class="sidebar">
    <div class="sidebar-head">
      <h1>{title}</h1>
      <button type="button" id="nav-toggle" class="nav-toggle" aria-expanded="false" aria-controls="doc-nav">Menu</button>
    </div>
    <input id="doc-search" class="search" type="search" placeholder="Filter APIs…" aria-label="Filter APIs">
    <div class="nav-tools">
      <button type="button" id="nav-fold">Collapse</button>
      <button type="button" id="nav-unfold">Expand</button>
      <span id="doc-count">{api_count} APIs</span>
    </div>
    <label class="lang-switch">Language <select id="doc-lang">{lang_options}</select></label>
    <nav id="doc-nav">{nav_html}</nav>
  </aside>
  <main class="content">
    <header class="project-header">
      <div class="project-header-row">
        <h2>{title}</h2>
        <button type="button" class="copy" data-copy="page-markdown">Copy Markdown</button>
      </div>
      {desc_html}
    </header>
    <p id="doc-empty" class="empty hidden">No matching APIs found</p>
    {main_html}
  </main>
</div>
<script type="application/json" id="doc-md-meta">{md_meta_json}</script>
<script>
{script}
</script>
</body>
</html>"#,
        script = PAGE_SCRIPT
    )
}

/// Names of a leading `{{variable}}` on any API in `top`, in the order the page
/// walks the tree. One name is shown as `BASE_URL`; two names each keep their own.
pub(crate) fn leading_prefixes_in(data: &TreeData, tree: &Tree, top: &[crate::ItemId]) -> Vec<String> {
    let mut names = Vec::new();
    fn walk(data: &TreeData, tree: &Tree, ids: &[crate::ItemId], names: &mut Vec<String>) {
        for id in ids {
            if let Some(api) = data.apis.iter().find(|api| &api.id == id) {
                if let Some(name) = split_env_prefix(&api.request.uri).0
                    && !names.iter().any(|seen| seen == name)
                {
                    names.push(name.to_string());
                }
            } else if data.folders.iter().any(|folder| &folder.id == id) {
                let children = tree.get(id).map(|node| node.children().to_vec()).unwrap_or_default();
                walk(data, tree, &children, names);
            }
        }
    }
    walk(data, tree, top, &mut names);
    names
}

fn count_apis(data: &TreeData, tree: &Tree, ids: &[crate::ItemId]) -> usize {
    let mut count = 0;
    for id in ids {
        if data.apis.iter().any(|api| &api.id == id) {
            count += 1;
        } else if data.folders.iter().any(|folder| &folder.id == id) {
            let children = tree.get(id).map(|node| node.children().to_vec()).unwrap_or_default();
            count += count_apis(data, tree, &children);
        }
    }
    count
}

/// The address a reader sees. The path after a leading prefix is unchanged.
/// One shared prefix is the placeholder `BASE_URL` plus the path; anything
/// else stays the stored URI.
fn display_uri_parts(uri: &str, prefixes: &[String]) -> (Option<String>, String) {
    let (name, rest) = split_env_prefix(uri);
    match name {
        Some(name) if prefixes.len() == 1 && prefixes[0] == name => (Some("BASE_URL".into()), rest.to_string()),
        _ => (None, uri.to_string()),
    }
}

pub(crate) fn display_uri(uri: &str, prefixes: &[String]) -> String {
    let (prefix, rest) = display_uri_parts(uri, prefixes);
    match prefix {
        Some(prefix) => format!("{prefix}{rest}"),
        None => rest,
    }
}

/// First non-empty line is the title. Further lines belong with the description.
pub(crate) fn displayed_name(name: &str) -> (String, String) {
    let mut lines = name.split('\n').map(str::trim).filter(|line| !line.is_empty());
    let title = lines.next().unwrap_or("").to_string();
    (title, lines.collect::<Vec<_>>().join("\n"))
}

fn search_blob(parts: &[&str]) -> String {
    parts
        .iter()
        .flat_map(|part| part.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub(crate) fn joined_description(extra: &str, description: &str) -> String {
    let description = description.trim();
    let extra = extra.trim();
    if extra.is_empty() || description.contains(extra) {
        description.to_string()
    } else if description.is_empty() {
        extra.to_string()
    } else {
        format!("{extra}\n\n{description}")
    }
}

fn render_env_section(
    data: &TreeData,
    environments: &[Environment],
    variables: &[Variable],
    prefixes: &[String],
    out: &mut String,
) {
    if prefixes.is_empty() {
        return;
    }
    let one = prefixes.len() == 1;
    // One prefix with no stored value still reads as BASE_URL in the paths.
    // An empty table under the project description would not explain it.
    if one
        && !variables
            .iter()
            .any(|var| var.category == VariableCategory::Environment && var.enabled && var.name == prefixes[0])
    {
        return;
    }
    let _ = writeln!(
        out,
        "<section class=\"base-urls\"><div class=\"section-title\">Base URL</div>"
    );
    if prefixes.len() == 1 {
        let mut options = String::new();
        for var in variables
            .iter()
            .filter(|var| var.category == VariableCategory::Environment && var.enabled && var.name == prefixes[0])
        {
            let val = if data.settings.secret_variables.contains(&var.id) {
                crate::mcp::MASK.to_string()
            } else {
                masked(&var.name, &var.value)
            };
            if val.is_empty() || val.contains(crate::mcp::MASK) {
                continue;
            }
            let env_name = var
                .environment
                .as_ref()
                .and_then(|id| environments.iter().find(|env| &env.id == id))
                .map(|env| env.name.as_str())
                .unwrap_or("Shared");
            let _ = write!(
                options,
                "<option value=\"{}\">{}</option>",
                escape(&val),
                escape(env_name)
            );
        }
        if !options.is_empty() {
            let _ = writeln!(
                out,
                "<label class=\"env-switch\">Environment <select id=\"doc-env\"><option value=\"\">Placeholder (BASE_URL)</option>{options}</select></label>"
            );
        }
    }
    for name in prefixes {
        if !one {
            let _ = writeln!(
                out,
                "<p class=\"base-note\">In paths: <code>{{{{{}}}}}</code></p>",
                escape(name)
            );
        }
        let mut rows: Vec<&Variable> = variables
            .iter()
            .filter(|var| var.category == VariableCategory::Environment && var.enabled && var.name == *name)
            .collect();
        rows.sort_by_key(|var| match &var.environment {
            None => (0, 0usize),
            Some(id) => (
                1,
                environments.iter().position(|env| &env.id == id).unwrap_or(usize::MAX),
            ),
        });
        if rows.is_empty() {
            continue;
        }
        let _ = writeln!(
            out,
            "<table><thead><tr><th>Environment</th><th>Value</th></tr></thead><tbody>"
        );
        for var in rows {
            let env_name = var
                .environment
                .as_ref()
                .and_then(|id| environments.iter().find(|env| &env.id == id))
                .map(|env| env.name.as_str())
                .unwrap_or("Shared");
            let val = if data.settings.secret_variables.contains(&var.id) {
                "***".to_string()
            } else {
                masked(&var.name, &var.value)
            };
            let _ = writeln!(
                out,
                "<tr><td>{}</td><td class=\"mono\">{}</td></tr>",
                escape(env_name),
                escape(&val)
            );
        }
        let _ = writeln!(out, "</tbody></table>");
    }
    let _ = writeln!(out, "</section>");
}

struct HtmlCtx<'a> {
    data: &'a TreeData,
    tree: &'a Tree,
    variables: &'a [Variable],
    prefixes: &'a [String],
    linked_apis: &'a HashSet<crate::ItemId>,
}

fn collect_scope_api_ids(data: &TreeData, tree: &Tree, ids: &[crate::ItemId], out: &mut HashSet<crate::ItemId>) {
    for id in ids {
        if data.apis.iter().any(|api| &api.id == id) {
            out.insert(id.clone());
        } else if let Some(node) = tree.get(id) {
            collect_scope_api_ids(data, tree, node.children(), out);
        }
    }
}

fn walk_items(ctx: &HtmlCtx<'_>, ids: &[crate::ItemId], folder_path: &[String], nav: &mut String, main: &mut String) {
    for id in ids {
        if let Some(folder) = ctx.data.folders.iter().find(|f| &f.id == id) {
            let mut next_path = folder_path.to_vec();
            next_path.push(folder.name.clone());
            let anchor = format!("folder-{}", folder.id);
            let count = api_descendant_count(ctx.data, ctx.tree, id);
            let joined = next_path.join(" / ");
            let desc = folder.settings.description.trim();
            let desc_html = if desc.is_empty() {
                String::new()
            } else {
                format!("<p class=\"folder-desc\">{}</p>", escape(desc))
            };
            let _ = writeln!(
                nav,
                "<details class=\"nav-group\" open><summary class=\"nav-folder\"><a class=\"nav-folder-name\" href=\"#{anchor}\">{}</a><span class=\"nav-count\">{count}</span></summary><div class=\"nav-items\">",
                escape(&folder.name)
            );
            let _ = writeln!(
                main,
                "<section class=\"folder-section\" id=\"{anchor}\"><div class=\"folder-heading\"><div class=\"folder-heading-row\"><h3>{}</h3><button type=\"button\" class=\"copy\" data-copy=\"folder-markdown\">Copy Markdown</button></div>{desc_html}</div>",
                escape(&joined)
            );
            let children = ctx
                .tree
                .get(id)
                .map(|node| node.children().to_vec())
                .unwrap_or_default();
            walk_items(ctx, &children, &next_path, nav, main);
            let _ = writeln!(nav, "</div></details>");
            let _ = writeln!(main, "</section>");
        } else if let Some(api) = ctx.data.apis.iter().find(|a| &a.id == id) {
            render_api(ctx, api, folder_path, nav, main);
        }
    }
}

fn api_descendant_count(data: &TreeData, tree: &Tree, id: &crate::ItemId) -> usize {
    let children = tree.get(id).map(|node| node.children().to_vec()).unwrap_or_default();
    children
        .iter()
        .map(|child| {
            if data.apis.iter().any(|api| &api.id == child) {
                1
            } else {
                api_descendant_count(data, tree, child)
            }
        })
        .sum()
}

fn status_badge_html(status: ApiStatus) -> String {
    match status {
        ApiStatus::None => String::new(),
        ApiStatus::Developing => "<span class=\"status-badge status-developing\">Developing</span>".into(),
        ApiStatus::Released => "<span class=\"status-badge status-released\">Released</span>".into(),
        ApiStatus::Deprecated => "<span class=\"status-badge status-deprecated\">Deprecated</span>".into(),
    }
}

fn render_api(ctx: &HtmlCtx<'_>, api: &ApiSetting, folder_path: &[String], nav: &mut String, main: &mut String) {
    let data = ctx.data;
    let variables = ctx.variables;
    let prefixes = ctx.prefixes;
    let req = &api.request;
    let badge_cls = method_badge_class(req.method);
    let method_str = req.method.as_str();
    let (title, extra) = displayed_name(&api.name);
    let description = joined_description(&extra, &req.description);
    let folder = folder_path.join("/");
    let status_kw = match req.status {
        ApiStatus::None => String::new(),
        ApiStatus::Developing => "developing @developing".into(),
        ApiStatus::Released => "released @released".into(),
        ApiStatus::Deprecated => "deprecated @deprecated".into(),
    };
    let tags_kw: String = req
        .tags
        .iter()
        .map(|t| format!("{t} #{t}"))
        .collect::<Vec<_>>()
        .join(" ");
    let search_key = search_blob(&[
        folder.as_str(),
        title.as_str(),
        extra.as_str(),
        description.as_str(),
        method_str,
        req.uri.as_str(),
        status_kw.as_str(),
        tags_kw.as_str(),
    ]);
    let anchor = format!("api-{}", api.id);
    let deprecated_cls = if req.status == ApiStatus::Deprecated {
        " deprecated"
    } else {
        ""
    };

    let _ = writeln!(
        nav,
        "<a class=\"nav-item{deprecated_cls}\" href=\"#{anchor}\" data-search=\"{}\"><span class=\"method {badge_cls}\">{method_str}</span><span class=\"nav-name\" title=\"{}\">{}</span></a>",
        escape(&search_key),
        escape(&title),
        escape(&title)
    );

    let _ = writeln!(
        main,
        "<article id=\"{anchor}\" class=\"api-card\" data-search=\"{}\">",
        escape(&search_key)
    );
    let inh = inherited(data, &api.id);
    let auth_badge = auth_label(inh.auth(&req.auth))
        .map(|label| format!("<span class=\"auth\">Auth: {}</span>", escape(&label)))
        .unwrap_or_default();
    let status_badge = status_badge_html(req.status);
    let tags_html = if req.tags.is_empty() {
        String::new()
    } else {
        let chips: String = req
            .tags
            .iter()
            .map(|tag| format!("<span class=\"tag-chip\">#{}</span>", escape(tag)))
            .collect();
        format!("<div class=\"api-tags\">{chips}</div>")
    };
    let (prefix, raw_path) = display_uri_parts(&req.uri, prefixes);
    let uri_rewritten = doc_templates::rewrite_text(data, prefixes, &raw_path);
    let path = uri_rewritten.value;
    let prefix_html = prefix
        .as_ref()
        .map(|text| {
            format!(
                "<span class=\"uri-prefix\" data-placeholder=\"{}\">{}</span>",
                escape(text),
                escape(text)
            )
        })
        .unwrap_or_default();
    let _ = writeln!(
        main,
        "<div class=\"api-head\"><div class=\"api-title-row\"><h4 class=\"api-title{deprecated_cls}\"><a class=\"permalink\" href=\"#{anchor}\">#</a>{}</h4>{status_badge}</div><div class=\"address\"><span class=\"method {badge_cls}\">{method_str}</span><code class=\"uri\">{prefix_html}<span class=\"uri-path\">{}</span></code>{auth_badge}<button type=\"button\" class=\"copy\" data-copy=\"path\">Copy path</button><button type=\"button\" class=\"copy\" data-copy=\"url\">Copy URL</button><button type=\"button\" class=\"copy\" data-copy=\"markdown\">Copy Markdown</button></div>{tags_html}</div>",
        escape(&title),
        escape(&path)
    );
    if !description.is_empty() {
        let _ = writeln!(main, "<div class=\"api-desc\">{}</div>", escape(&description));
    }
    doc_templates::render_ref_notes_html(&uri_rewritten.refs, ctx.linked_apis, main);

    // Input parameters: path, query, headers (inherited + own), form/multipart fields.
    render_params_table(ctx, api, main);

    // F11: request body JSON Schema fields.
    let mut request_schema = String::new();
    if let Some(schema_text) = req.request_schema.as_deref().map(str::trim).filter(|s| !s.is_empty())
        && let Ok(fields) = fields_of_schema_with_schemas(schema_text, &data.settings.schemas)
        && !fields.is_empty()
    {
        render_schema_table("Request Body Schema", &fields, &mut request_schema);
    }

    // Request body sample/raw if present. A JSON sample sits beside its schema
    // on two tabs when both exist, so the card is not two long blocks.
    let mut request_sample = String::new();
    if req.method == HttpMethod::Grpc {
        let grpc = crate::grpc::GrpcBody::read(&req.body);
        let call = format!("{}/{}", grpc.service.trim(), grpc.method.trim());
        let has_call = !grpc.service.trim().is_empty() || !grpc.method.trim().is_empty();
        let has_msg = !grpc.message.trim().is_empty();
        if has_call || has_msg {
            let _ = writeln!(main, "<div class=\"section-title\">gRPC Call</div>");
            if has_call {
                let _ = writeln!(main, "<p class=\"mono\">{}</p>", escape(&call));
            }
            if has_msg {
                let msg = doc_templates::rewrite_text(data, prefixes, &masked_body(&grpc.message));
                let _ = writeln!(main, "<pre><code>{}</code></pre>", escape(&msg.value));
                doc_templates::render_ref_notes_html(&msg.refs, ctx.linked_apis, main);
            }
        }
    } else if req.content_type == ContentType::GraphQl && !req.body.trim().is_empty() {
        let gql = crate::graphql::GraphQlBody::read(&req.body);
        if !gql.query.trim().is_empty() {
            let query = doc_templates::rewrite_text(data, prefixes, gql.query.trim());
            let _ = writeln!(main, "<div class=\"section-title\">GraphQL Query</div>");
            let _ = writeln!(main, "<pre><code>{}</code></pre>", escape(&query.value));
            doc_templates::render_ref_notes_html(&query.refs, ctx.linked_apis, main);
        }
        if !gql.variables.trim().is_empty() {
            let vars = doc_templates::rewrite_text(data, prefixes, &masked_body(&gql.variables));
            let _ = writeln!(main, "<div class=\"section-title\">GraphQL Variables</div>");
            let _ = writeln!(main, "<pre><code>{}</code></pre>", escape(&vars.value));
            doc_templates::render_ref_notes_html(&vars.refs, ctx.linked_apis, main);
        }
    } else if req.method.has_body()
        && !matches!(req.content_type, ContentType::Form | ContentType::Multipart)
        && !req.body.trim().is_empty()
    {
        let body = doc_templates::rewrite_text(data, prefixes, &masked_body(&req.body));
        let _ = writeln!(request_sample, "<div class=\"section-title\">Request Body</div>");
        let _ = writeln!(request_sample, "<pre><code>{}</code></pre>", escape(&body.value));
        doc_templates::render_ref_notes_html(&body.refs, ctx.linked_apis, &mut request_sample);
    }
    if !request_schema.is_empty() && !request_sample.is_empty() {
        let _ = writeln!(
            main,
            "<div class=\"body-switch\"><div class=\"tabs\"><button type=\"button\" class=\"tab-btn active\" data-body=\"schema\">Schema</button><button type=\"button\" class=\"tab-btn\" data-body=\"sample\">Sample</button></div><div data-body-pane=\"schema\">{request_schema}</div><div data-body-pane=\"sample\" class=\"hidden\">{request_sample}</div></div>"
        );
    } else {
        main.push_str(&request_schema);
        main.push_str(&request_sample);
    }

    // F11: response body JSON Schema assertion fields.
    if let Some(assertion) = req
        .assertions
        .iter()
        .find(|a| a.subject == Subject::Schema && !a.expected.trim().is_empty())
        && let Ok(fields) = fields_of_schema_with_schemas(&assertion.expected, &data.settings.schemas)
        && !fields.is_empty()
    {
        render_schema_table("Response Body Schema", &fields, main);
    }

    // F3: saved response examples.
    if !req.examples.is_empty() {
        let _ = writeln!(main, "<div class=\"section-title\">Response Examples</div>");
        for example in &req.examples {
            let body_pretty = serde_json::from_str::<serde_json::Value>(&example.body)
                .map(|v| crate::format::json(&v))
                .unwrap_or_else(|_| example.body.clone());
            let _ = writeln!(
                main,
                "<div><span class=\"mono\"><strong>{}</strong> — HTTP {}</span><pre><code>{}</code></pre></div>",
                escape(&example.name),
                example.status,
                escape(&masked_body(&body_pretty))
            );
        }
    }

    // B6: multi-language code snippets.
    render_code_snippets(data, api, variables, prefixes, main);

    // LLM-friendly per-card Markdown embedded once without duplicate DOM nodes.
    let card_md = crate::markdown_docs::render_api_card_md(data, api, variables, prefixes);
    let card_md_json = serde_json::to_string(&card_md)
        .unwrap_or_else(|_| "\"\"".into())
        .replace('<', "\\u003c");
    let _ = writeln!(
        main,
        "<script type=\"application/json\" class=\"md-json\">{card_md_json}</script>"
    );

    let _ = writeln!(main, "</article>");
}

pub(crate) fn auth_label(auth: &crate::auth::Auth) -> Option<String> {
    use crate::auth::{Auth, KeyPlace};
    match auth {
        Auth::Inherit | Auth::None => None,
        Auth::Basic { .. } => Some("Basic".into()),
        Auth::Digest { .. } => Some("Digest".into()),
        Auth::Bearer { .. } => Some("Bearer".into()),
        Auth::JwtBearer(jwt) => Some(format!("JWT Bearer ({})", jwt.algorithm.as_str())),
        Auth::ApiKey { name, place, .. } => {
            let trimmed = name.trim();
            let where_str = match place {
                KeyPlace::Header => "Header",
                KeyPlace::Query => "Query",
            };
            if trimmed.is_empty() {
                Some(format!("API Key ({where_str})"))
            } else {
                Some(format!("API Key ({where_str}: {trimmed})"))
            }
        }
        Auth::OAuth2(_) => Some("OAuth 2.0".into()),
        Auth::AwsSigV4(_) => Some("AWS SigV4".into()),
    }
}

fn masked_auth_signed(auth: &crate::auth::Auth, query: bool) -> Option<crate::auth::Signed> {
    use crate::auth::{Auth, KeyPlace, Signed};
    match auth {
        Auth::Inherit | Auth::None => None,
        Auth::Basic { username, password } if !username.trim().is_empty() || !password.trim().is_empty() => {
            Some(Signed::Header {
                name: "Authorization".into(),
                value: format!("Basic <{}:{}>", username.trim(), masked("password", password.trim())),
            })
        }
        Auth::Digest { username, password } if !username.trim().is_empty() || !password.trim().is_empty() => {
            Some(Signed::Header {
                name: "Authorization".into(),
                value: format!("Digest <{}:{}>", username.trim(), masked("password", password.trim())),
            })
        }
        Auth::Bearer { token } if !token.trim().is_empty() => Some(Signed::Header {
            name: "Authorization".into(),
            value: format!("Bearer {}", masked("token", token.trim())),
        }),
        Auth::JwtBearer(jwt) if jwt.has_credentials() => {
            if jwt.place == KeyPlace::Query && query {
                Some(Signed::Query {
                    name: jwt.effective_query_param().to_string(),
                    value: crate::mcp::MASK.into(),
                })
            } else {
                Some(Signed::Header {
                    name: "Authorization".into(),
                    value: crate::jwt_bearer::header_value(&jwt.prefix, crate::mcp::MASK),
                })
            }
        }
        Auth::ApiKey { name, value, place } if !name.trim().is_empty() => {
            let name = name.trim().to_string();
            let value = masked("api_key", value.trim());
            if *place == KeyPlace::Query && query {
                Some(Signed::Query { name, value })
            } else {
                Some(Signed::Header { name, value })
            }
        }
        Auth::OAuth2(oauth)
            if !oauth.token_url.trim().is_empty()
                || !oauth.authorization_url.trim().is_empty()
                || !oauth.device_authorization_url.trim().is_empty()
                || !oauth.client_id.trim().is_empty() =>
        {
            Some(Signed::Header {
                name: "Authorization".into(),
                value: format!("Bearer {}", crate::mcp::MASK),
            })
        }
        Auth::AwsSigV4(aws) if aws.has_credentials() => Some(Signed::Header {
            name: "Authorization".into(),
            value: format!(
                "AWS4-HMAC-SHA256 Credential={}/<date>/{}/{}/aws4_request, ...",
                masked("access_key", aws.access_key.trim()),
                if aws.region.trim().is_empty() {
                    "us-east-1"
                } else {
                    aws.region.trim()
                },
                aws.service.trim()
            ),
        }),
        _ => None,
    }
}

pub(crate) struct DocParam {
    pub(crate) name: String,
    pub(crate) place: &'static str,
    pub(crate) value: String,
    pub(crate) description: String,
    pub(crate) refs: Vec<ResponseRef>,
    pub(crate) schema_type: String,
    pub(crate) required: Option<bool>,
    pub(crate) format: String,
    pub(crate) enums: String,
}

impl DocParam {
    fn plain(name: String, place: &'static str, value: String, description: String, refs: Vec<ResponseRef>) -> Self {
        Self {
            name,
            place,
            value,
            description,
            refs,
            schema_type: String::new(),
            required: None,
            format: String::new(),
            enums: String::new(),
        }
    }

    /// Path, query and header rows show the four facts. Form and file rows
    /// do not, even when a row happens to carry them.
    fn from_kv(
        name: String,
        place: &'static str,
        value: String,
        refs: Vec<ResponseRef>,
        kv: &crate::model::KvParam,
        facts: bool,
    ) -> Self {
        Self {
            name,
            place,
            value,
            description: kv.description.clone(),
            refs,
            schema_type: if facts { kv.schema_type.clone() } else { String::new() },
            required: if facts { kv.required } else { None },
            format: if facts { kv.format.clone() } else { String::new() },
            enums: if facts { kv.enum_text() } else { String::new() },
        }
    }
}

fn required_cell(required: Option<bool>) -> &'static str {
    match required {
        Some(true) => "<span class=\"req\">required</span>",
        Some(false) => "<span class=\"opt\">optional</span>",
        None => "",
    }
}

pub(crate) fn collect_doc_params(data: &TreeData, api: &ApiSetting, prefixes: &[String]) -> Vec<DocParam> {
    let req = &api.request;
    let inh = inherited(data, &api.id);
    let auth = inh.auth(&req.auth);
    let auth_signed = masked_auth_signed(auth, req.method != HttpMethod::Grpc);
    let mut rows: Vec<DocParam> = Vec::new();

    for name in path_param_names(&req.uri) {
        let found = req.variables.iter().find(|kv| kv.key.trim() == name);
        let masked_val = found.map(|kv| masked(&name, &kv.value)).unwrap_or_default();
        let rewritten = doc_templates::rewrite_text(data, prefixes, &masked_val);
        rows.push(match found {
            Some(kv) => DocParam::from_kv(name, "path", rewritten.value, rewritten.refs, kv, true),
            None => DocParam::plain(name, "path", rewritten.value, String::new(), rewritten.refs),
        });
    }
    for kv in req.query.iter().filter(|kv| kv.enabled && !kv.key.trim().is_empty()) {
        let rewritten = doc_templates::rewrite_text(data, prefixes, &masked(&kv.key, &kv.value));
        rows.push(DocParam::from_kv(
            kv.key.trim().to_string(),
            "query",
            rewritten.value,
            rewritten.refs,
            kv,
            true,
        ));
    }
    if let Some(crate::auth::Signed::Query { name, value }) = &auth_signed
        && !req.query.iter().any(|kv| kv.enabled && kv.key.trim() == name)
    {
        let rewritten = doc_templates::rewrite_text(data, prefixes, value);
        rows.push(DocParam::plain(
            name.clone(),
            "query",
            rewritten.value,
            String::new(),
            rewritten.refs,
        ));
    }
    for header in &inh.headers {
        if header.enabled && !header.key.trim().is_empty() {
            let rewritten = doc_templates::rewrite_text(data, prefixes, &masked(&header.key, &header.value));
            rows.push(DocParam::from_kv(
                header.key.trim().to_string(),
                "header",
                rewritten.value,
                rewritten.refs,
                header,
                true,
            ));
        }
    }
    for kv in req.headers.iter().filter(|kv| kv.enabled && !kv.key.trim().is_empty()) {
        let rewritten = doc_templates::rewrite_text(data, prefixes, &masked(&kv.key, &kv.value));
        rows.push(DocParam::from_kv(
            kv.key.trim().to_string(),
            "header",
            rewritten.value,
            rewritten.refs,
            kv,
            true,
        ));
    }
    if let Some(crate::auth::Signed::Header { name, value }) = &auth_signed
        && !rows
            .iter()
            .any(|row| row.place == "header" && row.name.eq_ignore_ascii_case(name))
    {
        let rewritten = doc_templates::rewrite_text(data, prefixes, value);
        rows.push(DocParam::plain(
            name.clone(),
            "header",
            rewritten.value,
            String::new(),
            rewritten.refs,
        ));
    }
    if req.method.has_body() && matches!(req.content_type, ContentType::Form | ContentType::Multipart) {
        for kv in form_fields(&req.body)
            .into_iter()
            .filter(|kv| kv.enabled && !kv.key.trim().is_empty())
        {
            let is_file = req.content_type == ContentType::Multipart && crate::send::is_file_value(&kv.value);
            let place = if is_file { "file" } else { "form" };
            let shown = crate::send::page_file(&kv.value)
                .map(|(_, name)| name)
                .unwrap_or(kv.value.as_str());
            let masked_val = masked(&kv.key, shown);
            let (value, refs) = if is_file {
                (masked_val, Vec::new())
            } else {
                let rewritten = doc_templates::rewrite_text(data, prefixes, &masked_val);
                (rewritten.value, rewritten.refs)
            };
            rows.push(DocParam::from_kv(
                kv.key.trim().to_string(),
                place,
                value,
                refs,
                &kv,
                false,
            ));
        }
    }
    rows
}

fn render_params_table(ctx: &HtmlCtx<'_>, api: &ApiSetting, out: &mut String) {
    let rows = collect_doc_params(ctx.data, api, ctx.prefixes);

    if rows.is_empty() {
        return;
    }
    // A column that is empty on every row is left out, so a name and a
    // description do not sit across a run of blank type cells.
    let show_type = rows.iter().any(|row| !row.schema_type.trim().is_empty());
    let show_required = rows.iter().any(|row| row.required.is_some());
    let show_format = rows.iter().any(|row| !row.format.trim().is_empty());
    let show_enum = rows.iter().any(|row| !row.enums.trim().is_empty());
    let show_value = rows.iter().any(|row| !row.value.trim().is_empty());
    let show_desc = rows
        .iter()
        .any(|row| !row.description.trim().is_empty() || !row.refs.is_empty());
    let _ = writeln!(out, "<div class=\"section-title\">Parameters</div>");
    let _ = write!(out, "<table class=\"params\"><thead><tr><th>Name</th><th>In</th>");
    if show_type {
        let _ = write!(out, "<th>Type</th>");
    }
    if show_required {
        let _ = write!(out, "<th>Required</th>");
    }
    if show_format {
        let _ = write!(out, "<th>Format</th>");
    }
    if show_enum {
        let _ = write!(out, "<th>Enum</th>");
    }
    if show_value {
        let _ = write!(out, "<th>Value</th>");
    }
    if show_desc {
        let _ = write!(out, "<th>Description</th>");
    }
    let _ = writeln!(out, "</tr></thead><tbody>");
    for row in &rows {
        let _ = write!(
            out,
            "<tr><td class=\"mono\">{}</td><td class=\"mono dim\">{}</td>",
            escape(&row.name),
            row.place
        );
        if show_type {
            let _ = write!(out, "<td class=\"mono dim\">{}</td>", escape(&row.schema_type));
        }
        if show_required {
            let _ = write!(out, "<td>{}</td>", required_cell(row.required));
        }
        if show_format {
            let _ = write!(out, "<td class=\"mono dim\">{}</td>", escape(&row.format));
        }
        if show_enum {
            let _ = write!(out, "<td class=\"dim\">{}</td>", escape(&row.enums));
        }
        if show_value {
            let _ = write!(out, "<td class=\"mono\">{}</td>", escape(&row.value));
        }
        if show_desc {
            let _ = write!(
                out,
                "<td>{}</td>",
                doc_templates::format_param_description_html(&row.description, &row.refs, ctx.linked_apis)
            );
        }
        let _ = writeln!(out, "</tr>");
    }
    let _ = writeln!(out, "</tbody></table>");
}

pub(crate) fn render_schema_table(title: &str, fields: &[SchemaField], out: &mut String) {
    let fold = fields.len() > SCHEMA_FOLD_AT;
    let _ = writeln!(out, "<div class=\"section-title\">{}</div>", escape(title));
    let _ = writeln!(
        out,
        "<div class=\"schema-wrap{}\">",
        if fold { " collapsed" } else { "" }
    );
    let _ = writeln!(
        out,
        "<table class=\"schema\"><thead><tr><th>Field</th><th>Type</th><th>Description</th></tr></thead><tbody>"
    );
    for (index, field) in fields.iter().enumerate() {
        let depth = field.depth.min(12);
        let extra = if fold && index >= SCHEMA_PREVIEW {
            " class=\"schema-extra\""
        } else {
            ""
        };
        let has_children = fields.get(index + 1).is_some_and(|next| next.depth > field.depth);
        let toggle = if has_children {
            "<button type=\"button\" class=\"fold\" aria-label=\"Collapse\">\u{25be}</button>"
        } else {
            ""
        };
        let req_badge = if field.required {
            "<span class=\"req\">required</span>"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "<tr data-depth=\"{depth}\"{extra}><td class=\"mono\"><span class=\"guide\" style=\"--d:{depth}\"></span>{toggle}{}{req_badge}</td><td class=\"mono\">{}</td><td>{}</td></tr>",
            escape(&field.name),
            escape(&field.kind),
            escape(field.description.trim())
        );
    }
    let _ = writeln!(out, "</tbody></table>");
    if fold {
        let _ = writeln!(
            out,
            "<button type=\"button\" class=\"show-fields\" data-count=\"{}\">Show all {} fields</button>",
            fields.len(),
            fields.len()
        );
    }
    let _ = writeln!(out, "</div>");
}

fn render_code_snippets(
    data: &TreeData,
    api: &ApiSetting,
    variables: &[Variable],
    prefixes: &[String],
    out: &mut String,
) {
    let req = &api.request;
    if req.method == HttpMethod::WebSocket {
        return;
    }
    let (prepared, masked_req) = sample_prepared(data, api, variables, prefixes);
    let targets: &[CodeTarget] = if req.method == HttpMethod::Grpc {
        &[CodeTarget::Curl]
    } else {
        &CODE_TARGETS
    };
    // One visible sample. The other languages stay in JSON and are not five
    // more `<pre>` nodes. They are still `code()`, not a second generator.
    let snippets: Vec<String> = targets
        .iter()
        .map(|target| code(*target, &prepared, &masked_req, true))
        .collect();
    let json = serde_json::to_string(&snippets)
        .unwrap_or_else(|_| "[]".into())
        .replace('<', "\\u003c");
    let shown = snippets.first().map(String::as_str).unwrap_or("");
    let _ = writeln!(
        out,
        "<div class=\"section-title\">Code Examples</div><div class=\"samples\">"
    );
    let _ = writeln!(
        out,
        "<div class=\"code-block\"><button type=\"button\" class=\"copy\" data-copy=\"code\">Copy</button><pre class=\"sample\"><code>{}</code></pre></div>",
        escape(shown)
    );
    let _ = writeln!(
        out,
        "<script type=\"application/json\" class=\"sample-json\">{json}</script></div>"
    );
}

pub(crate) fn sample_prepared(
    data: &TreeData,
    api: &ApiSetting,
    variables: &[Variable],
    prefixes: &[String],
) -> (PreparedRequest, HttpRequest) {
    let req = &api.request;
    // The same address the page shows. One leading variable is `BASE_URL`;
    // two keep `{{name}}`. Path parameters are still filled in.
    let raw_url = replace_path_params(&display_uri(&req.uri, prefixes), |name| {
        req.variables
            .iter()
            .find(|kv| kv.enabled && kv.key.trim() == name)
            .map(|kv| doc_templates::rewrite_text(data, prefixes, &masked(name, &kv.value)).value)
            .filter(|v| !v.is_empty())
    });
    let mut url = doc_templates::rewrite_text(data, prefixes, &raw_url).value;
    if req.method == HttpMethod::Grpc
        && !url.is_empty()
        && !url.contains("://")
        && !url.starts_with("BASE_URL")
        && !url.starts_with("{{")
    {
        url = format!("http://{url}");
    }

    let inh = inherited(data, &api.id);
    let auth = inh.auth(&req.auth);
    let auth_signed = masked_auth_signed(auth, req.method != HttpMethod::Grpc);

    // An empty optional query parameter is not part of a real call. A required
    // one stays, even when its sample value is blank.
    let mut query_pairs: Vec<String> = req
        .query
        .iter()
        .filter(|kv| {
            kv.enabled && !kv.key.trim().is_empty() && (kv.required == Some(true) || !kv.value.trim().is_empty())
        })
        .map(|kv| {
            format!(
                "{}={}",
                crate::send::encode_uri_component(kv.key.trim()),
                doc_templates::encode_query_value(data, prefixes, &masked(&kv.key, &kv.value))
            )
        })
        .collect();
    if let Some(crate::auth::Signed::Query { name, value }) = &auth_signed
        && !req.query.iter().any(|kv| kv.enabled && kv.key.trim() == name)
    {
        query_pairs.push(format!(
            "{}={}",
            crate::send::encode_uri_component(name),
            doc_templates::encode_query_value(data, prefixes, value)
        ));
    }
    if req.sends_graphql_in_query() && !req.body.trim().is_empty() {
        let gql = crate::graphql::GraphQlBody::read(&req.body);
        if !gql.query.trim().is_empty() {
            let masked_gql = crate::graphql::GraphQlBody {
                query: doc_templates::rewrite_text(data, prefixes, &gql.query).value,
                variables: doc_templates::rewrite_text(data, prefixes, &masked_body(&gql.variables)).value,
                operation_name: gql.operation_name,
            };
            if let Ok(params) = masked_gql.query_params() {
                for (key, value) in params {
                    if !req.query.iter().any(|kv| kv.enabled && kv.key.trim() == key) {
                        query_pairs.push(format!(
                            "{}={}",
                            crate::send::encode_uri_component(&key),
                            crate::send::encode_uri_component(&value)
                        ));
                    }
                }
            }
        }
    }
    if req.method != HttpMethod::Grpc && !query_pairs.is_empty() {
        let sep = if url.contains('?') { '&' } else { '?' };
        url.push(sep);
        url.push_str(&query_pairs.join("&"));
    }

    let mut headers: Vec<(String, String)> = Vec::new();
    for v in variables {
        if v.category == VariableCategory::GlobalRequestHeader && v.enabled && !v.name.trim().is_empty() {
            let val = if data.settings.secret_variables.contains(&v.id) {
                crate::mcp::MASK.to_string()
            } else {
                doc_templates::rewrite_text(data, prefixes, &masked(&v.name, &v.value)).value
            };
            headers.push((v.name.trim().to_string(), val));
        }
    }
    for h in &inh.headers {
        if h.enabled && !h.key.trim().is_empty() {
            headers.retain(|(k, _)| !k.eq_ignore_ascii_case(h.key.trim()));
            let val = doc_templates::rewrite_text(data, prefixes, &masked(&h.key, &h.value)).value;
            headers.push((h.key.trim().to_string(), val));
        }
    }
    for h in req.headers.iter().filter(|h| h.enabled && !h.key.trim().is_empty()) {
        headers.retain(|(k, _)| !k.eq_ignore_ascii_case(h.key.trim()));
        let val = doc_templates::rewrite_text(data, prefixes, &masked(&h.key, &h.value)).value;
        headers.push((h.key.trim().to_string(), val));
    }
    if let Some(crate::auth::Signed::Header { name, value }) = auth_signed
        && !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(&name))
    {
        headers.push((name, doc_templates::rewrite_text(data, prefixes, &value).value));
    }

    let (prepared_body, masked_req_body, auto_content_type) = if req.method == HttpMethod::Grpc {
        let grpc = crate::grpc::GrpcBody::read(&req.body);
        let masked_grpc = crate::grpc::GrpcBody {
            service: grpc.service,
            method: grpc.method,
            message: doc_templates::rewrite_text(data, prefixes, &masked_body(&grpc.message)).value,
            ..Default::default()
        };
        (Vec::new(), masked_grpc.to_body(), None)
    } else if !req.method.has_body() || req.sends_graphql_in_query() || crate::send::body_is_blank(req) {
        (Vec::new(), String::new(), None)
    } else {
        match req.content_type {
            ContentType::Form => {
                let raw_fields = form_fields(&req.body);
                let encoded = raw_fields
                    .iter()
                    .filter(|kv| kv.enabled && !kv.key.trim().is_empty())
                    .map(|kv| {
                        format!(
                            "{}={}",
                            crate::send::encode_uri_component(kv.key.trim()),
                            doc_templates::encode_query_value(data, prefixes, &masked(&kv.key, &kv.value))
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("&");
                let masked_fields: Vec<KvParam> = raw_fields
                    .into_iter()
                    .map(|kv| KvParam {
                        value: doc_templates::rewrite_text(data, prefixes, &masked(&kv.key, &kv.value)).value,
                        ..kv
                    })
                    .collect();
                let req_body = serde_json::to_string(&masked_fields).unwrap_or_default();
                (
                    encoded.into_bytes(),
                    req_body,
                    Some(req.content_type.as_str().to_string()),
                )
            }
            ContentType::Multipart => {
                let masked_fields: Vec<KvParam> = form_fields(&req.body)
                    .into_iter()
                    .map(|kv| {
                        let is_file = crate::send::is_file_value(&kv.value);
                        let masked_val = masked(&kv.key, &kv.value);
                        let value = if is_file {
                            masked_val
                        } else {
                            doc_templates::rewrite_text(data, prefixes, &masked_val).value
                        };
                        KvParam { value, ..kv }
                    })
                    .collect();
                let req_body = serde_json::to_string(&masked_fields).unwrap_or_default();
                (Vec::new(), req_body, None)
            }
            ContentType::Binary => {
                let shown = crate::send::binary_file_name(&req.body)
                    .map(|name| format!("file://{name}"))
                    .unwrap_or_default();
                (
                    Vec::new(),
                    shown,
                    Some(crate::send::guessed_binary_content_type(&req.body)),
                )
            }
            ContentType::GraphQl => {
                let gql = crate::graphql::GraphQlBody::read(&req.body);
                let masked_gql = crate::graphql::GraphQlBody {
                    query: doc_templates::rewrite_text(data, prefixes, &gql.query).value,
                    variables: doc_templates::rewrite_text(data, prefixes, &masked_body(&gql.variables)).value,
                    operation_name: gql.operation_name,
                };
                let payload = masked_gql
                    .payload()
                    .map(|v| v.to_string())
                    .unwrap_or_else(|_| masked_gql.to_body());
                (
                    payload.into_bytes(),
                    masked_gql.to_body(),
                    Some("application/json".to_string()),
                )
            }
            _ => {
                let masked_str = doc_templates::rewrite_text(data, prefixes, &masked_body(&req.body)).value;
                (
                    masked_str.clone().into_bytes(),
                    masked_str,
                    Some(req.content_type.as_str().to_string()),
                )
            }
        }
    };

    if let Some(ct) = auto_content_type
        && !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
    {
        headers.push(("Content-Type".into(), ct));
    }

    let masked_req = HttpRequest {
        body: masked_req_body,
        headers: req
            .headers
            .iter()
            .map(|kv| KvParam {
                value: doc_templates::rewrite_text(data, prefixes, &masked(&kv.key, &kv.value)).value,
                ..kv.clone()
            })
            .collect(),
        ..req.clone()
    };
    let prepared = PreparedRequest {
        method: req.method,
        url,
        headers,
        body: prepared_body,
        ..Default::default()
    };
    (prepared, masked_req)
}

/// DELETE red, POST green, PUT amber, PATCH indigo, gRPC magenta, WebSocket
/// cyan, and the rest the info cyan.
fn method_badge_class(method: HttpMethod) -> &'static str {
    match method {
        HttpMethod::Delete => "method-delete",
        HttpMethod::Post => "method-post",
        HttpMethod::Put => "method-put",
        HttpMethod::Patch => "method-patch",
        HttpMethod::Grpc => "method-grpc",
        HttpMethod::WebSocket => "method-ws",
        _ => "method-get",
    }
}

pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assertions::Assertion;
    use crate::model::{Example, ProjectSettings};

    #[test]
    fn renders_project_tree_schemas_examples_and_masks_secrets() {
        let collection = Collection {
            id: "01JPROJECT".into(),
            name: "Payments <API>".into(),
            description: "Order & checkout service".into(),
            ..Default::default()
        };
        let secret_var_id: crate::VariableId = "01JSECRET".into();
        let data = TreeData {
            folders: vec![],
            apis: vec![ApiSetting {
                id: "01JAPI1".into(),
                name: "Get Order".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "{{HOST}}/orders/:order_id".into(),
                    description: "Fetches a single order.".into(),
                    variables: vec![KvParam {
                        key: "order_id".into(),
                        value: "ord_123".into(),
                        description: "The order identifier".into(),
                        enabled: true,
                        ..Default::default()
                    }],
                    headers: vec![KvParam {
                        key: "Authorization".into(),
                        value: "Bearer super-secret-jwt".into(),
                        description: "Auth header".into(),
                        enabled: true,
                        ..Default::default()
                    }],
                    assertions: vec![Assertion {
                        subject: Subject::Schema,
                        expected: r#"{"type":"object","required":["id"],"properties":{"id":{"type":"string","description":"Order ID"}}}"#.into(),
                        ..Default::default()
                    }],
                    examples: vec![Example {
                        name: "Found".into(),
                        status: 200,
                        headers: vec![],
                        body: r#"{"id":"ord_123"}"#.into(),
                    }],
                    ..Default::default()
                },
                ..Default::default()
            }],
            top_order: vec!["01JAPI1".into()],
            settings: ProjectSettings {
                secret_variables: vec![secret_var_id.clone()],
                ..Default::default()
            },
        };
        let variables = vec![
            Variable {
                id: "01JHOST".into(),
                collection: "01JPROJECT".into(),
                name: "HOST".into(),
                value: "https://api.payments.test".into(),
                category: VariableCategory::Environment,
                enabled: true,
                environment: None,
                created_at: Default::default(),
                updated_at: Default::default(),
            },
            Variable {
                id: secret_var_id,
                collection: "01JPROJECT".into(),
                name: "MERCHANT_KEY".into(),
                value: "live_key_999".into(),
                category: VariableCategory::Environment,
                enabled: true,
                environment: None,
                created_at: Default::default(),
                updated_at: Default::default(),
            },
        ];

        let html = render(&collection, &data, &[], &variables);
        assert!(html.contains("Payments &lt;API&gt;"));
        assert!(html.contains("Get Order"));
        assert!(html.contains("class=\"method method-get\""));
        assert!(html.contains("text-wrap: pretty"));
        assert!(html.contains("content-visibility: auto"));
        assert!(html.contains("../../fonts/IBMPlexSans.ttf"));
        assert!(html.contains("../../fonts/JetBrainsMono-Bold.ttf"));
        assert!(!html.contains("badge-get"));
        assert!(html.contains("order_id"));
        assert!(html.contains("The order identifier"));
        assert!(html.contains("Order ID"));
        let title_at = html.find(">Get Order</h4>").expect("title");
        let uri_at = html.find("uri-path\">/orders/:order_id").expect("address");
        assert!(title_at < uri_at, "the name is the heading and the address follows it");
        assert!(html.contains(">BASE_URL</span>"));
        assert!(html.contains("BASE_URL/orders/ord_123"));
        assert!(html.contains("id=\"doc-env\""));
        assert!(html.contains(">Base URL<"));
        assert!(html.contains(">Shared<"));
        assert!(html.contains("https://api.payments.test"));
        assert!(!html.contains("{{HOST}}") && !html.contains(">HOST<"), "{html}");
        assert!(!html.contains("https://api.payments.test/orders"));
        assert!(!html.contains("super-secret-jwt"), "auth header value is masked");
        assert!(!html.contains("live_key_999"), "secret variable value is masked");
        assert!(
            !html.contains("MERCHANT_KEY"),
            "a variable that is not a path prefix is not listed"
        );
    }

    #[test]
    fn renders_form_grpc_graphql_and_auth_without_leaking_secrets_or_internal_json() {
        let collection = Collection {
            id: "01JPROJECT".into(),
            name: "Multi".into(),
            ..Default::default()
        };
        let form_body = serde_json::to_string(&vec![
            KvParam {
                key: "username".into(),
                value: "alice".into(),
                enabled: true,
                description: "User handle".into(),
                ..Default::default()
            },
            KvParam {
                key: "password".into(),
                value: "s3cr3t!".into(),
                enabled: true,
                description: "Secret password".into(),
                ..Default::default()
            },
        ])
        .expect("form json");
        let grpc_body = crate::grpc::GrpcBody {
            service: "shop.Store".into(),
            method: "Buy".into(),
            message: r#"{"sku":"A-1","apiKey":"secret-grpc-key"}"#.into(),
            descriptors: "AAAA_BASE64_DESCRIPTOR_BLOB".into(),
            ..Default::default()
        }
        .to_body();
        let gql_body = crate::graphql::GraphQlBody {
            query: "query GetUser($id: ID!) { user(id: $id) { name } }".into(),
            variables: r#"{"id":"42","token":"gql-secret-token"}"#.into(),
            operation_name: "GetUser".into(),
        }
        .to_body();
        let data = TreeData {
            folders: vec![],
            apis: vec![
                ApiSetting {
                    id: "01JFORM".into(),
                    name: "Login Form".into(),
                    request: HttpRequest {
                        method: HttpMethod::Post,
                        uri: "https://api.example.com/login".into(),
                        content_type: ContentType::Form,
                        query: vec![KvParam {
                            key: "redirect uri".into(),
                            value: "a&b=c".into(),
                            enabled: true,
                            ..Default::default()
                        }],
                        body: form_body,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ApiSetting {
                    id: "01JGRPC".into(),
                    name: "Buy Item".into(),
                    request: HttpRequest {
                        method: HttpMethod::Grpc,
                        uri: "grpc.example.com:50051".into(),
                        body: grpc_body,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ApiSetting {
                    id: "01JGQL".into(),
                    name: "User Query".into(),
                    request: HttpRequest {
                        method: HttpMethod::Post,
                        uri: "https://api.example.com/graphql".into(),
                        content_type: ContentType::GraphQl,
                        body: gql_body,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            top_order: vec!["01JFORM".into(), "01JGRPC".into(), "01JGQL".into()],
            settings: ProjectSettings {
                auth: crate::auth::Auth::Bearer {
                    token: "proj-bearer-secret".into(),
                },
                ..Default::default()
            },
        };
        let html = render(&collection, &data, &[], &[]);
        assert!(html.contains("username=alice&amp;password=***"));
        assert!(!html.contains("s3cr3t!"));
        assert!(html.contains("redirect%20uri=a%26b%3Dc"));
        assert!(html.contains("shop.Store/Buy"));
        assert!(!html.contains("AAAA_BASE64_DESCRIPTOR_BLOB"));
        assert!(!html.contains("secret-grpc-key"));
        assert!(html.contains("GraphQL Query"));
        assert!(html.contains("GraphQL Variables"));
        assert!(!html.contains("gql-secret-token"));
        assert!(!html.contains("proj-bearer-secret"));
        assert!(html.contains("Bearer ***"));
    }

    #[test]
    fn parameter_tables_show_type_required_format_and_enum() {
        let collection = Collection {
            id: "01JPROJECT".into(),
            name: "Shop".into(),
            ..Default::default()
        };
        let data = TreeData {
            folders: vec![],
            apis: vec![ApiSetting {
                id: "01JAPI".into(),
                name: "List".into(),
                request: HttpRequest {
                    method: HttpMethod::Post,
                    uri: "/pets/{id}".into(),
                    variables: vec![
                        KvParam {
                            key: "id".into(),
                            enabled: true,
                            ..Default::default()
                        }
                        .with_param_schema("string", Some(true), "uuid", Vec::<String>::new()),
                    ],
                    query: vec![
                        KvParam {
                            key: "tags".into(),
                            value: "a".into(),
                            enabled: true,
                            ..Default::default()
                        }
                        .with_param_schema(
                            "array<string>",
                            Some(false),
                            "date-time",
                            ["open", "shut"],
                        ),
                        KvParam {
                            key: "note".into(),
                            value: "x".into(),
                            enabled: true,
                            ..Default::default()
                        },
                    ],
                    content_type: ContentType::Form,
                    body: serde_json::to_string(&[KvParam {
                        key: "file".into(),
                        value: "a".into(),
                        enabled: true,
                        ..Default::default()
                    }
                    .with_param_schema("string", Some(true), "binary", ["no"])])
                    .expect("form"),
                    ..Default::default()
                },
                ..Default::default()
            }],
            top_order: vec!["01JAPI".into()],
            ..Default::default()
        };
        let html = render(&collection, &data, &[], &[]);
        assert!(html.contains("<th>Type</th><th>Required</th><th>Format</th><th>Enum</th>"));
        assert!(html.contains("array&lt;string&gt;"));
        assert!(html.contains(">optional<"));
        assert!(html.contains("date-time"));
        assert!(html.contains("open | shut"));
        assert!(html.contains(">required<"));
        assert!(html.contains("uuid"));
        assert!(html.contains(">file<"));
        assert!(!html.contains("binary"), "a form row does not show parameter schema");
    }

    #[test]
    fn parameter_table_omits_a_column_that_is_empty() {
        let collection = Collection {
            id: "01JPROJECT".into(),
            name: "Shop".into(),
            ..Default::default()
        };
        let data = TreeData {
            folders: vec![],
            apis: vec![ApiSetting {
                id: "01JAPI".into(),
                name: "Token".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "/session".into(),
                    query: vec![KvParam {
                        key: "token".into(),
                        description: "Setup token".into(),
                        enabled: true,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            }],
            top_order: vec!["01JAPI".into()],
            ..Default::default()
        };
        let html = render(&collection, &data, &[], &[]);
        assert!(html.contains("<th>Name</th><th>In</th><th>Description</th>"));
        assert!(!html.contains("<th>Type</th>"));
        assert!(!html.contains("<th>Required</th>"));
        assert!(!html.contains("<th>Format</th>"));
        assert!(!html.contains("<th>Enum</th>"));
        assert!(!html.contains("<th>Value</th>"));
        assert!(html.contains("Setup token"));
    }

    #[test]
    fn two_leading_variables_keep_their_names() {
        let collection = Collection {
            id: "01JPROJECT".into(),
            name: "Shop".into(),
            ..Default::default()
        };
        let data = TreeData {
            folders: vec![],
            apis: vec![
                ApiSetting {
                    id: "01JAPI1".into(),
                    name: "One".into(),
                    request: HttpRequest {
                        method: HttpMethod::Get,
                        uri: "{{HOST}}/a".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ApiSetting {
                    id: "01JAPI2".into(),
                    name: "Two".into(),
                    request: HttpRequest {
                        method: HttpMethod::Get,
                        uri: "{{OTHER}}/b".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            top_order: vec!["01JAPI1".into(), "01JAPI2".into()],
            ..Default::default()
        };
        let variables = vec![
            Variable {
                id: "01JHOST".into(),
                collection: "01JPROJECT".into(),
                name: "HOST".into(),
                value: "https://one.test".into(),
                category: VariableCategory::Environment,
                enabled: true,
                environment: None,
                created_at: Default::default(),
                updated_at: Default::default(),
            },
            Variable {
                id: "01JOTHER".into(),
                collection: "01JPROJECT".into(),
                name: "OTHER".into(),
                value: "https://two.test".into(),
                category: VariableCategory::Environment,
                enabled: true,
                environment: None,
                created_at: Default::default(),
                updated_at: Default::default(),
            },
        ];
        let html = render(&collection, &data, &[], &variables);
        assert!(html.contains("{{HOST}}/a"));
        assert!(html.contains("{{OTHER}}/b"));
        assert!(html.contains("In paths: <code>{{HOST}}</code>"));
        assert!(html.contains("In paths: <code>{{OTHER}}</code>"));
        assert!(html.contains("https://one.test"));
        assert!(html.contains("https://two.test"));
        // The page script always names the placeholder. The addresses themselves
        // keep both variables and do not grow a switcher.
        assert!(!html.contains(">BASE_URL</span>"));
        assert!(!html.contains("class=\"uri-prefix\""));
        assert!(!html.contains("id=\"doc-env\""), "two prefixes are not one switcher");
    }

    #[test]
    fn a_multiline_name_is_one_title_and_search_has_no_newline() {
        let collection = Collection {
            id: "01JPROJECT".into(),
            name: "Shop".into(),
            ..Default::default()
        };
        let data = TreeData {
            folders: vec![],
            apis: vec![ApiSetting {
                id: "01JAPI".into(),
                name: "期权预约开户\n未登录时先取营业厅".into(),
                request: HttpRequest {
                    method: HttpMethod::Post,
                    uri: "/open".into(),
                    description: "已有说明".into(),
                    ..Default::default()
                },
                ..Default::default()
            }],
            top_order: vec!["01JAPI".into()],
            ..Default::default()
        };
        let html = render(&collection, &data, &[], &[]);
        assert!(html.contains(">期权预约开户</h4>"));
        assert!(html.contains("未登录时先取营业厅"));
        assert!(html.contains("已有说明"));
        let search = html.find("data-search=\"").expect("search");
        let end = html[search..].find('>').expect("end");
        assert!(!html[search..search + end].contains('\n'));
    }

    #[test]
    fn an_empty_optional_query_is_left_out_of_the_sample() {
        let collection = Collection {
            id: "01JPROJECT".into(),
            name: "Shop".into(),
            ..Default::default()
        };
        let data = TreeData {
            folders: vec![],
            apis: vec![ApiSetting {
                id: "01JAPI".into(),
                name: "List".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "/banks".into(),
                    query: vec![
                        KvParam {
                            key: "limit".into(),
                            value: String::new(),
                            enabled: true,
                            required: Some(false),
                            ..Default::default()
                        },
                        KvParam {
                            key: "offset".into(),
                            value: String::new(),
                            enabled: true,
                            required: Some(true),
                            ..Default::default()
                        },
                        KvParam {
                            key: "keyword".into(),
                            value: "fund".into(),
                            enabled: true,
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
                ..Default::default()
            }],
            top_order: vec!["01JAPI".into()],
            ..Default::default()
        };
        let html = render(&collection, &data, &[], &[]);
        assert!(html.contains("offset="));
        assert!(html.contains("keyword=fund"));
        assert!(!html.contains("limit="));
        assert!(html.contains(">limit<"), "the parameter table still lists it");
    }

    #[test]
    fn a_long_schema_starts_folded_and_a_folder_wraps_its_apis() {
        let mut properties = String::from("{\"type\":\"object\",\"properties\":{");
        for index in 0..30 {
            if index > 0 {
                properties.push(',');
            }
            properties.push_str(&format!("\"field{index}\":{{\"type\":\"string\"}}"));
        }
        properties.push_str("}}");
        let collection = Collection {
            id: "01JPROJECT".into(),
            name: "Shop".into(),
            ..Default::default()
        };
        let data = TreeData {
            folders: vec![crate::model::Folder {
                id: "01JFOLDER".into(),
                name: "accounts".into(),
                ..Default::default()
            }],
            apis: vec![ApiSetting {
                id: "01JAPI".into(),
                name: "List".into(),
                request: HttpRequest {
                    method: HttpMethod::Put,
                    uri: "/accounts".into(),
                    request_schema: Some(properties),
                    ..Default::default()
                },
                ..Default::default()
            }],
            top_order: vec!["01JFOLDER".into()],
            ..Default::default()
        };
        // The folder's children live on the tree built from top_order only when
        // the folder records them. Tree::build reads folder children.
        let mut data = data;
        data.folders[0].children = vec!["01JAPI".into()];
        let html = render(&collection, &data, &[], &[]);
        assert!(html.contains("<details class=\"nav-group\" open>"));
        assert!(html.contains("class=\"folder-section\""));
        assert!(html.contains("class=\"nav-count\">1"));
        assert!(html.contains("method-put"));
        assert!(html.contains("schema-extra"));
        assert!(html.contains("Show all 30 fields"));
        assert!(!html.contains("&nbsp;&nbsp;"));
        assert!(html.contains("@media (max-width: 860px)"));
        assert!(html.contains("id=\"nav-toggle\""));
        assert!(html.contains("font-family: system-ui, -apple-system, BlinkMacSystemFont"));
        assert!(html.contains(".search:focus-visible"));
        assert!(html.contains(".nav-item:active"));
        assert!(html.contains(".sidebar #doc-nav, .sidebar.nav-open #doc-nav"));
        assert!(html.contains("sidebar.contains(event.target)"));
    }

    #[test]
    fn render_folder_scopes_output_to_the_chosen_folder() {
        let collection = Collection {
            id: "01JPROJECT".into(),
            name: "Shop".into(),
            ..Default::default()
        };
        let folder_id: crate::ItemId = "01JFOLDER".into();
        let data = TreeData {
            folders: vec![crate::model::Folder {
                id: folder_id.clone(),
                name: "Orders".into(),
                children: vec!["01JAPI_IN".into()],
                ..Default::default()
            }],
            apis: vec![
                ApiSetting {
                    id: "01JAPI_IN".into(),
                    name: "List Orders".into(),
                    request: HttpRequest {
                        method: HttpMethod::Get,
                        uri: "/orders".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ApiSetting {
                    id: "01JAPI_OUT".into(),
                    name: "Health Check".into(),
                    request: HttpRequest {
                        method: HttpMethod::Get,
                        uri: "/health".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            top_order: vec![folder_id.clone(), "01JAPI_OUT".into()],
            ..Default::default()
        };
        let html = render_folder(&collection, &data, &folder_id, &[], &[]);
        assert!(html.contains("<title>Orders — CyberAPI Docs</title>"));
        assert!(html.contains("List Orders"));
        assert!(!html.contains("Health Check"));
        assert!(html.contains("id=\"doc-count\">1 APIs<"));
    }

    #[test]
    fn embeds_llm_markdown_copy_controls_and_plain_http_clipboard_fallback() {
        let collection = Collection {
            id: "01JPROJECT".into(),
            name: "Orders".into(),
            description: "Order service <beta>".into(),
            ..Default::default()
        };
        let secret_id: crate::VariableId = "01SEC".into();
        let data = TreeData {
            folders: vec![crate::model::Folder {
                id: "01FOLD".into(),
                name: "V1".into(),
                children: vec!["01API".into()],
                ..Default::default()
            }],
            apis: vec![ApiSetting {
                id: "01API".into(),
                name: "Create Order".into(),
                request: HttpRequest {
                    method: HttpMethod::Post,
                    uri: "{{HOST}}/orders".into(),
                    auth: crate::auth::Auth::Bearer {
                        token: "top-secret-bearer".into(),
                    },
                    ..Default::default()
                },
                ..Default::default()
            }],
            top_order: vec!["01FOLD".into()],
            settings: crate::model::ProjectSettings {
                secret_variables: vec![secret_id.clone()],
                ..Default::default()
            },
        };
        let vars = vec![Variable {
            id: secret_id,
            collection: "01JPROJECT".into(),
            name: "HOST".into(),
            value: "https://internal-secret.example.com".into(),
            enabled: true,
            category: VariableCategory::Environment,
            environment: None,
            created_at: Default::default(),
            updated_at: Default::default(),
        }];

        let html = render(&collection, &data, &[], &vars);
        assert!(html.contains("data-copy=\"page-markdown\""));
        assert!(html.contains("data-copy=\"folder-markdown\""));
        assert!(html.contains("data-copy=\"markdown\""));
        assert!(html.contains("execCommand('copy')"));
        assert!(html.contains("<script type=\"application/json\" id=\"doc-md-meta\">"));

        let meta_start = html
            .find("<script type=\"application/json\" id=\"doc-md-meta\">")
            .expect("meta script");
        let meta_after = &html[meta_start + "<script type=\"application/json\" id=\"doc-md-meta\">".len()..];
        let meta_end = meta_after.find("</script>").expect("meta close");
        let raw_meta = &meta_after[..meta_end];
        assert!(!raw_meta.contains('<'), "raw `<` must be escaped in JSON: {raw_meta}");
        let meta: serde_json::Value = serde_json::from_str(raw_meta).expect("valid meta JSON");
        assert_eq!(meta["title"], "Orders");
        assert_eq!(meta["description"], "Order service <beta>");
        let env_md = meta["envMarkdown"].as_str().expect("envMarkdown");
        assert!(env_md.contains("| Shared | `***` |"));
        assert!(!env_md.contains("internal-secret.example.com"));

        let card_marker = "<script type=\"application/json\" class=\"md-json\">";
        let card_start = html.find(card_marker).expect("md-json script");
        let card_after = &html[card_start + card_marker.len()..];
        let card_end = card_after.find("</script>").expect("md-json close");
        let raw_card = &card_after[..card_end];
        assert!(!raw_card.contains('<'));
        let card_md: String = serde_json::from_str(raw_card).expect("valid card md JSON");
        assert!(card_md.starts_with("### Create Order\n"));
        assert!(card_md.contains("`POST` `BASE_URL/orders` · **Auth**: Bearer"));
        assert!(!card_md.contains("top-secret-bearer"));
    }

    #[test]
    fn html_docs_never_expose_oauth_client_private_key() {
        use crate::auth::Auth;
        use crate::jwt_bearer::JwtAlgorithm;
        use crate::oauth::{ClientAuth, Grant, OAuth2};

        let collection = Collection {
            id: "01JPROJECT".into(),
            name: "DeviceDocs".into(),
            ..Default::default()
        };
        let api = ApiSetting {
            id: "01API".into(),
            collection: "01JPROJECT".into(),
            name: "Token Call".into(),
            request: HttpRequest {
                method: HttpMethod::Post,
                uri: "https://api.example.com/data".into(),
                auth: Auth::from(OAuth2 {
                    grant: Grant::DeviceCode,
                    device_authorization_url: "https://id.test/device/code".into(),
                    token_url: "https://id.test/token".into(),
                    client_id: "dev".into(),
                    client_auth: ClientAuth::PrivateKeyJwt,
                    client_assertion_alg: JwtAlgorithm::RS256,
                    client_private_key: "-----BEGIN PRIVATE KEY-----\nTOP-SECRET-PEM\n-----END PRIVATE KEY-----".into(),
                    client_key_id: "kid-doc".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        let data = TreeData {
            apis: vec![api],
            top_order: vec!["01API".into()],
            ..Default::default()
        };
        let html = render(&collection, &data, &[], &[]);
        assert!(!html.contains("TOP-SECRET-PEM"));
        assert!(html.contains("OAuth 2.0"));
        assert!(html.contains("Authorization: Bearer ***"));
    }

    #[test]
    fn html_docs_rewrite_response_refs_with_intra_page_links_and_safe_escaping() {
        use crate::auth::Auth;
        use crate::model::Folder;

        let login_id = "01GB9ATMT8KGVZ5CZTZN2GQ9VW";
        let collection = Collection {
            id: "01PROJ".into(),
            name: "Broker".into(),
            ..Default::default()
        };
        let data = TreeData {
            top_order: vec!["01FOLD_AUTH".into(), "01FOLD_TRADE".into()],
            folders: vec![
                Folder {
                    id: "01FOLD_AUTH".into(),
                    name: "Auth".into(),
                    children: vec![login_id.into()],
                    ..Default::default()
                },
                Folder {
                    id: "01FOLD_TRADE".into(),
                    name: "Trade".into(),
                    children: vec!["01ORDER".into()],
                    ..Default::default()
                },
            ],
            apis: vec![
                ApiSetting {
                    id: login_id.into(),
                    collection: "01PROJ".into(),
                    name: "用户登录 <v2>".into(),
                    request: HttpRequest {
                        method: HttpMethod::Post,
                        uri: "{{HOST}}/auth/login".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ApiSetting {
                    id: "01ORDER".into(),
                    collection: "01PROJ".into(),
                    name: "Place Order".into(),
                    request: HttpRequest {
                        method: HttpMethod::Post,
                        uri: "{{HOST}}/orders".into(),
                        content_type: ContentType::Json,
                        auth: Auth::Bearer {
                            token: "{{g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, token)}}".into(),
                        },
                        query: vec![KvParam {
                            key: "clientID".into(),
                            value: "{{g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, integrateAccounts.0.clientID)}}".into(),
                            enabled: true,
                            ..Default::default()
                        }],
                        body: r#"{"account":"{{g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, integrateAccounts.0.fundAccount)}}"}"#
                            .into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        // Project-level HTML: target API is on the same page -> clickable `#api-...` link.
        let project_html = render(&collection, &data, &[], &[]);
        assert!(project_html.contains("class=\"ref-link\" href=\"#api-01GB9ATMT8KGVZ5CZTZN2GQ9VW\""));
        assert!(project_html.contains("用户登录 &lt;v2&gt;"));
        assert!(!project_html.contains("用户登录 <v2>"));
        assert!(project_html.contains("<td class=\"mono\">&lt;clientID&gt;</td>"));
        assert!(project_html.contains("<ul class=\"ref-notes\">"));
        assert!(project_html.contains("clientID=&lt;clientID&gt;"));
        assert!(project_html.contains("Bearer &lt;token&gt;"));

        // Folder-only HTML (Trade folder only): login API is NOT on this page -> plain <strong>, no broken link.
        let folder_html = render_folder(&collection, &data, &"01FOLD_TRADE".into(), &[], &[]);
        assert!(!folder_html.contains("href=\"#api-01GB9ATMT8KGVZ5CZTZN2GQ9VW\""));
        assert!(folder_html.contains("<strong>用户登录 &lt;v2&gt;</strong>"));
        assert!(!folder_html.contains(login_id));
    }

    #[test]
    fn status_badges_deprecated_strikethrough_and_tags_render() {
        let collection = Collection {
            id: "01PROJ".into(),
            name: "Lifecycle Docs".into(),
            ..Default::default()
        };
        let data = TreeData {
            top_order: vec!["a1".into(), "a2".into()],
            apis: vec![
                ApiSetting {
                    id: "a1".into(),
                    collection: "01PROJ".into(),
                    name: "Legacy Auth".into(),
                    request: HttpRequest {
                        method: HttpMethod::Post,
                        uri: "/v1/login".into(),
                        status: ApiStatus::Deprecated,
                        tags: vec!["auth".into(), "v1".into()],
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ApiSetting {
                    id: "a2".into(),
                    collection: "01PROJ".into(),
                    name: "New Session".into(),
                    request: HttpRequest {
                        method: HttpMethod::Get,
                        uri: "/v2/session".into(),
                        status: ApiStatus::Developing,
                        tags: vec!["v2".into()],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let html = render(&collection, &data, &[], &[]);
        assert!(html.contains("nav-item deprecated"), "{html}");
        assert!(html.contains("status-badge status-deprecated"), "{html}");
        assert!(html.contains("status-badge status-developing"), "{html}");
        assert!(html.contains("<span class=\"tag-chip\">#auth</span>"), "{html}");
        assert!(html.contains("@deprecated"), "{html}");
        assert!(html.contains("#auth"), "{html}");
    }

    #[test]
    fn shared_schemas_render_inline_fields_and_data_models_section_in_html() {
        let collection = Collection {
            id: "01PROJ".into(),
            name: "Models Docs".into(),
            ..Default::default()
        };
        let mut settings = crate::model::ProjectSettings::default();
        settings.schemas.insert(
            "User".into(),
            crate::schemas::SharedSchema {
                description: "Account model".into(),
                schema: r#"{"type":"object","required":["email"],"properties":{"email":{"type":"string","format":"email","description":"Login address"}}}"#.into(),
            },
        );
        let data = TreeData {
            top_order: vec!["a1".into()],
            settings,
            apis: vec![ApiSetting {
                id: "a1".into(),
                collection: "01PROJ".into(),
                name: "Create User".into(),
                request: HttpRequest {
                    method: HttpMethod::Post,
                    uri: "/users".into(),
                    request_schema: Some(r##"{"$ref":"#/components/schemas/User"}"##.into()),
                    assertions: vec![crate::assertions::Assertion {
                        enabled: true,
                        subject: Subject::Schema,
                        expected: r##"{"$ref":"#/components/schemas/User"}"##.into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        let html = render(&collection, &data, &[], &[]);
        assert!(html.contains("id=\"data-models\""), "{html}");
        assert!(html.contains("id=\"model-user\""), "{html}");
        assert!(html.contains("Data Models"), "{html}");
        assert!(html.contains("Login address"), "{html}");
    }
}
