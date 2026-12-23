// Tests for the Blocked list of the People tab in src/js/ui/buddies.ts
// (BeeBuddies).
//
// The grid's block list holds more than residents: objects, groups, and
// entries made by name alone, which have no id at all. The list shows every
// one of them with its kind, and takes each off the way the grid holds it: a
// resident by the name they log in under, an object or a group by its id with
// the name stored beside it, and a name by itself.
//
// The module is loaded as an IIFE with a fake document whose elements are
// created on demand, like the other frontend tests.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule, englishOnlyI18n } from './load-module.mjs';

const RUTH = '11111111-1111-1111-1111-111111111111';
const BOX = '22222222-2222-2222-2222-222222222222';
const GROUP = '33333333-3333-3333-3333-333333333333';
const CALLER = '44444444-4444-4444-4444-444444444444';

// The kinds of entry, as the grid numbers them.
const BY_NAME = 0;
const RESIDENT = 1;
const OBJECT = 2;
const GROUP_KIND = 3;

const entry = (id, name, type) => ({ id, name, type, flags: 0 });

// Just enough of an element for the list: children that an emptied innerHTML
// drops, and listeners a test can fire.
function makeElement(tag) {
  const handlers = {};
  let html = '';
  const el = {
    tagName: String(tag || 'div').toUpperCase(),
    type: '', value: '', checked: false, hidden: false, textContent: '', className: '',
    dataset: {}, style: {}, attrs: {}, children: [],
    classList: { toggle() {}, add() {}, remove() {}, contains() { return false; } },
    addEventListener(type, fn) { (handlers[type] = handlers[type] || []).push(fn); },
    fire(type) { (handlers[type] || []).forEach((fn) => fn({ target: el, stopPropagation() {} })); },
    setAttribute(name, value) { el.attrs[name] = String(value); },
    appendChild(child) { el.children.push(child); return child; },
    contains() { return false; },
    querySelectorAll() { return []; }
  };
  Object.defineProperty(el, 'innerHTML', {
    get() { return html; },
    set(value) { html = String(value); el.children.length = 0; }
  });
  return el;
}

// What a painted row says: its name, the line under it, and its buttons.
function rowOf(li) {
  const name = /class="entity-item__name">([^<]*)</.exec(li.innerHTML);
  const sub = /class="entity-item__sub">([^<]*)</.exec(li.innerHTML);
  const actions = li.children[0] ? li.children[0].children : [];
  return {
    name: name ? name[1] : null,
    kind: sub ? sub[1] : null,
    buttons: actions.map((button) => button.textContent)
  };
}

const RealUtils = loadBeeModule('js/utils.ts', 'BeeUtils', {
  window: {},
  document: { createElement: () => ({}) },
  navigator: {},
  localStorage: {}
});

