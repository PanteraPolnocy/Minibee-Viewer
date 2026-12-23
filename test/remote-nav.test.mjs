// Unit tests for the television-remote navigation in src/js/ui/remote-nav.ts
// (BeeRemoteNav). The part that decides where an arrow press goes is plain
// arithmetic on boxes, so it is tested here on the viewer's real layouts
// drawn as numbers; the last test holds the module's list of click-only
// elements against the stylesheet, so nothing clickable can be added
// without deciding how the pad reaches it.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { loadBeeModule } from './load-module.mjs';

const SRC = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src');

function load(shell) {
  const listeners = {};
  // The listeners registered for the capture phase, which hear a key before
  // the field it was pressed in.
  const capturing = {};
  const classes = new Set();
  // Timers are kept, not run: a test lets the ones of a given delay fire.
  const timers = [];
  const win = {
    MinibeeAndroid: shell,
    setTimeout: (fn, ms) => { timers.push({ fn, ms: ms || 0 }); return timers.length; },
    innerWidth: 960,
    innerHeight: 540
  };
  const doc = {
    documentElement: { classList: { add: (c) => classes.add(c) } },
    addEventListener: (type, fn, capture) => { (capture ? capturing : listeners)[type] = fn; },
    body: {},
    activeElement: null
  };
  // A click the module makes itself, kept as what it was made of.
  class MouseEvent {
    constructor(type, init) { this.type = type; this.init = init; }
  }
  const BeeRemoteNav = loadBeeModule('js/ui/remote-nav.ts', 'BeeRemoteNav', {
    window: win,
    document: doc,
    MouseEvent,
    BeeState: { on: () => {} },
    BeeUtils: { showToast: () => {}, storageGet: (_key, fallback) => fallback, storageSet: () => {} },
    BeeNavigation: { switchTab: () => {} }
  });
  const runTimers = (ms) => {
    const due = timers.filter((timer) => timer.ms === ms);
    due.forEach((timer) => timers.splice(timers.indexOf(timer), 1));
    due.forEach((timer) => timer.fn());
  };
  return { BeeRemoteNav, listeners, capturing, classes, doc, runTimers };
}

const { BeeRemoteNav } = load(undefined);
const box = (left, top, width, height) => ({ left, top, right: left + width, bottom: top + height });

// pickTarget by name, so a failure reads as a place rather than an index.
function go(from, places, dir) {
  const names = Object.keys(places).filter((name) => places[name] !== from);
  const i = BeeRemoteNav.pickTarget(from, names.map((name) => places[name]), dir);
  return i === -1 ? null : names[i];
}

// The wide layout: tabs down the left edge, the top bar across, a panel
// with a list of rows (an open button and a close button each) and a
// composer under it.
const wide = {
  navChat: box(0, 58, 88, 60),
  navIm: box(0, 118, 88, 60),
  navRadar: box(0, 418, 88, 60),
  topLocation: box(700, 10, 36, 36),
  topLogout: box(910, 10, 36, 36),
  subPeople: box(100, 66, 180, 34),
  subGroups: box(286, 66, 180, 34),
  row1Open: box(100, 110, 330, 64),
  row1Close: box(434, 126, 32, 32),
  row2Open: box(100, 176, 330, 64),
  row2Close: box(434, 192, 32, 32),
  composer: box(480, 490, 380, 40),
  send: box(866, 490, 80, 40)
};

test('up and down step through a column', () => {
  assert.equal(go(wide.navChat, wide, 'down'), 'navIm');
  assert.equal(go(wide.navIm, wide, 'up'), 'navChat');
  assert.equal(go(wide.row1Open, wide, 'down'), 'row2Open');
  assert.equal(go(wide.row2Open, wide, 'up'), 'row1Open');
  // A row's close button leads to the next row's close button, not across.
  assert.equal(go(wide.row1Close, wide, 'down'), 'row2Close');
  assert.equal(go(wide.subPeople, wide, 'down'), 'row1Open');
});

test('left and right stay in the row', () => {
  assert.equal(go(wide.row1Open, wide, 'right'), 'row1Close');
  assert.equal(go(wide.row1Close, wide, 'left'), 'row1Open');
  assert.equal(go(wide.subPeople, wide, 'right'), 'subGroups');
  assert.equal(go(wide.composer, wide, 'right'), 'send');
  assert.equal(go(wide.send, wide, 'left'), 'composer');
  // From the list back to the tabs, at the height the focus is at.
  assert.equal(go(wide.row1Open, wide, 'left'), 'navIm');
  assert.equal(go(wide.navIm, wide, 'right'), 'row1Open');
});

