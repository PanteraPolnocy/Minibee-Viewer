// Tests for the page's own context menu (src/js/ui/context-menu.ts) on
// Android. A WebView there never lets a page read the clipboard, and a page
// that answers a long press in a text field keeps the system's bar - Paste,
// Select all, Autofill - from opening: a password copied in another app could
// not be pasted into the login form at all. So a press the system reports in
// a text field is left to the system there, and everything else is as it
// was. What the system then shows is its own and is seen on a device; what
// is held here is who answers which press.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule, englishOnlyI18n } from './load-module.mjs';

const words = englishOnlyI18n();
const CUT = words.t('menu.cut');
const COPY = words.t('common.copy');
const PASTE = words.t('menu.paste');
const SELECT_ALL = words.t('menu.selectAll');

// The module with a page around it that is just big enough: the menu's
// element, and the one listener that hears a contextmenu. `shell` is what
// the Android shell injects, or undefined for every other platform.
function load(shell) {
  const listeners = {};
  const items = [];
  const menu = {
    hidden: true,
    style: {},
    set innerHTML(_html) { items.length = 0; },
    appendChild: (node) => { items.push(node); },
    get childElementCount() { return items.length; },
    getBoundingClientRect: () => ({ width: 160, height: 120 }),
    contains: () => false
  };
  const doc = {
    body: {},
    getElementById: (id) => (id === 'edit-context-menu' ? menu : null),
    createElement: () => ({ addEventListener: () => {} }),
    addEventListener: () => {}
  };
  const win = {
    MinibeeAndroid: shell,
    innerWidth: 360,
    innerHeight: 640,
    getSelection: () => '',
    addEventListener: (type, fn) => { listeners[type] = fn; }
  };
  const BeeContextMenu = loadBeeModule('js/ui/context-menu.ts', 'BeeContextMenu', {
    window: win,
    document: doc,
    navigator: {}
  });
  BeeContextMenu.init();
  // A press on `target`: the system's own (trusted), or one the page made
  // itself, as the Menu key of a remote does.
  const press = (target, trusted) => {
    const e = {
      target,
      isTrusted: trusted,
      clientX: 40,
      clientY: 300,
      defaultPrevented: false,
      preventDefault() { this.defaultPrevented = true; }
    };
    listeners.contextmenu(e);
    return {
      taken: e.defaultPrevented,
      shown: !menu.hidden,
      labels: items.map((item) => item.textContent)
    };
  };
  return { press };
}

const input = (type) => ({ tagName: 'INPUT', type, value: '', selectionStart: 0, selectionEnd: 0, dataset: {}, parentElement: null });
const textarea = () => ({ tagName: 'TEXTAREA', value: '', selectionStart: 0, selectionEnd: 0, dataset: {}, parentElement: null });
const richText = () => ({ tagName: 'DIV', isContentEditable: true, dataset: {}, parentElement: null });
const chatLine = () => ({
  tagName: 'DIV',
  dataset: {},
  parentElement: null,
  closest: () => null,
  querySelector: () => null,
  getAttribute: () => null
});

const android = () => load({ updateState() {} });

test('off Android the menu answers in a text field, Paste and all', () => {
  const { press } = load(undefined);
  const got = press(input('password'), true);
  assert.equal(got.taken, true, 'the engine\'s own menu stays away');
  assert.equal(got.shown, true);
  assert.deepEqual(got.labels, [CUT, COPY, PASTE, SELECT_ALL]);
});

test('on Android a long press in a text field is the system\'s', () => {
  const fields = {
    password: input('password'),
    text: input('text'),
    search: input('search'),
    textarea: textarea(),
    'rich text': richText()
  };
  for (const [name, target] of Object.entries(fields)) {
    const got = android().press(target, true);
    assert.equal(got.taken, false, name + ': the press is not taken, so the system\'s bar opens');
    assert.equal(got.shown, false, name + ': and the page\'s menu stays shut');
  }
});

test('and it puts away a menu of the page that was open', () => {
  const { press } = android();
  assert.equal(press(chatLine(), true).shown, true, 'a menu is open');
  const got = press(input('text'), true);
  assert.equal(got.shown, false, 'two menus at once would be one too many');
  assert.deepEqual(got.labels, []);
});

test('a menu the page asks for itself still comes there, without Paste', () => {
  // The Menu key of a remote: a contextmenu event the page dispatches, which
  // the system knows nothing of - leaving it alone would show nothing at all.
  const got = android().press(input('text'), false);
  assert.equal(got.taken, true);
  assert.equal(got.shown, true);
  assert.deepEqual(got.labels, [CUT, COPY, SELECT_ALL], 'Paste needs a clipboard the page cannot read there');
});

test('everything that is not a text field keeps the page\'s menu on Android', () => {
  const got = android().press(chatLine(), true);
  assert.equal(got.taken, true);
  assert.equal(got.shown, true);
  assert.deepEqual(got.labels, [COPY]);
  // A field nothing can be typed into is not one the system would paste into.
  const locked = Object.assign(input('text'), { readOnly: true, closest: () => null, querySelector: () => null, getAttribute: () => null });
  assert.equal(android().press(locked, true).taken, true);
});