// The module with everything around it stood in: a core that records what it
// was asked and can be made to turn it down, a name cache, and a document.
function load(options = {}) {
  const els = new Map();
  const tabs = ['friends', 'blocked'].map((name) => {
    const button = makeElement('button');
    button.dataset.peopleTab = name;
    return button;
  });
  const document = {
    getElementById(id) {
      if (!els.has(id)) els.set(id, makeElement('div'));
      return els.get(id);
    },
    createElement: (tag) => makeElement(tag),
    querySelectorAll: (selector) => (selector === '[data-people-tab]' ? tabs : []),
    addEventListener() {}
  };
  const calls = [];
  const toasts = [];
  const opened = [];
  const listeners = {};
  const menus = [];
  const onLanguage = [];
  const names = new Map(options.names || []);
  const profiles = new Map(options.profiles || []);
  const answer = { refusal: null };
  const english = englishOnlyI18n();
  let mark = '';
  const BeeBuddies = loadBeeModule('js/ui/buddies.ts', 'BeeBuddies', {
    document,
    window: {},
    navigator: {},
    BeeI18n: Object.assign({}, english, {
      t: (key, params) => mark + english.t(key, params),
      onChange(fn) { onLanguage.push(fn); return () => {}; }
    }),
    BeeUtils: Object.assign({}, RealUtils, {
      showToast(text, kind) { toasts.push([kind, text]); },
      debounce: (fn) => fn
    }),
    BeeState: { gridOnline: () => true, get: () => ({ buddies: [] }), on() {} },
    BeeTransport: {
      on(event, fn) { (listeners[event] = listeners[event] || []).push(fn); },
      getCachedName: (id) => names.get(id) || '',
      getCachedNameInfo: () => null
    },
    BeeBridge: {
      invoke(command, args) {
        calls.push(args === undefined ? [command] : [command, args]);
        return answer.refusal === null ? Promise.resolve({ ok: true }) : Promise.reject(answer.refusal);
      }
    },
    BeeProfile: { openAvatar(id) { opened.push(id); } },
    BeeProfiles: { getAvatarProfile: (id) => profiles.get(id) || null },
    BeeSettings: { get: () => false, set() {} },
    BeeNavigation: { isTabActive: () => true },
    BeeAvatarThumb: { refresh() {} },
    BeeContextMenu: { register(selector, fn) { menus.push({ selector, fn }); } }
  });
  BeeBuddies.init();

  const list = () => document.getElementById('blocked-list');
  const settle = () => new Promise((resolve) => setImmediate(resolve));
  // The row of that name - and of that kind, where two share a name.
  const find = (name, kind) => {
    const found = list().children.filter((li) => {
      const row = rowOf(li);
      return row.name === name && (kind === undefined || row.kind === kind);
    });
    assert.equal(found.length, 1, 'one row called ' + name + (kind === undefined ? '' : ' (' + kind + ')'));
    return found[0];
  };
  return {
    BeeBuddies, calls, toasts, opened, answer, find, settle,
    rows: () => list().children.map(rowOf),
    lines: () => list().children,
    // The grid says something: every listener of that event hears it.
    grid(event, data) { (listeners[event] || []).forEach((fn) => fn(data)); },
    // The user presses one of a row's buttons, and what follows runs out.
    async press(name, button, kind) {
      const pressed = find(name, kind).children[0].children.filter((b) => b.textContent === button);
      assert.equal(pressed.length, 1, name + ' has one button reading ' + button);
      pressed[0].fire('click');
      await settle();
    },
    // What a right click on a row adds to the menu.
    menu(li) {
      return menus.filter((m) => m.selector === '#blocked-list .entity-item').flatMap((m) => m.fn(li, li));
    },
    // The user types into the list's search box.
    search(text) {
      const box = document.getElementById('blocked-search');
      box.value = text;
      box.fire('input');
    },
    language(next) { mark = next || ''; onLanguage.forEach((fn) => fn()); }
  };
}

const WHOLE_LIST = [
  entry(RUTH, 'ruth.resident', RESIDENT),
  entry(BOX, 'noisy box', OBJECT),
  entry(GROUP, 'Loud Group', GROUP_KIND),
  entry('', 'Spam Cube', BY_NAME),
  entry(CALLER, 'Caller', 4)
];

test('the list shows every entry of the block list, each with its kind', () => {
  const page = load({ names: [[RUTH, 'Ruthie (ruth.resident)']] });
  page.grid('mute-list', { entries: WHOLE_LIST });
  assert.deepEqual(page.rows(), [
    // A kind the page does not know is listed all the same, without a line.
    { name: 'Caller', kind: null, buttons: ['Unblock'] },
    { name: 'Loud Group', kind: 'Group', buttons: ['Unblock'] },
    { name: 'noisy box', kind: 'Object', buttons: ['Unblock'] },
    // A resident goes by the name the cache has, and has a profile to open.
    { name: 'Ruthie (ruth.resident)', kind: 'Resident', buttons: ['Profile', 'Unblock'] },
    { name: 'Spam Cube', kind: 'By name', buttons: ['Unblock'] }
  ]);
});

test('only a resident is looked up in the name cache, and only their row carries an id for the menu', async () => {
  // A name the cache holds under an object's id is not that object's name.
  const page = load({ names: [[RUTH, 'Ruthie (ruth.resident)'], [BOX, 'Somebody Else'], ['', 'Nobody']] });
  page.grid('mute-list', { entries: WHOLE_LIST });
  assert.deepEqual(page.rows().map((row) => row.name),
    ['Caller', 'Loud Group', 'noisy box', 'Ruthie (ruth.resident)', 'Spam Cube']);
  // The generic menu reads the agent id for its profile and copy entries.
  assert.deepEqual(page.lines().map((li) => li.dataset.agentId || ''), ['', '', '', RUTH, '']);
  assert.deepEqual(page.lines().map((li) => li.dataset.label || ''), ['', '', '', 'Ruthie (ruth.resident)', '']);
  await page.press('Ruthie (ruth.resident)', 'Profile');
  assert.deepEqual(page.opened, [RUTH]);
  assert.deepEqual(page.calls, [], 'a profile opened is nothing sent');
});