test('a sliver in common is not a row in common', () => {
  // The Chat tab and the top bar overlap by a few pixels of height. Going
  // right from the tab must reach the panel beside it, not a button at the
  // far end of the top bar.
  assert.equal(go(wide.navChat, wide, 'right'), 'subPeople');
  // With nothing level with the tab, the nearest thing in the panel wins
  // over anything far along the top bar.
  const sparse = { navChat: wide.navChat, topLogout: wide.topLogout, composer: wide.composer };
  assert.equal(go(sparse.navChat, sparse, 'right'), 'composer');
});

test('straight ahead beats a little nearer but off to the side', () => {
  const places = {
    from: box(100, 100, 100, 30),
    below: box(100, 150, 100, 30),      // straight down, 20 away
    beside: box(260, 140, 100, 30)      // 10 down, but well to the right
  };
  assert.equal(go(places.from, places, 'down'), 'below');
  // Row by row, though: a whole row nearer wins over something straight
  // down but far off - "down" means the next line, not the same column.
  const rows = {
    from: box(100, 100, 100, 30),
    nextRow: box(260, 140, 100, 30),
    farBelow: box(100, 300, 100, 30)
  };
  assert.equal(go(rows.from, rows, 'down'), 'nextRow');
  // A wide field directly underneath is nearer than a small button further on,
  // however far apart their centres are.
  const form = {
    from: box(700, 100, 60, 30),
    field: box(100, 140, 700, 40),
    button: box(700, 230, 60, 30)
  };
  assert.equal(go(form.from, form, 'down'), 'field');
});

test('up and down, the beam only wins while it is the nearer', () => {
  // From a top-bar button, the list just underneath (a little to the left)
  // is where "down" goes - not a button in the same column at the bottom.
  const places = {
    top: box(910, 10, 36, 36),
    list: box(480, 60, 400, 300),
    send: box(900, 490, 46, 40)
  };
  assert.equal(go(places.top, places, 'down'), 'list');
});

test('nothing that way is nothing', () => {
  assert.equal(go(wide.topLogout, wide, 'right'), null);
  assert.equal(go(wide.navChat, wide, 'left'), null);
  assert.equal(go(wide.send, wide, 'down'), null);
  assert.equal(BeeRemoteNav.pickTarget(wide.navChat, [], 'down'), -1);
  // Something that merely overlaps the origin is not "further that way".
  const overlapping = { from: box(100, 100, 200, 40), inside: box(120, 110, 40, 20) };
  assert.equal(go(overlapping.from, overlapping, 'right'), null);
  assert.equal(go(overlapping.from, overlapping, 'down'), null);
});

test('the narrow layout: tabs along the bottom', () => {
  const narrow = {
    row: box(0, 120, 360, 64),
    composer: box(8, 560, 270, 40),
    send: box(286, 560, 66, 40),
    navChat: box(0, 610, 56, 50),
    navIm: box(56, 610, 56, 50),
    navEvents: box(168, 610, 56, 50)
  };
  // Several tabs lie under the wide field: the one under its middle.
  assert.equal(go(narrow.composer, narrow, 'down'), 'navEvents');
  assert.equal(go(narrow.send, narrow, 'down'), 'navEvents');
  assert.equal(go(narrow.row, narrow, 'down'), 'composer');
  assert.equal(go(narrow.navChat, narrow, 'right'), 'navIm');
  assert.equal(go(narrow.navIm, narrow, 'up'), 'composer');
  assert.equal(go(narrow.composer, narrow, 'up'), 'row');
});

test('a lost focus is picked up where it was', () => {
  const boxes = [wide.row1Open, wide.row2Open, wide.composer];
  // The row was redrawn in place: the stop on the same spot.
  assert.equal(BeeRemoteNav.nearestBox(box(100, 176, 330, 64), boxes), 1);
  // The list shrank: the nearest one left.
  assert.equal(BeeRemoteNav.nearestBox(box(100, 250, 330, 64), boxes), 1);
  assert.equal(BeeRemoteNav.nearestBox(box(500, 470, 100, 20), boxes), 2);
  assert.equal(BeeRemoteNav.nearestBox(box(0, 0, 10, 10), []), -1);
});

