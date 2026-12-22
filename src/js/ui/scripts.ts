/**
 * Scripts tab - browse the inventory's Scripts folder, read a script's source,
 * edit it with LSL highlighting and completion, and save (which the sim
 * compiles). The protocol work all lives in the Rust core; this renders.
 */
const BeeScripts = (function () {
  'use strict';

  const t = BeeI18n.t;

  const SOURCE_TIMEOUT_MS = 30000;

  let rows = [];
  let loaded = false;
  let loading = false;
  let loadError = null; // what the last list fetch rejected with, until the next fetch
  // The grid's LSL language data (functions/events/constants/types/controls).
  let lang = null;
  let langSets = null;
  let langLoading = false;
  // { itemId, assetId, creatorId, lastOwnerId, name, savedText, dirty, lua,
  // runtime }: the last two are what the inventory says of the script - its
  // language, and the machine it last ran on (see syncTarget).
  let current = null;
  let saving = false;
  let openSeq = 0;
  const sourceWaiters = new Map(); // itemId -> { resolve, reject, timer }
  let createWaiter = null; // { resolve, reject, timer } for the pending New Script

  function sortRows() {
    rows.sort(function (a, b) {
      return String(a.name || '').localeCompare(String(b.name || ''), undefined, { sensitivity: 'base' });
    });
  }

  function el<T extends HTMLElement = HTMLElement>(id: string): T | null {
    return document.getElementById(id) as T | null;
  }

  function isPhone() {
    return window.matchMedia('(max-width: 640px)').matches;
  }

  // --- list ---

  function renderList() {
    const list = el('scripts-items');
    const status = el('scripts-status');
    if (!list) return;
    const filter = el<HTMLInputElement>('scripts-filter');
    const q = filter ? filter.value.trim().toLowerCase() : '';
    const shown = rows.filter(function (r) {
      return !q || String(r.name || '').toLowerCase().indexOf(q) !== -1;
    });
    list.innerHTML = '';
    shown.forEach(function (r) {
      const li = document.createElement('li');
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'scripts-list__item' +
        (current && current.itemId === r.itemId ? ' scripts-list__item--open' : '');
      btn.dataset.itemId = r.itemId;
      // Right-click / long-press: the shared context menu offers this copy.
      btn.dataset.copy = r.itemId;
      btn.dataset.copyLabel = t('scripts.copyItemUuid');
      btn.textContent = r.name || t('scripts.unnamed');
      btn.title = btn.textContent;
      li.appendChild(btn);
      list.appendChild(li);
    });

    let text = '';
    if (loading) text = t('scripts.loading');
    else if (loadError) text = BeeUtils.errText(loadError) || t('scripts.loadFailed');
    else if (loaded && !rows.length) text = t('scripts.none');
    else if (loaded && !shown.length) text = t('scripts.noMatch');
    else if (!loaded && !BeeState.gridOnline()) text = t('scripts.logInToSee');
    if (status) {
      status.textContent = text;
      status.hidden = !text;
    }
  }

  async function load(force?: boolean) {
    if (loading || (loaded && !force)) return;
    if (!BeeState.gridOnline()) return;
    loading = true;
    loadError = null;
    renderList();
    try {
      const fetched = await BeeTransport.listScripts();
      rows = fetched || [];
      loaded = true;
    } catch (err) {
      // Kept as it came: the list renders its words in whatever language is
      // current, so a switch repaints the failure too.
      loadError = err || new Error('');
    } finally {
      loading = false;
      renderList();
    }
  }

  // --- language data ---

  async function loadLanguage() {
    if (lang || langLoading || !BeeState.gridOnline()) return;
    langLoading = true;
    try {
      const data = await BeeTransport.lslLanguage();
      if (data && data.ok) {
        lang = data;
        langSets = {
          types: new Set(data.types || []),
          controls: new Set(data.controls || []),
          functions: new Map((data.functions || []).map(function (f) { return [f.name, f]; })),
          events: new Map((data.events || []).map(function (e) { return [e.name, e]; })),
          constants: new Map((data.constants || []).map(function (c) { return [c.name, c]; }))
        };
        if (current) refreshHighlight();
      }
    } catch (_e) {
      // Highlighting degrades to comments/strings/numbers only.
    } finally {
      langLoading = false;
    }
  }

  // --- editor: highlighting ---

  const TOKEN_RE = /(\/\/[^\n]*)|(\/\*[\s\S]*?(?:\*\/|$))|("(?:[^"\\\n]|\\.)*(?:"|$))|(\b(?:0x[0-9a-fA-F]+|\d+\.?\d*(?:[eE][-+]?\d+)?|\.\d+)\b)|([A-Za-z_][A-Za-z0-9_]*)/g;

  function wordClass(word) {
    if (!langSets) return '';
    if (langSets.types.has(word)) return 'lsl-typ';
    if (langSets.controls.has(word) || word === 'state_entry') return 'lsl-kw';
    if (langSets.functions.has(word)) return 'lsl-fn';
    if (langSets.events.has(word)) return 'lsl-ev';
    if (langSets.constants.has(word)) return 'lsl-const';
    return '';
  }

  function highlightCore(text) {
    let out = '';
    let last = 0;
    TOKEN_RE.lastIndex = 0;
    let m;
    while ((m = TOKEN_RE.exec(text)) !== null) {
      out += BeeUtils.escapeHtml(text.slice(last, m.index));
      const tok = m[0];
      let cls = '';
      if (m[1] || m[2]) cls = 'lsl-cmt';
      else if (m[3]) cls = 'lsl-str';
      else if (m[4]) cls = 'lsl-num';
      else if (m[5]) cls = wordClass(tok);
      out += cls
        ? '<span class="' + cls + '">' + BeeUtils.escapeHtml(tok) + '</span>'
        : BeeUtils.escapeHtml(tok);
      last = m.index + tok.length;
    }
    return out + BeeUtils.escapeHtml(text.slice(last));
  }

  // The current find match, marked in the overlay so it stays visible while
  // focus sits in the find box (an unfocused textarea hides its selection).
  let findMark = null; // { start, end }

  function highlightHtml(text) {
    let out;
    if (findMark && findMark.start < findMark.end && findMark.end <= text.length) {
      // Highlight the three segments separately; a token cut by the mark
      // boundary loses its color, which is harmless and brief.
      out = highlightCore(text.slice(0, findMark.start)) +
        '<span class="lsl-mark">' + highlightCore(text.slice(findMark.start, findMark.end)) + '</span>' +
        highlightCore(text.slice(findMark.end));
    } else {
      out = highlightCore(text);
    }
    // The trailing newline keeps the overlay exactly as tall as the textarea.
    return out + '\n';
  }

  // --- editor: local symbols (variables, functions, states in this source) ---

  let localSyms = { vars: new Map(), fns: new Map(), states: [] };

  function isBuiltinWord(word) {
    return !!langSets && (
      langSets.functions.has(word) || langSets.events.has(word) ||
      langSets.constants.has(word) || langSets.types.has(word) ||
      langSets.controls.has(word)
    );
  }

  const LSL_TYPE_WORDS = 'integer|float|string|key|vector|rotation|quaternion|list';

  function scanLocals(text) {
    const vars = new Map();
    const fns = new Map();
    const states = [];
    let m;
    // Declarations and parameters share one shape: "<type> <name>".
    const declRe = new RegExp('\\b(' + LSL_TYPE_WORDS + ')\\s+([A-Za-z_]\\w*)', 'g');
    while ((m = declRe.exec(text)) !== null) {
      if (!isBuiltinWord(m[2])) vars.set(m[2], m[1]);
    }
    // A user function: optional return type, a name that isn't a builtin or
    // event, an argument list, and an opening brace.
    const fnRe = new RegExp(
      '(?:^|\\n)[ \\t]*(?:(' + LSL_TYPE_WORDS + ')[ \\t]+)?([A-Za-z_]\\w*)[ \\t]*\\(([^()\\n]*)\\)[ \\t]*(?:\\n[ \\t]*)?\\{',
      'g'
    );
    while ((m = fnRe.exec(text)) !== null) {
      const name = m[2];
      if (isBuiltinWord(name) || name === 'default') continue;
      fns.set(name, { ret: m[1] || '', argsText: m[3].trim() });
    }
    const stateRe = /(?:^|\n)[ \t]*state[ \t]+([A-Za-z_]\w*)/g;
    while ((m = stateRe.exec(text)) !== null) {
      if (states.indexOf(m[1]) === -1) states.push(m[1]);
    }
    localSyms = { vars: vars, fns: fns, states: states };
  }

  function localFnSignature(name, def) {
    return (def.ret ? def.ret + ' ' : '') + name + '(' + def.argsText + ')';
  }

  let highlightQueued = false;
  let gutterLines = 0;
  function refreshHighlight() {
    if (highlightQueued) return;
    highlightQueued = true;
    requestAnimationFrame(function () {
      highlightQueued = false;
      const input = el<HTMLTextAreaElement>('script-input');
      const pre = el('script-highlight');
      if (!input || !pre) return;
      pre.innerHTML = highlightHtml(input.value);
      scanLocals(input.value);
      const lines = input.value.split('\n').length;
      if (lines !== gutterLines) {
        gutterLines = lines;
        const gutter = el('script-gutter');
        if (gutter) {
          gutter.textContent = Array.from({ length: lines }, function (_, i) { return i + 1; }).join('\n') + '\n';
        }
      }
      syncScroll();
    });
  }

  function syncScroll() {
    const input = el<HTMLTextAreaElement>('script-input');
    const pre = el('script-highlight');
    const gutter = el('script-gutter');
    if (!input || !pre) return;
    pre.scrollTop = input.scrollTop;
    pre.scrollLeft = input.scrollLeft;
    if (gutter) gutter.scrollTop = input.scrollTop;
  }

  function lineHeightOf(input) {
    return parseFloat(getComputedStyle(input).lineHeight) || 19;
  }

  // Scroll the textarea so `offset` sits mid-view, without moving focus.
  function revealOffset(offset) {
    const input = el<HTMLTextAreaElement>('script-input');
    if (!input) return;
    const head = input.value.slice(0, offset);
    const line = head.split('\n').length - 1;
    const column = offset - (head.lastIndexOf('\n') + 1);
    input.scrollTop = Math.max(0, line * lineHeightOf(input) - input.clientHeight / 2);
    // Monospace 13px runs ~7.8px per character; near enough to center on.
    input.scrollLeft = Math.max(0, column * 7.8 - input.clientWidth / 2);
    syncScroll();
  }

  // --- editor: undo/redo ---
  // Our own stack: the programmatic edits (Tab indent, completion, format)
  // never enter the native textarea history, so Ctrl+Z has to be ours to be
  // able to step back over them.

  const UNDO_MAX = 200;
  const UNDO_COALESCE_MS = 600;
  let undoStack = [];
  let redoStack = [];
  let undoLastAt = 0;

  function editorSnapshot(input) {
    return { text: input.value, start: input.selectionStart, end: input.selectionEnd };
  }

  function clearUndo() {
    undoStack = [];
    redoStack = [];
    undoLastAt = 0;
  }

  // Record the state BEFORE a change. A typing burst coalesces into one step;
  // `force` (a programmatic edit) always records its own step.
  function pushUndo(force?) {
    const input = el<HTMLTextAreaElement>('script-input');
    if (!input) return;
    redoStack = [];
    const now = Date.now();
    const top = undoStack[undoStack.length - 1];
    if (top && top.text === input.value) {
      undoLastAt = now;
      return;
    }
    if (!force && top !== undefined && now - undoLastAt < UNDO_COALESCE_MS) return;
    undoStack.push(editorSnapshot(input));
    if (undoStack.length > UNDO_MAX) undoStack.shift();
    undoLastAt = now;
  }

  function dropFindMark() {
    if (!findMark) return;
    findMark = null;
    findMatches = [];
    findIndex = -1;
    updateFindCount();
  }

  // Dirty follows the text, so undoing back to the saved source reads Saved.
  function recomputeDirty() {
    const input = el<HTMLTextAreaElement>('script-input');
    if (!current || !input) return;
    if (input.value === current.savedText) {
      current.dirty = false;
      setStatus('saved');
      const save = el<HTMLButtonElement>('script-save');
      if (save) save.disabled = true;
    } else {
      markDirty();
    }
  }

  function applyEditorSnapshot(snap) {
    const input = el<HTMLTextAreaElement>('script-input');
    if (!input) return;
    input.value = snap.text;
    input.setSelectionRange(snap.start, snap.end);
    input.focus();
    dropFindMark();
    recomputeDirty();
    hideCompletion();
    refreshHighlight();
    refreshSignature();
  }

  function undoEdit() {
    const input = el<HTMLTextAreaElement>('script-input');
    if (!input || input.disabled || !undoStack.length) return;
    redoStack.push(editorSnapshot(input));
    applyEditorSnapshot(undoStack.pop());
    undoLastAt = 0;
  }

  function redoEdit() {
    const input = el<HTMLTextAreaElement>('script-input');
    if (!input || input.disabled || !redoStack.length) return;
    undoStack.push(editorSnapshot(input));
    applyEditorSnapshot(redoStack.pop());
    undoLastAt = 0;
  }

  // --- editor: find / go-to-line ---

  let findMatches = [];
  let findIndex = -1;

  function updateFindCount() {
    const count = el('script-find-count');
    if (!count) return;
    count.textContent = findMatches.length
      ? (findIndex + 1) + '/' + findMatches.length
      : (el<HTMLInputElement>('script-find-input') || { value: '' }).value ? '0/0' : '';
  }

  function clearFindMark() {
    if (!findMark) return;
    findMark = null;
    refreshHighlight();
  }

  function runFind(dir) {
    const input = el<HTMLTextAreaElement>('script-input');
    const box = el<HTMLInputElement>('script-find-input');
    if (!input || !box) return;
    const q = box.value;
    // ":123" jumps straight to that line, marking it whole.
    const goto = q.match(/^:(\d+)$/);
    if (goto) {
      const lines = input.value.split('\n');
      const line = Math.min(Math.max(1, parseInt(goto[1], 10)), lines.length) - 1;
      let start = 0;
      for (let i = 0; i < line; i++) start += lines[i].length + 1;
      findMatches = [];
      findIndex = -1;
      findMark = { start: start, end: start + lines[line].length };
      refreshHighlight();
      revealOffset(start);
      updateFindCount();
      return;
    }
    findMatches = [];
    if (q) {
      const hay = input.value.toLowerCase();
      const needle = q.toLowerCase();
      let at = hay.indexOf(needle);
      while (at !== -1 && findMatches.length < 5000) {
        findMatches.push(at);
        at = hay.indexOf(needle, at + Math.max(1, needle.length));
      }
    }
    if (!findMatches.length) {
      findIndex = -1;
      clearFindMark();
      updateFindCount();
      return;
    }
    findIndex = dir === 0
      ? 0
      : (findIndex + dir + findMatches.length) % findMatches.length;
    const start = findMatches[findIndex];
    findMark = { start: start, end: start + q.length };
    refreshHighlight();
    revealOffset(start);
    updateFindCount();
  }

  function openFind() {
    const bar = el('script-find');
    const box = el<HTMLInputElement>('script-find-input');
    const input = el<HTMLTextAreaElement>('script-input');
    if (!bar || !box) return;
    bar.hidden = false;
    if (input && input.selectionStart !== input.selectionEnd) {
      const sel = input.value.slice(input.selectionStart, input.selectionEnd);
      if (sel.length < 200 && sel.indexOf('\n') === -1) box.value = sel;
    }
    box.focus();
    box.select();
    findIndex = -1;
    runFind(0);
  }

  function closeFind() {
    const bar = el('script-find');
    if (bar) bar.hidden = true;
    findMatches = [];
    findIndex = -1;
    clearFindMark();
    const input = el<HTMLTextAreaElement>('script-input');
    if (input && !input.disabled) input.focus();
  }

  // --- editor: signature help (caret-driven, so it works on touch too) ---

  // The innermost unclosed call around the caret, plus which argument the
  // caret sits in. Scans a bounded window backwards, tracking paren depth.
  function enclosingCall(text, caret) {
    const stop = Math.max(0, caret - 800);
    let depth = 0;
    let commas = 0;
    let i = caret - 1;
    for (; i >= stop; i--) {
      const ch = text[i];
      if (ch === ')') depth++;
      else if (ch === '(') {
        if (depth === 0) break;
        depth--;
      } else if (ch === ',' && depth === 0) commas++;
      else if ((ch === ';' || ch === '{' || ch === '}') && depth === 0) return null;
    }
    if (i < stop || i < 0 || text[i] !== '(') return null;
    const head = text.slice(Math.max(0, i - 64), i);
    const m = head.match(/([A-Za-z_]\w*)\s*$/);
    return m ? { name: m[1], argIndex: commas } : null;
  }

  // Whether the description panel under the signature is open. Remembered
  // in the settings so the choice survives a restart; the chevron flips it.
  let docsExpandedFallback = true;
  function docsExpanded() {
    return (typeof BeeSettings !== 'undefined' && BeeSettings.get)
      ? !!BeeSettings.get('scriptDocsExpanded') : docsExpandedFallback;
  }
  function setDocsExpanded(on) {
    docsExpandedFallback = !!on;
    if (typeof BeeSettings !== 'undefined' && BeeSettings.set) BeeSettings.set('scriptDocsExpanded', !!on);
  }

  // The panel's body: the grid's description of the call, then each argument
  // with its own note, the one the caret is in picked out.
  function docHtml(def, argIndex) {
    const parts = [];
    if (def.tooltip) parts.push('<p class="script-doc__text">' + BeeUtils.escapeHtml(def.tooltip) + '</p>');
    (def.args || []).forEach(function (a, i) {
      parts.push('<div class="script-doc__arg' + (i === argIndex ? ' script-doc__arg--current' : '') + '">' +
        '<code>' + BeeUtils.escapeHtml(a.type + ' ' + a.name) + '</code>' +
        (a.tooltip ? '<span>' + BeeUtils.escapeHtml(a.tooltip) + '</span>' : '') +
        '</div>');
    });
    return parts.join('');
  }

  function refreshSignature() {
    const bar = el('script-signature');
    const text = el('script-signature-text');
    const doc = el('script-doc');
    const toggle = el('script-doc-toggle');
    const input = el<HTMLTextAreaElement>('script-input');
    if (!bar || !text || !doc || !toggle || !input) return;
    const call = current && !input.disabled ? enclosingCall(input.value, input.selectionStart) : null;
    let html = '';
    let tooltip = '';
    let body = '';
    if (call && langSets) {
      const def = langSets.functions.get(call.name) || langSets.events.get(call.name);
      if (def) {
        const args = (def.args || []).map(function (a, i) {
          const piece = BeeUtils.escapeHtml(a.type + ' ' + a.name);
          return i === call.argIndex ? '<b>' + piece + '</b>' : piece;
        });
        html = (def.return ? BeeUtils.escapeHtml(def.return) + ' ' : '') +
          '<span class="sig-name">' + BeeUtils.escapeHtml(call.name) + '</span>(' + args.join(', ') + ')';
        tooltip = def.tooltip || '';
        // A description is worth a panel; a bare argument list is already
        // the signature line, so the chevron only appears when there is more.
        if (tooltip || (def.args || []).some(function (a) { return a.tooltip; })) body = docHtml(def, call.argIndex);
      } else if (localSyms.fns.has(call.name)) {
        html = '<span class="sig-name">' + BeeUtils.escapeHtml(call.name) + '</span>(' +
          BeeUtils.escapeHtml(localSyms.fns.get(call.name).argsText) + ')';
      }
    }
    bar.hidden = !html;
    text.innerHTML = html;
    bar.title = tooltip;
    toggle.hidden = !body;
    const open = !!body && docsExpanded();
    toggle.setAttribute('aria-expanded', open ? 'true' : 'false');
    toggle.title = open ? t('scripts.hideDescription') : t('scripts.showDescription');
    toggle.setAttribute('aria-label', toggle.title);
    doc.hidden = !open;
    doc.innerHTML = open ? body : '';
  }

  // --- editor: completion ---

  function currentWord(input) {
    const head = input.value.slice(0, input.selectionStart);
    const m = head.match(/[A-Za-z_][A-Za-z0-9_]*$/);
    return m ? m[0] : '';
  }

  function signatureText(f) {
    const args = (f.args || []).map(function (a) { return a.type + ' ' + a.name; }).join(', ');
    return (f.return ? f.return + ' ' : '') + f.name + '(' + args + ')';
  }

  function completionCandidates(prefix) {
    if (prefix.length < 2) return [];
    const p = prefix.toLowerCase();
    const out = [];
    const push = function (name, kind, detail) {
      if (out.length < 8 && name.toLowerCase().indexOf(p) === 0 && name !== prefix) {
        out.push({ name: name, kind: kind, detail: detail });
      }
    };
    // This script's own symbols come first: they're what's most likely meant.
    localSyms.fns.forEach(function (def, name) { push(name, 'fn', localFnSignature(name, def)); });
    localSyms.vars.forEach(function (type, name) { push(name, 'var', type); });
    // The detail names what kind of symbol it is, in the UI language; the
    // symbols themselves are LSL and stay as they are.
    localSyms.states.forEach(function (name) { push(name, 'state', t('scripts.kindState')); });
    if (!lang) return out;
    (lang.functions || []).forEach(function (f) { push(f.name, 'fn', signatureText(f)); });
    (lang.constants || []).forEach(function (c) { push(c.name, 'const', (c.type || '') + (c.value ? ' = ' + c.value : '')); });
    (lang.events || []).forEach(function (e) { push(e.name, 'ev', signatureText(e)); });
    (lang.types || []).forEach(function (ty) { push(ty, 'typ', t('scripts.kindType')); });
    (lang.controls || []).forEach(function (k) { push(k, 'kw', t('scripts.kindKeyword')); });
    return out;
  }

  function hideCompletion() {
    const bar = el('script-complete');
    if (bar) {
      bar.hidden = true;
      bar.innerHTML = '';
    }
  }

  function applyCompletion(name) {
    const input = el<HTMLTextAreaElement>('script-input');
    if (!input) return;
    const prefix = currentWord(input);
    if (!prefix) return;
    const start = input.selectionStart - prefix.length;
    const fn = langSets && langSets.functions.get(name);
    const localFn = localSyms.fns.get(name);
    const callable = !!(fn || localFn);
    const hasArgs = fn ? (fn.args || []).length > 0 : !!(localFn && localFn.argsText);
    const insert = callable ? name + '()' : name;
    pushUndo(true);
    input.setRangeText(insert, start, input.selectionStart, 'end');
    if (callable && hasArgs) {
      // Land the caret between the parentheses, ready for the arguments.
      input.setSelectionRange(input.selectionStart - 1, input.selectionStart - 1);
    }
    input.focus();
    markDirty();
    refreshHighlight();
    refreshSignature();
    hideCompletion();
  }

  function refreshCompletion() {
    const input = el<HTMLTextAreaElement>('script-input');
    const bar = el('script-complete');
    if (!input || !bar) return;
    const prefix = currentWord(input);
    const items = completionCandidates(prefix);
    if (!items.length) {
      hideCompletion();
      return;
    }
    bar.innerHTML = '';
    items.forEach(function (item, i) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'script-complete__item' + (i === 0 ? ' script-complete__item--first' : '');
      btn.innerHTML = '<span class="script-complete__name">' + BeeUtils.escapeHtml(item.name) + '</span>' +
        '<span class="script-complete__detail">' + BeeUtils.escapeHtml(item.detail || '') + '</span>';
      btn.title = item.detail || item.name;
      // mousedown, so the textarea keeps focus and the selection survives.
      btn.addEventListener('mousedown', function (e) {
        e.preventDefault();
        applyCompletion(item.name);
      });
      bar.appendChild(btn);
    });
    bar.hidden = false;
  }

  // --- editor: state ---

  // The editor's state line by id, translated as it is painted, so a
  // language switch repaints the same state.
  const STATUS_LINES = {
    loading: function () { return t('common.loading'); },
    saved: function () { return t('scripts.statusSaved'); },
    modified: function () { return t('scripts.statusModified'); },
    loadFailed: function () { return t('scripts.statusLoadFailed'); },
    compiling: function () { return t('scripts.statusCompiling'); },
    compileFailed: function () { return t('scripts.statusCompileFailed'); },
    savedCompiled: function () { return t('scripts.statusSavedCompiled'); },
    uploadFailed: function () { return t('scripts.statusUploadFailed'); }
  };
  let status = { id: '', kind: '' };

  function paintStatus() {
    const state = el('script-state');
    if (!state) return;
    const line = STATUS_LINES[status.id];
    state.textContent = line ? line() : '';
    state.className = 'script-editor__state' + (status.kind ? ' script-editor__state--' + status.kind : '');
  }

  function setStatus(id, kind?) {
    status = { id: id || '', kind: kind || '' };
    paintStatus();
  }

  function markDirty() {
    if (!current || current.dirty) return;
    current.dirty = true;
    setStatus('modified', 'dirty');
    const save = el<HTMLButtonElement>('script-save');
    if (save) save.disabled = false;
  }

  // --- drafts ---
  // Android may kill a backgrounded app without warning, and the unsaved text
  // goes with it. So the edit is stashed in the settings store whenever the
  // page leaves the screen and offered back the next time that script opens.
  // The stash goes away on a save or when the user chooses to discard.

  const DRAFT_PREFIX = 'minibee-script-draft:';

  function stashDraft() {
    const input = el<HTMLTextAreaElement>('script-input');
    if (!current || !current.dirty || !input) return;
    BeeUtils.storageSet(DRAFT_PREFIX + current.itemId, { itemId: current.itemId, text: input.value, ts: Date.now() });
    // The store's own flush also runs on hide, but not necessarily after this
    // listener - push now rather than wait for the coalescing timer.
    if (BeeUtils.storageFlush) BeeUtils.storageFlush();
  }

  function removeDraft(itemId) {
    if (itemId) BeeUtils.storageRemove(DRAFT_PREFIX + itemId);
  }

  // The stashed text for an item, or null when there is none or it already
  // matches what the server holds (in which case the stash is dropped).
  function pendingDraft(itemId, loadedText) {
    const draft = BeeUtils.storageGet(DRAFT_PREFIX + itemId, null);
    if (!draft || typeof draft.text !== 'string') return null;
    if (draft.text === loadedText) {
      removeDraft(itemId);
      return null;
    }
    return draft.text;
  }

  function renderDiagnostics(diags) {
    const box = el('script-diagnostics');
    if (!box) return;
    box.innerHTML = '';
    if (!diags || !diags.length) {
      box.hidden = true;
      return;
    }
    diags.forEach(function (d) {
      const row = document.createElement('button');
      row.type = 'button';
      row.className = 'script-diag';
      const hasPos = typeof d.line === 'number';
      // The Lua compiler names a line and no column.
      const hasColumn = typeof d.column === 'number';
      // The core hands over 0-based positions; people count from 1.
      const where = !hasPos ? ''
        : '(' + (d.line + 1) + (hasColumn ? ', ' + (d.column + 1) : '') + ') ';
      row.textContent = where + (d.text || '');
      if (hasPos) {
        row.addEventListener('click', function () { jumpTo(d.line, hasColumn ? d.column : 0); });
      } else {
        row.disabled = true;
      }
      box.appendChild(row);
    });
    box.hidden = false;
  }

  function jumpTo(line, column) {
    const input = el<HTMLTextAreaElement>('script-input');
    if (!input) return;
    const lines = input.value.split('\n');
    let offset = 0;
    for (let i = 0; i < line && i < lines.length; i++) offset += lines[i].length + 1;
    offset += Math.min(column, (lines[line] || '').length);
    input.focus();
    input.setSelectionRange(offset, offset);
    revealOffset(offset);
  }

  // The small per-item menu behind the copy button: creator and last-owner
  // profiles plus the UUID copies. Shared with the notecards tab.
  function openItemMenu(anchor, item) {
    const menu = el('context-menu');
    if (!menu) return;
    menu.innerHTML = '';

    function knownId(id) {
      const s = String(id || '');
      return s && !/^0+$/.test(s.replace(/-/g, '')) ? s : '';
    }

    function profileEntry(label, id) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.textContent = label;
      if (id && typeof BeeProfile !== 'undefined' && BeeProfile.openAvatar) {
        btn.addEventListener('click', function () {
          menu.hidden = true;
          BeeProfile.openAvatar(id);
        });
      } else {
        btn.disabled = true;
      }
      menu.appendChild(btn);
    }

    // `what` names the value in the toast that confirms the copy.
    function copyEntry(label, value, what) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.textContent = label;
      if (!value) {
        btn.disabled = true;
      } else {
        btn.addEventListener('click', function () {
          menu.hidden = true;
          if (!navigator.clipboard) return;
          navigator.clipboard.writeText(value).then(function () {
            BeeUtils.showToast(t('common.copiedWhat', { what: what }), 'success');
          }).catch(function () {});
        });
      }
      menu.appendChild(btn);
    }

    const creator = knownId(item.creatorId);
    const lastOwner = knownId(item.lastOwnerId);
    profileEntry(t('interact.creatorProfile'), creator);
    profileEntry(t('scripts.lastOwnerProfile'), lastOwner);
    copyEntry(t('scripts.copyItemUuid'), item.itemId, t('scripts.itemUuid'));
    copyEntry(t('scripts.copyCreatorUuid'), creator, t('scripts.creatorUuid'));
    copyEntry(t('scripts.copyLastOwnerUuid'), lastOwner,
      t('scripts.lastOwnerUuid'));
    menu.hidden = false;
    const rect = anchor.getBoundingClientRect();
    const mrect = menu.getBoundingClientRect();
    menu.style.left = Math.max(0, Math.min(rect.left, window.innerWidth - mrect.width - 8)) + 'px';
    menu.style.top = Math.max(0, Math.min(rect.bottom + 4, window.innerHeight - mrect.height - 8)) + 'px';
  }

  // Offer a script to another resident through the shared recipient picker.
  // LSL text is inventory asset type 10.
  function sendToResident(row) {
    if (!row || !row.itemId || typeof BeeGive === 'undefined') return;
    BeeGive.open({ itemId: row.itemId, assetType: 10, name: row.name || t('scripts.script') });
  }

  function setEditorOpen(open) {
    const panel = el('panel-scripts');
    if (panel) panel.classList.toggle('panel--scripts--editor-open', open);
    const body = el('script-editor-body');
    const empty = el('script-editor-empty');
    if (body) body.hidden = !open;
    if (empty) empty.hidden = open;
  }

  function waitForSource(itemId): Promise<string> {
    return new Promise<string>(function (resolve, reject) {
      const existing = sourceWaiters.get(itemId);
      if (existing) {
        clearTimeout(existing.timer);
        existing.reject(new Error(t('scripts.superseded')));
      }
      const timer = setTimeout(function () {
        sourceWaiters.delete(itemId);
        reject(new Error(t('scripts.downloadTimedOut')));
      }, SOURCE_TIMEOUT_MS);
      sourceWaiters.set(itemId, { resolve: resolve, reject: reject, timer: timer });
    });
  }

  async function createNew() {
    if (!BeeState.gridOnline()) return;
    const name = await BeeUtils.prompt({
      title: t('scripts.newScript'),
      message: t('scripts.newNamePrompt'),
      confirmLabel: t('scripts.create'),
      value: t('scripts.defaultName')
    });
    if (name === null || !name.trim()) return;
    try {
      const wait = new Promise<any>(function (resolve, reject) {
        if (createWaiter) {
          clearTimeout(createWaiter.timer);
          createWaiter.reject(new Error(t('scripts.superseded')));
        }
        const timer = setTimeout(function () {
          createWaiter = null;
          reject(new Error(t('scripts.createTimedOut')));
        }, 15000);
        createWaiter = { resolve: resolve, reject: reject, timer: timer };
      });
      await BeeTransport.createScript(name.trim());
      const created = await wait;
      const agent = BeeState.get().agent;
      const row = {
        itemId: created.itemId,
        assetId: created.assetId || '',
        creatorId: (agent && agent.id) || '',
        lastOwnerId: (agent && agent.id) || '',
        name: created.name || name.trim()
      };
      rows = rows.filter(function (r) { return r.itemId !== row.itemId; });
      rows.push(row);
      sortRows();
      renderList();
      BeeUtils.showToast(t('scripts.created'), 'success');
      open(row);
    } catch (err) {
      BeeUtils.showToast(BeeUtils.errText(err) || t('scripts.createFailed'), 'error');
    }
  }

  // Whether the open script's compiler is settled by what it is: a Lua
  // script, or LSL that already runs on the Luau machine. Only LSL on one of
  // the two older machines leaves the user a choice (the Mono switch).
  function onLuau() {
    return !!current && (current.lua || current.runtime === 'luau');
  }

  // The header's compiler control for the open script: the Mono switch, set
  // to the machine the script is on, or - where there is nothing to choose -
  // the name of the one it gets. The formatter knows LSL only, so a Lua
  // script goes without it.
  function syncTarget() {
    const fixed = onLuau();
    const mono = el<HTMLInputElement>('script-mono');
    const monoLabel = mono ? mono.closest<HTMLElement>('label') : null;
    const vm = el('script-vm');
    if (monoLabel) monoLabel.hidden = fixed;
    if (vm) vm.hidden = !fixed;
    if (mono && current && !fixed) mono.checked = current.runtime !== 'lsl2';
    const format = el('script-format');
    if (format) format.hidden = !current || !!current.lua;
  }

  // Re-indent the whole source through the Rust formatter. One undo step.
  async function formatCurrent() {
    const input = el<HTMLTextAreaElement>('script-input');
    if (!current || current.lua || !input || input.disabled) return;
    try {
      const res = await BeeTransport.formatLsl(input.value);
      if (!res || !res.ok || typeof res.text !== 'string') return;
      if (res.text === input.value) {
        BeeUtils.showToast(t('scripts.alreadyTidy'), 'success');
        return;
      }
      pushUndo(true);
      // Keep the caret on the same line; columns shift with the re-indent.
      const line = input.value.slice(0, input.selectionStart).split('\n').length - 1;
      input.value = res.text;
      const lines = res.text.split('\n');
      let offset = 0;
      for (let i = 0; i < line && i < lines.length; i++) offset += lines[i].length + 1;
      input.setSelectionRange(offset, offset);
      dropFindMark();
      recomputeDirty();
      refreshHighlight();
      refreshSignature();
      revealOffset(offset);
      BeeUtils.showToast(t('scripts.formatted'), 'success');
    } catch (err) {
      BeeUtils.showToast(BeeUtils.errText(err) || t('scripts.formatFailed'), 'error');
    }
  }

  async function renameCurrent() {
    if (!current) return;
    const name = await BeeUtils.prompt({
      title: t('scripts.rename'),
      message: t('scripts.renamePrompt'),
      confirmLabel: t('scripts.renameAction'),
      value: current.name || ''
    });
    if (name === null || !name.trim() || name.trim() === current.name) return;
    try {
      const res = await BeeTransport.renameScript(current.itemId, name.trim());
      const finalName = (res && res.name) || name.trim();
      current.name = finalName;
      const nameEl = el('script-name');
      if (nameEl) nameEl.textContent = finalName;
      const row = rows.find(function (r) { return r.itemId === current.itemId; });
      if (row) row.name = finalName;
      sortRows();
      renderList();
      BeeUtils.showToast(t('scripts.renamed'), 'success');
    } catch (err) {
      BeeUtils.showToast(BeeUtils.errText(err) || t('scripts.renameFailed'), 'error');
    }
  }

  async function open(row) {
    if (current && current.dirty) {
      const ok = await BeeUtils.confirm({
        title: t('scripts.discardTitle'),
        message: t('scripts.discardMessage', { name: current.name || t('scripts.thisScript') }),
        confirmLabel: t('scripts.discard'),
        danger: true
      });
      if (!ok) return;
      removeDraft(current.itemId);
    }
    const seq = ++openSeq;
    current = {
      itemId: row.itemId, assetId: row.assetId, creatorId: row.creatorId || '', lastOwnerId: row.lastOwnerId || '',
      name: row.name, savedText: '', dirty: false,
      lua: !!row.lua, runtime: String(row.runtime || '')
    };
    clearUndo();
    ['script-rename', 'script-find-open', 'script-format', 'script-copy-ids', 'script-send'].forEach(function (id) {
      const btn = el(id);
      if (btn) btn.hidden = false;
    });
    syncTarget();
    closeFind();
    const name = el('script-name');
    if (name) name.textContent = row.name || t('scripts.unnamed');
    const save = el<HTMLButtonElement>('script-save');
    if (save) save.disabled = true;
    const input = el<HTMLTextAreaElement>('script-input');
    if (input) {
      input.value = '';
      input.disabled = true;
    }
    renderDiagnostics([]);
    hideCompletion();
    setStatus('loading');
    setEditorOpen(true);
    renderList();
    refreshHighlight();
    try {
      const wait = waitForSource(row.itemId);
      await BeeTransport.requestScriptSource(row.itemId, row.assetId);
      const text = await wait;
      if (seq !== openSeq) return;
      current.savedText = text;
      const draft = pendingDraft(row.itemId, text);
      if (input) {
        input.value = text;
        input.disabled = false;
      }
      setStatus('saved');
      if (draft !== null && input) {
        // The server's text goes on the undo stack first, so Ctrl+Z shows
        // what the restored draft replaced; the editor reads Modified, and
        // the draft only reaches the sim when the user saves it.
        pushUndo(true);
        input.value = draft;
        markDirty();
        BeeUtils.showToast(t('scripts.draftRestored'), 'info');
      }
      refreshHighlight();
    } catch (err) {
      if (seq !== openSeq) return;
      setStatus('loadFailed', 'error');
      BeeUtils.showToast(BeeUtils.errText(err) || t('scripts.openFailed'), 'error');
    }
  }

  async function save() {
    const input = el<HTMLTextAreaElement>('script-input');
    if (!current || !input || saving) return;
    const mono = el<HTMLInputElement>('script-mono');
    const text = input.value;
    const itemId = current.itemId;
    saving = true;
    const btn = el<HTMLButtonElement>('script-save');
    if (btn) btn.disabled = true;
    setStatus('compiling');
    renderDiagnostics([]);
    try {
      const res = await BeeTransport.saveScript(itemId, text, mono && !mono.checked ? 'lsl2' : 'mono',
        { lua: current.lua, runtime: current.runtime });
      // What it was compiled for is the script's machine from now on - and
      // its language, when the core judged an unmarked script to be Lua by
      // its text. The list row learns it too, for the next time it is opened.
      if (res && res.ok && res.target) {
        const about = { lua: res.target === 'luau', runtime: res.target === 'lsl-luau' ? 'luau' : String(res.target) };
        const row = rows.find(function (r) { return r.itemId === itemId; });
        if (row) Object.assign(row, about);
        if (current && current.itemId === itemId) {
          Object.assign(current, about);
          syncTarget();
        }
      }
      // The round trip takes seconds and the editor may have moved on to
      // another script meanwhile; a late reply must not touch that one.
      if (!current || current.itemId !== itemId) return;
      renderDiagnostics(res && res.diagnostics);
      if (res && res.ok) {
        // The asset now holds `text` - even when the compiler rejected it,
        // matching how the grid treats a failed compile. Anything typed
        // during the upload is still unsaved, so dirty follows the textarea
        // rather than the moment Save was pressed.
        current.savedText = text;
        removeDraft(itemId);
        current.dirty = input.value !== text;
        if (!res.compiled) {
          setStatus('compileFailed', 'error');
          BeeUtils.showToast(t('scripts.savedNotCompiled'), 'warning');
        } else if (current.dirty) {
          setStatus('modified', 'dirty');
          BeeUtils.showToast(t('scripts.savedCompiled'), 'success');
        } else {
          setStatus('savedCompiled', 'ok');
          BeeUtils.showToast(t('scripts.savedCompiled'), 'success');
        }
      } else {
        setStatus('uploadFailed', 'error');
        BeeUtils.showToast(t('scripts.uploadFailed'), 'error');
      }
    } catch (err) {
      BeeUtils.showToast(BeeUtils.errText(err) || t('scripts.uploadFailed'), 'error');
      if (current && current.itemId === itemId) {
        setStatus('uploadFailed', 'error');
        if (btn) btn.disabled = false;
      }
    } finally {
      saving = false;
      if (btn && current && current.dirty) btn.disabled = false;
    }
  }

  function reset() {
    // The session ended under an open editor - a region restart, a dropped
    // connection: what was typed and not saved is kept for the next time.
    stashDraft();
    rows = [];
    loaded = false;
    loading = false;
    loadError = null;
    lang = null;
    langSets = null;
    current = null;
    openSeq++;
    clearUndo();
    sourceWaiters.forEach(function (w) {
      clearTimeout(w.timer);
      w.reject(new Error(t('session.ended')));
    });
    sourceWaiters.clear();
    if (createWaiter) {
      clearTimeout(createWaiter.timer);
      createWaiter.reject(new Error(t('session.ended')));
      createWaiter = null;
    }
    ['script-rename', 'script-find-open', 'script-format', 'script-copy-ids', 'script-send'].forEach(function (id) {
      const btn = el(id);
      if (btn) btn.hidden = true;
    });
    syncTarget();
    closeFind();
    const sig = el('script-signature');
    if (sig) sig.hidden = true;
    const input = el<HTMLTextAreaElement>('script-input');
    if (input) input.value = '';
    setStatus('');
    setEditorOpen(false);
    renderDiagnostics([]);
    hideCompletion();
    renderList();
    refreshHighlight();
  }

  function activate() {
    load(false);
    loadLanguage();
    renderList();
  }

  function init() {
    const list = el('scripts-items');
    if (list) {
      list.addEventListener('click', function (e) {
        const btn = (e.target as HTMLElement).closest<HTMLElement>('.scripts-list__item');
        if (!btn) return;
        const row = rows.find(function (r) { return r.itemId === btn.dataset.itemId; });
        if (row) open(row);
      });
    }
    // Right-click on a list row: open, plus the creator/owner entries the
    // open editor's item menu offers (the copy of the item UUID is already
    // there via data-copy).
    if (typeof BeeContextMenu !== 'undefined' && BeeContextMenu.register) {
      BeeContextMenu.register('#scripts-items .scripts-list__item', function (host) {
        const row = rows.find(function (r) { return r.itemId === host.dataset.itemId; });
        if (!row) return [];
        const creatorKnown = /^[0-9a-f]{8}-/i.test(String(row.creatorId || '')) &&
          !/^0+(-0+)*$/.test(String(row.creatorId || '').replace(/-/g, ''));
        return [
          { label: t('scripts.open'), action: function () { void open(row); } },
          { label: t('scripts.sendToResidentMenu'), action: function () { sendToResident(row); } },
          {
            label: t('interact.creatorProfile'),
            disabled: !creatorKnown,
            action: function () {
              if (typeof BeeProfile !== 'undefined' && BeeProfile.openAvatar) BeeProfile.openAvatar(row.creatorId);
            }
          }
        ];
      });
    }
    const filter = el<HTMLInputElement>('scripts-filter');
    if (filter) filter.addEventListener('input', renderList);
    const refresh = el('scripts-refresh');
    if (refresh) refresh.addEventListener('click', function () { load(true); });
    const newBtn = el('scripts-new');
    if (newBtn) newBtn.addEventListener('click', function () { void createNew(); });
    const renameBtn = el('script-rename');
    if (renameBtn) renameBtn.addEventListener('click', function () { void renameCurrent(); });
    const sendBtn = el('script-send');
    if (sendBtn) sendBtn.addEventListener('click', function () { if (current) sendToResident(current); });

    const findOpenBtn = el('script-find-open');
    if (findOpenBtn) findOpenBtn.addEventListener('click', openFind);
    const formatBtn = el('script-format');
    if (formatBtn) formatBtn.addEventListener('click', function () { void formatCurrent(); });
    const findBox = el<HTMLInputElement>('script-find-input');
    if (findBox) {
      findBox.addEventListener('input', function () { findIndex = -1; runFind(0); });
      findBox.addEventListener('keydown', function (e) {
        if (e.key === 'Enter') {
          e.preventDefault();
          runFind(e.shiftKey ? -1 : 1);
        } else if (e.key === 'Escape') {
          e.preventDefault();
          closeFind();
        }
      });
    }
    const findPrev = el('script-find-prev');
    if (findPrev) findPrev.addEventListener('click', function () { runFind(-1); });
    const findNext = el('script-find-next');
    if (findNext) findNext.addEventListener('click', function () { runFind(1); });
    const findClose = el('script-find-close');
    if (findClose) findClose.addEventListener('click', closeFind);

    const copyBtn = el('script-copy-ids');
    if (copyBtn) {
      copyBtn.addEventListener('click', function (e) {
        e.stopPropagation();
        if (!current) return;
        openItemMenu(copyBtn, current);
      });
    }
    const back = el('script-back');
    if (back) {
      back.addEventListener('click', function () {
        const panel = el('panel-scripts');
        if (panel) panel.classList.remove('panel--scripts--editor-open');
      });
    }
    const saveBtn = el('script-save');
    if (saveBtn) saveBtn.addEventListener('click', function () { void save(); });
    const docToggle = el('script-doc-toggle');
    if (docToggle) {
      // mousedown, so the textarea keeps its focus and caret - the signature
      // is caret-driven and would otherwise lose the call being described.
      docToggle.addEventListener('mousedown', function (e) {
        e.preventDefault();
        setDocsExpanded(!docsExpanded());
        refreshSignature();
      });
      docToggle.addEventListener('keydown', function (e) {
        if (e.key !== 'Enter' && e.key !== ' ') return;
        e.preventDefault();
        setDocsExpanded(!docsExpanded());
        refreshSignature();
      });
    }

    const input = el<HTMLTextAreaElement>('script-input');
    if (input) {
      // The value BEFORE each native edit is the undo step.
      input.addEventListener('beforeinput', function () { pushUndo(); });
      input.addEventListener('input', function () {
        // Edits shift offsets, so a lingering find mark would sit on the
        // wrong text; searching again re-marks.
        if (findMark) {
          findMark = null;
          findMatches = [];
          findIndex = -1;
          updateFindCount();
        }
        markDirty();
        refreshHighlight();
        refreshCompletion();
        refreshSignature();
      });
      input.addEventListener('scroll', syncScroll);
      input.addEventListener('click', function () {
        hideCompletion();
        refreshSignature();
      });
      input.addEventListener('keyup', function (e) {
        if (e.key.indexOf('Arrow') === 0 || e.key === 'Home' || e.key === 'End') refreshSignature();
      });
      // Delayed, so a completion chip's mousedown still lands first.
      input.addEventListener('blur', function () { setTimeout(hideCompletion, 120); });
      input.addEventListener('keydown', function (e) {
        const bar = el('script-complete');
        const barOpen = bar && !bar.hidden;
        if (e.key === 'Tab' && barOpen) {
          e.preventDefault();
          const first = bar.querySelector<HTMLElement>('.script-complete__item--first .script-complete__name');
          if (first) applyCompletion(first.textContent || '');
          return;
        }
        if (e.key === 'Escape' && barOpen) {
          e.preventDefault();
          hideCompletion();
          return;
        }
        if (e.key === 'Escape') {
          const findBar = el('script-find');
          if (findBar && !findBar.hidden) {
            e.preventDefault();
            closeFind();
            return;
          }
        }
        if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f') {
          e.preventDefault();
          openFind();
          return;
        }
        if (e.key === 'Tab') {
          e.preventDefault();
          pushUndo(true);
          input.setRangeText('    ', input.selectionStart, input.selectionEnd, 'end');
          markDirty();
          refreshHighlight();
        }
        if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === 'z') {
          e.preventDefault();
          undoEdit();
          return;
        }
        if ((e.ctrlKey || e.metaKey) && (e.key.toLowerCase() === 'y' || (e.shiftKey && e.key.toLowerCase() === 'z'))) {
          e.preventDefault();
          redoEdit();
          return;
        }
        if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
          e.preventDefault();
          if (current && current.dirty) void save();
        }
      });
    }

    BeeTransport.on('script-created', function (data) {
      if (!data || !data.itemId || !createWaiter) return;
      const waiter = createWaiter;
      createWaiter = null;
      clearTimeout(waiter.timer);
      waiter.resolve(data);
    });

    BeeTransport.on('script-source', function (data) {
      if (!data || !data.itemId) return;
      const waiter = sourceWaiters.get(data.itemId);
      if (!waiter) return;
      sourceWaiters.delete(data.itemId);
      clearTimeout(waiter.timer);
      if (data.ok) waiter.resolve(String(data.text || ''));
      else {
        waiter.reject(new Error(BeeI18n.field(data, 'error') ||
          t('scripts.downloadFailed')));
      }
    });

    BeeState.on('reset', reset);
    BeeTransport.on('connected', function () {
      if (BeeState.get().activeTab === 'scripts') {
        load(false);
        loadLanguage();
      } else {
        renderList();
      }
    });
    // Leaving the screen is the last moment we are sure to get before the OS
    // may kill a backgrounded app.
    document.addEventListener('visibilitychange', function () {
      if (document.visibilityState === 'hidden') stashDraft();
    });
    window.addEventListener('pagehide', stashDraft);
    // A language switch: the list, the state line, the signature bar and the
    // open script's heading are painted again in the new words.
    BeeI18n.onChange(function () {
      renderList();
      paintStatus();
      refreshSignature();
      const name = el('script-name');
      if (name && current) name.textContent = current.name || t('scripts.unnamed');
    });
    renderList();
  }

  return {
    init: init,
    activate: activate,
    reload: function () { return load(true); },
    reset: reset,
    openItemMenu: openItemMenu
  };
})();

window.BeeScripts = BeeScripts;