test('a resident without a name anywhere is listed by their id', () => {
  const page = load();
  page.grid('mute-list', { entries: [entry(RUTH, '', RESIDENT)] });
  assert.deepEqual(page.rows(), [{ name: RUTH, kind: 'Resident', buttons: ['Profile', 'Unblock'] }]);
});

test('an entry without an id is a name, whatever kind it says it is', async () => {
  const page = load({ names: [['', 'Nobody']] });
  page.grid('mute-list', { entries: [entry('', 'Half An Id', RESIDENT), entry('', 'Ghost Box', OBJECT)] });
  assert.deepEqual(page.rows(), [
    { name: 'Ghost Box', kind: 'By name', buttons: ['Unblock'] },
    { name: 'Half An Id', kind: 'By name', buttons: ['Unblock'] }
  ]);
  assert.deepEqual(page.lines().map((li) => 'agentId' in li.dataset), [false, false]);
  await page.press('Half An Id', 'Unblock');
  assert.deepEqual(page.calls, [['sl_unblock_name', { name: 'Half An Id' }]]);
  assert.deepEqual(page.rows().map((row) => row.name), ['Ghost Box']);
});

test('a name is shown as text, whatever it is made of', () => {
  // An object's name is anybody's to choose.
  const page = load();
  page.grid('mute-list', { entries: [entry('', '<img src=x onerror=alert(1)>', BY_NAME), entry(BOX, 'A & "B"', OBJECT)] });
  const html = page.lines().map((li) => li.innerHTML).join('');
  assert.ok(!html.includes('<img'), 'no markup of the name reaches the page');
  assert.ok(html.includes('&lt;img src=x onerror=alert(1)&gt;'));
  assert.ok(html.includes('A &amp; &quot;B&quot;'));
});

test('Unblock takes each entry off the way the grid holds it', async () => {
  const page = load({ names: [[RUTH, 'Ruthie (ruth.resident)']] });
  page.grid('mute-list', {
    entries: [
      entry(RUTH, 'Ruth Resident', RESIDENT),
      entry(BOX, 'Vendor (v2)', OBJECT),
      entry(GROUP, 'Loud Group', GROUP_KIND),
      entry('', 'Spam Cube (old)', BY_NAME),
      entry(CALLER, '', 4)
    ]
  });

  // A name by itself: there is no id to send.
  await page.press('Spam Cube (old)', 'Unblock');
  assert.deepEqual(page.calls.pop(), ['sl_unblock_name', { name: 'Spam Cube (old)' }]);
  assert.deepEqual(page.toasts.pop(), ['success', 'Unblocked Spam Cube (old).']);
  assert.deepEqual(page.rows().map((row) => row.name), [CALLER, 'Loud Group', 'Ruthie (ruth.resident)', 'Vendor (v2)']);

  // An object by its id, with the name as it is stored: what stands in
  // brackets is part of it, not a login name to peel out.
  await page.press('Vendor (v2)', 'Unblock');
  assert.deepEqual(page.calls.pop(), ['sl_unblock_agent', { agentId: BOX, name: 'Vendor (v2)' }]);
  assert.deepEqual(page.toasts.pop(), ['success', 'Unblocked Vendor (v2).']);

  await page.press('Loud Group', 'Unblock');
  assert.deepEqual(page.calls.pop(), ['sl_unblock_agent', { agentId: GROUP, name: 'Loud Group' }]);

  // An entry of a kind unknown here, and without a name: by its id still.
  await page.press(CALLER, 'Unblock');
  assert.deepEqual(page.calls.pop(), ['sl_unblock_agent', { agentId: CALLER, name: '' }]);
  assert.deepEqual(page.toasts.pop(), ['success', 'Unblocked ' + CALLER + '.']);

  // A resident under the name they log in with, as an unblock from their
  // profile sends it.
  await page.press('Ruthie (ruth.resident)', 'Unblock');
  assert.deepEqual(page.calls.pop(), ['sl_unblock_agent', { agentId: RUTH, name: 'ruth.resident' }]);
  assert.deepEqual(page.toasts.pop(), ['success', 'Unblocked Ruthie (ruth.resident).']);

  assert.deepEqual(page.calls, [], 'one request for each, and none besides');
  assert.deepEqual(page.rows(), [{ name: null, kind: 'You have not blocked anyone.', buttons: [] }]);
});