test('the pad is off unless the shell reports a television', () => {
  const none = load(undefined);
  none.BeeRemoteNav.init();
  assert.equal(none.BeeRemoteNav.isEnabled(), false);

  const phone = load({ updateState: () => {}, isTelevision: () => false });
  phone.BeeRemoteNav.init();
  assert.equal(phone.BeeRemoteNav.isEnabled(), false);
  assert.equal(phone.classes.has('remote-nav'), false);
  assert.equal(phone.listeners.keydown, undefined, 'a phone\'s arrow keys are left alone');
  assert.equal(phone.BeeRemoteNav.back(), false);

  const old = load({ updateState: () => {} });
  old.BeeRemoteNav.init();
  assert.equal(old.BeeRemoteNav.isEnabled(), false, 'a shell that cannot say stays as it was');

  const tv = load({ updateState: () => {}, isTelevision: () => true });
  tv.BeeRemoteNav.init();
  assert.equal(tv.BeeRemoteNav.isEnabled(), true);
  assert.ok(tv.classes.has('remote-nav'), 'the heavy focus ring is switched on with it');
  assert.equal(typeof tv.listeners.keydown, 'function');

  const broken = load({ updateState: () => {}, isTelevision: () => { throw new Error('gone'); } });
  broken.BeeRemoteNav.init();
  assert.equal(broken.BeeRemoteNav.isEnabled(), false);
});

// --- the on-screen keyboard ---
//
// Over a text field the pad's centre key never reaches the page: the WebView
// keeps both halves of the press and raises the keyboard when the key is let
// go - unless the field says, at that moment, that it wants none. So what is
// held here is that a field the pad passed over can still have a keyboard,
// and that the page learns of the press from the shell.

const QUIET = 'data-remote-keyboard';

function television() {
  const env = load({ updateState: () => {}, isTelevision: () => true });
  env.BeeRemoteNav.init();
  return env;
}

// A text field as the module sees one: its attributes, and a focus that
// tells the page's listeners the way a browser does.
function textField(env, attrs = {}) {
  const held = new Map(Object.entries(attrs));
  const el = {
    tagName: 'INPUT',
    type: 'text',
    readOnly: false,
    isContentEditable: false,
    blurs: 0,
    getAttribute: (name) => (held.has(name) ? held.get(name) : null),
    setAttribute: (name, value) => { held.set(name, String(value)); },
    removeAttribute: (name) => { held.delete(name); },
    hasAttribute: (name) => held.has(name),
    getBoundingClientRect: () => ({ left: 100, top: 100, right: 300, bottom: 130 }),
    focus() {
      env.doc.activeElement = el;
      env.listeners.focusin({ target: el });
    },
    blur() { el.blurs++; }
  };
  return el;
}

function keyPress(key) {
  return {
    key,
    keyCode: key === 'Enter' ? 13 : 0,
    isComposing: false,
    shiftKey: false,
    altKey: false,
    ctrlKey: false,
    metaKey: false,
    defaultPrevented: false,
    preventDefault() { this.defaultPrevented = true; },
    stopPropagation() {}
  };
}

test('a text field the pad passes over is hushed for the moment of the focus only', () => {
  const env = television();
  const plain = textField(env, { [QUIET]: '1' });
  plain.focus();
  assert.equal(plain.getAttribute('inputmode'), 'none', 'the focus itself raises no keyboard');
  env.runTimers(0);
  assert.equal(plain.hasAttribute('inputmode'), false,
    'and the field can have one again: a field left saying "none" gets no keyboard from Select either');

  const digits = textField(env, { [QUIET]: '1', inputmode: 'numeric' });
  digits.focus();
  digits.focus();
  assert.equal(digits.getAttribute('inputmode'), 'none');
  env.runTimers(0);
  assert.equal(digits.getAttribute('inputmode'), 'numeric', 'its own inputmode comes back, not the borrowed one');

  const own = textField(env);
  own.focus();
  assert.equal(own.hasAttribute('inputmode'), false, 'a field the page focused itself is left alone');
});

