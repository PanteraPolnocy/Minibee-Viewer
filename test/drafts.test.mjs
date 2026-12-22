// Tests for the drafts of the two editors, src/js/ui/scripts.ts (BeeScripts)
// and src/js/ui/notecards.ts (BeeNotecards): text that was typed and not saved
// is kept when the session ends under the open editor, and offered back the
// next time that item opens. Each module runs against a document whose
// elements are made on demand, and a store the test can look into.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

const flush = () => new Promise((resolve) => setImmediate(resolve));

function makeElement(id) {
  const listeners = {};
  return {
    id, value: '', hidden: false, disabled: false, checked: false, textContent: '', innerHTML: '', className: '',
    title: '', type: '', scrollTop: 0, scrollLeft: 0, clientHeight: 0, clientWidth: 0,
    selectionStart: 0, selectionEnd: 0, dataset: {}, children: [],
    classList: { toggle() {}, add() {}, remove() {}, contains: () => false },
    addEventListener(name, fn) { (listeners[name] = listeners[name] || []).push(fn); },
    fire(name, event) { (listeners[name] || []).forEach((fn) => fn(event || {})); },
    appendChild(child) { this.children.push(child); return child; },
    setAttribute() {}, removeAttribute() {}, focus() {}, select() {}, setSelectionRange() {},
    closest: () => null, querySelector: () => null, querySelectorAll: () => []
  };
}

const EDITORS = {
  script: {
    file: 'js/ui/scripts.ts', global: 'BeeScripts', list: 'scripts-items', input: 'script-input',
    prefix: 'minibee-script-draft:', listCall: 'listScripts', sourceCall: 'requestScriptSource', sourceEvent: 'script-source'
  },
  notecard: {
    file: 'js/ui/notecards.ts', global: 'BeeNotecards', list: 'notecards-items', input: 'notecard-input',
    prefix: 'minibee-notecard-draft:', listCall: 'listNotecards', sourceCall: 'requestNotecardSource', sourceEvent: 'notecard-source'
  }
};

const ITEM = 'aaaaaaaa-0000-0000-0000-00000000000a';
const ASSET = 'bbbbbbbb-0000-0000-0000-00000000000b';

function boot(kind) {
  const editor = EDITORS[kind];
  const elements = new Map();
  const document = {
    visibilityState: 'visible',
    getElementById(id) {
      if (!elements.has(id)) elements.set(id, makeElement(id));
      return elements.get(id);
    },
    createElement: () => makeElement(''),
    addEventListener() {}
  };
  const store = new Map();
  const toasts = [];
  let flushes = 0;
  const stateHandlers = {};
  const transportHandlers = {};
  const on = (table) => (name, fn) => { (table[name] = table[name] || []).push(fn); };
  const transport = {
    on: on(transportHandlers),
    lslLanguage: async () => ({ ok: false }),
    [editor.listCall]: async () => [{ itemId: ITEM, assetId: ASSET, name: 'Greeter' }],
    [editor.sourceCall]: async () => {}
  };
  const module = loadBeeModule(editor.file, editor.global, {
    document,
    window: { addEventListener() {}, matchMedia: () => ({ matches: false }) },
    requestAnimationFrame() {},
    getComputedStyle: () => ({ lineHeight: '19px' }),
    // The download timeout is a real timer; it must not hold the test run open.
    setTimeout: (fn, ms) => {
      const timer = globalThis.setTimeout(fn, ms);
      if (timer && typeof timer.unref === 'function') timer.unref();
      return timer;
    },
    BeeState: { on: on(stateHandlers), gridOnline: () => true, get: () => ({ activeTab: '', agent: { id: 'me' } }) },
    BeeTransport: transport,
    BeeUtils: {
      storageGet: (key, fallback) => (store.has(key) ? store.get(key) : fallback),
      storageSet: (key, value) => { store.set(key, value); },
      storageRemove: (key) => { store.delete(key); },
      storageFlush: () => { flushes += 1; },
      showToast: (text, type) => { toasts.push([text, type]); },
      errText: (err) => String((err && err.message) || err || ''),
      escapeHtml: (s) => String(s),
      confirm: async () => true
    }
  });
  module.init();
  const input = document.getElementById(editor.input);

  // Open the one item of the list, the way a tap on its row does, and let its
  // text arrive from the grid.
  async function open(text) {
    await module.reload();
    document.getElementById(editor.list).fire('click', { target: { closest: () => ({ dataset: { itemId: ITEM } }) } });
    await flush();
    transportHandlers[editor.sourceEvent].forEach((fn) => fn({ itemId: ITEM, ok: true, text }));
    await flush();
  }
  const type = (text) => { input.value = text; input.fire('input'); };
  const endSession = () => { stateHandlers.reset.forEach((fn) => fn()); };
  return { editor, input, store, toasts, open, type, endSession, flushes: () => flushes };
}

for (const kind of Object.keys(EDITORS)) {
  test(`${kind}: what was typed and not saved outlives the session`, async () => {
    const v = boot(kind);
    const key = v.editor.prefix + ITEM;
    await v.open('saved text');
    assert.equal(v.input.value, 'saved text');
    v.type('saved text, and more');
    assert.equal(v.store.has(key), false, 'nothing is put away while the editor is open');

    v.endSession();
    assert.equal(v.input.value, '', 'the editor is emptied');
    assert.equal(v.store.get(key).text, 'saved text, and more');
    assert.equal(v.store.get(key).itemId, ITEM);
    assert.equal(v.flushes(), 1, 'and the store is written at once');

    // The next session: the item opens with the grid's text, and the draft
    // is put back over it as an unsaved edit.
    await v.open('saved text');
    assert.equal(v.input.value, 'saved text, and more');
    assert.equal(v.toasts.length, 1, 'the user is told so');
    assert.equal(v.store.has(key), true, 'kept until it is saved or discarded');
  });

  test(`${kind}: an editor with nothing unsaved leaves no draft`, async () => {
    const v = boot(kind);
    await v.open('saved text');
    v.endSession();
    assert.equal(v.store.size, 0);
    assert.equal(v.flushes(), 0);
    // Nor does a session that ends with no editor open.
    v.endSession();
    assert.equal(v.store.size, 0);
  });
}