test('entries that share a name are told apart', async () => {
  const page = load();
  page.grid('mute-list', {
    entries: [
      entry('', 'Old Name', BY_NAME), entry(RUTH, 'Old Name', RESIDENT), entry(BOX, 'Old Name', OBJECT),
      entry('', 'Other Name', BY_NAME)
    ]
  });
  const kinds = () => page.rows().map((row) => row.name + ': ' + row.kind);
  assert.deepEqual(kinds(), ['Old Name: By name', 'Old Name: Resident', 'Old Name: Object', 'Other Name: By name']);

  await page.press('Old Name', 'Unblock', 'By name');
  assert.deepEqual(page.calls.pop(), ['sl_unblock_name', { name: 'Old Name' }]);
  assert.deepEqual(kinds(), ['Old Name: Resident', 'Old Name: Object', 'Other Name: By name'],
    'the name is off: those who bear it stay, and so does any other name');

  await page.press('Old Name', 'Unblock', 'Object');
  assert.deepEqual(page.calls.pop(), ['sl_unblock_agent', { agentId: BOX, name: 'Old Name' }]);
  assert.deepEqual(kinds(), ['Old Name: Resident', 'Other Name: By name']);
  assert.equal(page.BeeBuddies.isBlocked(RUTH), true);
});

test('an id is the same entry however it is spelled', async () => {
  const page = load();
  const lettered = 'abcdef00-1111-2222-3333-444444444444';
  page.grid('mute-list', { entries: [entry(lettered.toUpperCase(), 'Box', OBJECT), entry(lettered, 'Box again', OBJECT)] });
  await page.press('Box', 'Unblock');
  assert.deepEqual(page.rows(), [{ name: null, kind: 'You have not blocked anyone.', buttons: [] }]);
});

test('a removal the core turns down leaves the row and says so', async () => {
  const page = load();
  page.grid('mute-list', { entries: WHOLE_LIST });
  const before = page.rows();

  // With the core's own words where it has some.
  page.answer.refusal = 'The grid said no.';
  await page.press('Spam Cube', 'Unblock');
  assert.deepEqual(page.toasts.pop(), ['warning', 'The grid said no.']);

  // And the page's where it has none: a resident is "that resident", and
  // nothing else is called one.
  page.answer.refusal = new Error('');
  await page.press('Spam Cube', 'Unblock');
  assert.deepEqual(page.toasts.pop(), ['warning', 'Could not remove that block.']);
  await page.press('noisy box', 'Unblock');
  assert.deepEqual(page.toasts.pop(), ['warning', 'Could not remove that block.']);
  await page.press('ruth.resident', 'Unblock');
  assert.deepEqual(page.toasts.pop(), ['warning', 'Could not unblock that resident.']);

  assert.deepEqual(page.rows(), before);
  assert.equal(page.BeeBuddies.isBlocked(RUTH), true);
});

test('a right click offers the unblock on a row of any kind, and nothing on a line that is no entry', async () => {
  const page = load();
  page.grid('mute-list', { entries: WHOLE_LIST });
  for (const [name, sent] of [
    ['Spam Cube', ['sl_unblock_name', { name: 'Spam Cube' }]],
    ['noisy box', ['sl_unblock_agent', { agentId: BOX, name: 'noisy box' }]],
    ['ruth.resident', ['sl_unblock_agent', { agentId: RUTH, name: 'ruth.resident' }]]
  ]) {
    const offered = page.menu(page.find(name));
    assert.deepEqual(offered.map((item) => item.label), ['Unblock'], name);
    offered[0].action();
    await page.settle();
    assert.deepEqual(page.calls.pop(), sent);
    assert.ok(!page.rows().some((row) => row.name === name), name + ' is off the list');
  }
  // The line that says the list is empty is a line of the list too.
  page.grid('mute-list', { entries: [] });
  assert.equal(page.lines().length, 1);
  assert.deepEqual(page.menu(page.lines()[0]), []);
});