test('Select let go over a text field, as the shell reports it, asks for the keyboard', () => {
  const env = television();
  const field = textField(env, { [QUIET]: '1' });
  field.focus();
  env.runTimers(0);
  assert.equal(env.BeeRemoteNav.selectReleased(), 'keyboard');
  assert.equal(field.hasAttribute(QUIET), false, 'the field has asked now');
  assert.equal(field.blurs, 0, 'and was not blurred, which would put down the keyboard the WebView raised');
  assert.equal(env.BeeRemoteNav.selectReleased(), 'keyboard', 'Select again, after Back closed the keyboard, asks again');

  // The keyboard's own Done arrives as an Enter the page does hear.
  const done = keyPress('Enter');
  env.capturing.keydown(done);
  assert.equal(done.defaultPrevented, false, 'Done is the field\'s, not taken for a first Select');
  env.listeners.keydown(done);
  env.runTimers(0);
  assert.equal(field.hasAttribute(QUIET), true, 'once the field has taken it, the next Select asks afresh');
  assert.equal(env.BeeRemoteNav.selectReleased(), 'keyboard');

  env.doc.activeElement = { tagName: 'BUTTON', isContentEditable: false, hasAttribute: () => false };
  assert.equal(env.BeeRemoteNav.selectReleased(), '', 'nothing to ask for on a button');

  const own = textField(env);
  own.focus();
  assert.equal(env.BeeRemoteNav.selectReleased(), '', 'a field the page focused itself is the WebView\'s business alone');

  const phone = load({ updateState: () => {}, isTelevision: () => false });
  phone.BeeRemoteNav.init();
  phone.doc.activeElement = textField(phone, { [QUIET]: '1' });
  assert.equal(phone.BeeRemoteNav.selectReleased(), '', 'and off a television nothing answers');
});

test('where the page does hear Select on a text field, the first press asks for the keyboard and goes no further', () => {
  const env = television();
  const field = textField(env, { [QUIET]: '1' });
  field.focus();
  env.runTimers(0);

  const first = keyPress('Enter');
  env.capturing.keydown(first);
  assert.equal(first.defaultPrevented, true, 'a composer would have taken it for "send"');
  assert.equal(field.hasAttribute(QUIET), false);
  assert.equal(field.blurs, 1, 'focused again inside the press, which is what raises the keyboard there');
  assert.equal(field.hasAttribute('inputmode'), false);
  assert.equal(env.BeeRemoteNav.selectReleased(), 'keyboard', 'the shell, told of the same press, agrees');

  const second = keyPress('Enter');
  env.capturing.keydown(second);
  assert.equal(second.defaultPrevented, false, 'after that Enter is the field\'s own');
});

test('typing that reaches a field which never asked for the keyboard wakes it', () => {
  const env = television();
  const field = textField(env, { [QUIET]: '1' });
  field.focus();
  env.runTimers(0);
  env.capturing.input({ target: field });
  assert.equal(field.hasAttribute(QUIET), false);
  const enter = keyPress('Enter');
  env.capturing.keydown(enter);
  assert.equal(enter.defaultPrevented, false, 'its Enter sends; it is not taken for a first Select');
});

// --- the centre key under another name ---
//
// A button, a link and a row of the object list hear Enter by themselves. A
// pad whose centre key arrives as "Select", or only as key code 23, presses
// none of them: for those the module makes the click.

test('the centre key under another name is a click on what hears only Enter by itself', () => {
  const env = television();
  const clicks = [];
  const stop = (tagName, attrs = {}) => ({
    tagName,
    isContentEditable: false,
    getAttribute: (name) => (name in attrs ? attrs[name] : null),
    hasAttribute: (name) => name in attrs,
    getBoundingClientRect: () => ({ left: 100, top: 200, right: 500, bottom: 228 }),
    dispatchEvent: (event) => { clicks.push(event); return true; }
  });
  const press = (el, key, keyCode) => {
    env.doc.activeElement = el;
    const e = keyPress(key);
    if (keyCode) e.keyCode = keyCode;
    env.listeners.keydown(e);
    return e;
  };

  // A row of the object list, which opens its menu on Enter by itself.
  const row = stop('DIV', { role: 'row', tabindex: '0' });
  assert.equal(press(row, 'Enter').defaultPrevented, false, 'Enter is the row\'s own');
  assert.equal(clicks.length, 0);
  assert.equal(press(row, 'Select').defaultPrevented, true);
  assert.equal(clicks.length, 1, 'it used to be left unpressed');
  assert.equal(clicks[0].type, 'click');
  assert.deepEqual([clicks[0].init.clientX, clicks[0].init.clientY], [124, 214], 'where the row is, for a menu that opens at the pointer');
  assert.equal(press(row, 'Unidentified', 23).defaultPrevented, true, 'the key code alone says it too');
  assert.equal(clicks.length, 2);

  // A button, the same.
  const button = stop('BUTTON');
  assert.equal(press(button, 'Enter').defaultPrevented, false);
  assert.equal(press(button, 'Select').defaultPrevented, true);
  assert.equal(clicks.length, 3);

  // A stretch of text the page made focusable only scrolls: nothing to press.
  const text = stop('DIV', { tabindex: '0' });
  assert.equal(press(text, 'Select').defaultPrevented, false);
  assert.equal(clicks.length, 3);
  // And any other key is nobody's click.
  assert.equal(press(row, 'a').defaultPrevented, false);
  assert.equal(clicks.length, 3);
});