test('a row is found again by its place among those on screen', async () => {
  const page = load();
  page.grid('mute-list', { entries: WHOLE_LIST });
  page.search('  SPAM ');
  assert.deepEqual(page.rows(), [{ name: 'Spam Cube', kind: 'By name', buttons: ['Unblock'] }]);
  // The one row left is the first on screen and the fourth of the list.
  page.menu(page.lines()[0])[0].action();
  await page.settle();
  assert.deepEqual(page.calls.pop(), ['sl_unblock_name', { name: 'Spam Cube' }]);
  assert.deepEqual(page.rows(), [{ name: null, kind: 'Nobody blocked matches your filter.', buttons: [] }]);
  page.search('');
  assert.deepEqual(page.rows().map((row) => row.name), ['Caller', 'Loud Group', 'noisy box', 'ruth.resident']);
  // Entries of every kind are found by their names.
  page.search('o');
  assert.deepEqual(page.rows().map((row) => row.name), ['Loud Group', 'noisy box']);
});

test('only an id answers whether somebody is blocked', async () => {
  const page = load();
  page.grid('mute-list', { entries: [entry('', 'Spam Cube', BY_NAME)] });
  assert.equal(page.BeeBuddies.isBlocked(RUTH), false);
  assert.equal(page.BeeBuddies.isBlocked(''), false, 'no id is nobody, whatever names are on the list');
  assert.equal(page.BeeBuddies.isBlocked(undefined), false);

  // A block made here is a resident's, and its row says so.
  assert.equal(await page.BeeBuddies.block(RUTH, 'Ruthie (ruth.resident)'), true);
  assert.deepEqual(page.calls.pop(), ['sl_block_agent', { agentId: RUTH, name: 'ruth.resident' }]);
  assert.equal(page.BeeBuddies.isBlocked(RUTH.toUpperCase()), true);
  assert.deepEqual(page.rows(), [
    { name: 'ruth.resident', kind: 'Resident', buttons: ['Profile', 'Unblock'] },
    { name: 'Spam Cube', kind: 'By name', buttons: ['Unblock'] }
  ]);

  // Unblocked from their profile, they leave the list and the name stays.
  assert.equal(await page.BeeBuddies.unblock(RUTH, 'Ruthie (ruth.resident)'), true);
  assert.equal(page.BeeBuddies.isBlocked(RUTH), false);
  assert.deepEqual(page.rows(), [{ name: 'Spam Cube', kind: 'By name', buttons: ['Unblock'] }]);
});

test('a list the region will not send, or one that is no list, shows as empty', () => {
  const page = load();
  page.grid('mute-list', { entries: WHOLE_LIST });
  page.grid('mute-list', { entries: [], error: 'refused', errorKey: 'buddies.blockListRefused', errorArgs: {} });
  assert.deepEqual(page.toasts.pop(), ['warning', 'The region refused to send the block list.']);
  assert.deepEqual(page.rows(), [{ name: null, kind: 'You have not blocked anyone.', buttons: [] }]);

  for (const junk of [null, {}, { entries: 'none' }, { people: WHOLE_LIST }]) {
    page.grid('mute-list', { entries: WHOLE_LIST });
    assert.equal(page.rows().length, 5);
    page.grid('mute-list', junk);
    assert.deepEqual(page.rows(), [{ name: null, kind: 'You have not blocked anyone.', buttons: [] }]);
  }
});

test('a language switch repaints the kinds in the new words', () => {
  const page = load();
  page.grid('mute-list', { entries: [entry('', 'Spam Cube', BY_NAME), entry(BOX, 'Box', OBJECT)] });
  page.language('~');
  assert.deepEqual(page.rows(), [
    { name: 'Box', kind: '~Object', buttons: ['~Unblock'] },
    { name: 'Spam Cube', kind: '~By name', buttons: ['~Unblock'] }
  ]);
});