test('the shell reports the centre key by the name the page answers to', () => {
  const shell = fs.readFileSync(path.join(SRC, '..', 'src-tauri', 'gen', 'android', 'app', 'src', 'main',
    'java', 'com', 'pantera', 'minibee_viewer', 'MainActivity.kt'), 'utf8');
  assert.match(shell, /KEYCODE_DPAD_CENTER/);
  assert.match(shell, /BeeRemoteNav\.selectReleased\(\)/);
  assert.equal(typeof BeeRemoteNav.selectReleased, 'function');
});

// Every selector the stylesheet gives a pointer cursor is something a
// finger can press. Each has to be within the pad's reach: either a control
// the browser focuses by itself (listed here, by what the code creates), or
// an element in the module's click-only list.
const NATIVE = [
  '.btn', '.icon-btn', '.top-bar__name--interactive:not(:disabled)', 'button.bee-menu__value--action',
  '.composer__volume', '.im-new-btn', '.im-subtab', '.im-roster__name-btn', '.im-roster__mute',
  '.im-thread__name', '.im-tab-link', '.im-session__open', '.dest-feedbar__item',
  '.dest-card__link', '.dest-slurl-link', '.events-subtab', '.land-tab', '.bottom-nav__item',
  '.objects-sort', '.objects-expand', '.objects-range', '.objects-mode__btn', '.news-item__head', '.settings-tab',
  '.settings-link', '.chat-link', '.map-pan-btn', '.map-landmark', '.context-menu button',
  '.search-kind', '.search-result__toggle', 'button.status-chip--balance', '.buy-currency__link',
  '.profile-tab', '.group-notices__item', 'button.profile-uuid--menu', '.profile-split__item',
  '.profile-link', '.profile-inline-link', '.scripts-list__item', '.script-signature__toggle',
  '.script-complete__item', '.script-diag', '.chat-radar__item', '.script-dialog__ignore--link',
  '.script-dialog__object--link', '.log-reader__line--hit', '.settings-cat',
  // A read-only field that opens a profile: focusable, clicked by Select.
  '.land-field--profile',
  // Labels around a real checkbox, which is what takes the focus.
  '.toggle', '.conference-picker__row',
  // Every checkbox is drawn by the stylesheet, as a box or as a switch, and
  // a settings row is the label of its switch.
  'input[type="checkbox"]', '.settings-control--toggle',
  // Made focusable by the code that builds it (tabindex and its own keys).
  '.objects-row--item',
  // Wrappers whose click only repeats a button inside them.
  '.top-bar__identity--interactive', '.objects-cell--expandable'
];
// Click-only elements, as the stylesheet names them -> what in the module's
// list covers them.
const CLICK_ONLY = {
  '.entity-item': 'li.entity-item',
  '.entity-item__body--clickable': '.entity-item__body--clickable',
  '.msg__name--link': '.msg__name--link'
};

test('everything with a pointer cursor is within the pad\'s reach', () => {
  const css = fs.readFileSync(path.join(SRC, 'app.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
  const pointers = [];
  for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if (!/cursor:\s*pointer/.test(m[2])) continue;
    m[1].split(',').forEach((s) => pointers.push(s.trim().replace(/\s+/g, ' ')));
  }
  assert.ok(pointers.length > 40, 'the stylesheet was read');
  const clickable = BeeRemoteNav.selectors.clickable.split(',').map((s) => s.trim());
  const unknown = pointers.filter((selector) => {
    if (NATIVE.includes(selector)) return false;
    return !(selector in CLICK_ONLY && clickable.includes(CLICK_ONLY[selector]));
  });
  assert.deepEqual(unknown, [],
    'new clickable styles: list each under NATIVE (a real control) or add it to CLICKABLE in remote-nav.ts');
  // And the lists here hold nothing the stylesheet has dropped.
  const stale = NATIVE.concat(Object.keys(CLICK_ONLY)).filter((s) => !pointers.includes(s));
  assert.deepEqual(stale, []);
});
