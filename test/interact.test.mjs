// The Interactions panel's list (src/js/ui/interact.ts): what a Load puts in
// it, what the line over it says, what is left of it once the session or the
// region it was read in is gone, and what it hands the picture that can stand
// in its place.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { loadBeeModule, englishOnlyI18n } from './load-module.mjs';

const i18n = englishOnlyI18n();
const tick = () => new Promise((resolve) => setImmediate(resolve));

// As much of a document as the panel's code touches.
class FakeNode {
  constructor(tag) {
    this.tagName = String(tag || '').toUpperCase();
    this.children = [];
    this.parent = null;
    this.listeners = {};
    this.dataset = {};
    this.attributes = {};
    this.className = '';
    this.own = '';
    this.html = '';
    this.id = '';
    this.value = '';
    this.checked = false;
    this.hidden = false;
    this.disabled = false;
    this.open = false;
    this.style = {};
    const node = this;
    const names = () => node.className.split(/\s+/).filter(Boolean);
    this.classList = {
      contains: (name) => names().includes(name),
      add: (name) => { if (!names().includes(name)) node.className = names().concat(name).join(' '); },
      toggle: (name, on) => {
        const want = on === undefined ? !names().includes(name) : !!on;
        node.className = names().filter((c) => c !== name).concat(want ? [name] : []).join(' ');
      }
    };
  }
  get textContent() {
    return this.children.length ? this.children.map((c) => c.textContent).join('') : this.own;
  }
  set textContent(value) { this.clear(); this.own = String(value); }
  get innerHTML() { return this.html; }
  set innerHTML(value) { this.clear(); this.html = String(value); }
  clear() {
    this.children.forEach((c) => { c.parent = null; });
    this.children = [];
    this.own = '';
    this.html = '';
  }
  appendChild(child) { child.parent = this; this.children.push(child); return child; }
  addEventListener(type, fn) { (this.listeners[type] = this.listeners[type] || []).push(fn); }
  setAttribute(name, value) { this.attributes[name] = String(value); }
  getAttribute(name) { return name in this.attributes ? this.attributes[name] : null; }
  closest() { return null; }
  close() { this.open = false; }
  showModal() { this.open = true; }
  getBoundingClientRect() { return { left: 0, top: 0, width: 120, height: 200 }; }
  fire(type, extra) {
    const event = Object.assign({ target: this, preventDefault() {}, stopPropagation() {} }, extra || {});
    (this.listeners[type] || []).forEach((fn) => fn(event));
  }
  click() { this.fire('click'); }
  rows() { return this.children.filter((c) => c.classList.contains('objects-row')); }
}

function root(n, extra) {
  return Object.assign({
    localId: 100 + n,
    id: '00000000-0000-0000-0000-00000000000' + n,
    name: 'Object ' + n,
    ownerId: '',
    creatorId: '',
    distance: n * 4,
    position: { x: 100 + n * 4, y: 50, z: 30 },
    canTouch: true,
    children: []
  }, extra || {});
}

// The panel as the markup gives it, with the rest of the viewer stood in for:
// `answers` is what the core says to each command. The picture is stood in
// for too, by something that keeps what it is told; `options.view === false`
// leaves it out, as on a page whose script for it did not load.
function boot(answers = {}, options = {}) {
  const fixed = {};
  const sorts = ['distance', 'name', 'owner'].map((key) => {
    const btn = new FakeNode('button');
    btn.dataset.objectsSort = key;
    return btn;
  });
  const modes = ['list', 'view'].map((key) => {
    const btn = new FakeNode('button');
    btn.dataset.objectsMode = key;
    return btn;
  });
  const view = {
    hooks: null,
    scenes: [],
    shown: [],
    init(hooks) { this.hooks = hooks; },
    update(scene) { this.scenes.push(scene); },
    setShown(on) { this.shown.push(on); },
    last() { return this.scenes[this.scenes.length - 1]; }
  };
  const names = options.names || {};
  const document = {
    activeElement: null,
    documentElement: new FakeNode('html'),
    getElementById: (id) => {
      if (!fixed[id]) {
        fixed[id] = new FakeNode('div');
        fixed[id].id = id;
      }
      return fixed[id];
    },
    createElement: (tag) => new FakeNode(tag),
    querySelectorAll: (selector) => (
      selector === '[data-objects-sort]' ? sorts : (selector === '[data-objects-mode]' ? modes : [])
    )
  };
  const hub = () => {
    const handlers = {};
    return {
      on: (name, fn) => { (handlers[name] = handlers[name] || []).push(fn); },
      emit: (name, payload) => (handlers[name] || []).forEach((fn) => fn(payload))
    };
  };
  const state = Object.assign(hub(), {
    online: true,
    gridOnline: () => state.online,
    get: () => ({ activeTab: 'interact' })
  });
  const transport = Object.assign(hub(), {
    getCachedName: (id) => names[id] || '',
    getCachedNameInfo: (id) => (names[id] ? { displayName: names[id] } : null),
    getGroupName: () => ''
  });
  const calls = [];
  const timers = [];
  const settings = { objectsRange: 32, objectsIncludeAttachments: false, objectsIncludePhysical: true };
  const stubs = {
    BeeI18n: Object.assign({}, i18n, { onChange: () => () => {}, formatNumber: String }),
    BeeBridge: {
      invoke: (cmd, args) => {
        calls.push({ cmd, args });
        const answer = answers[cmd];
        if (answer === undefined) return Promise.resolve(null);
        return typeof answer === 'function' ? answer(args) : Promise.resolve(answer);
      }
    },
    BeeState: state,
    BeeTransport: transport,
    BeeProfiles: { isZero: (id) => !id || /^[0-]+$/.test(id), getGroupName: () => '', onChange: () => {} },
    BeeProfile: {},
    BeeSettings: {
      get: (key) => settings[key],
      set: (key, value) => { settings[key] = value; },
      onChange: () => {}
    },
    BeeUtils: {
      toasts: [],
      showToast(text) { this.toasts.push(text); },
      debounce: (fn) => fn,
      escapeHtml: (s) => String(s),
      agentNameLines: (info) => ({ title: info.displayName || info.userName || '', subtitle: '' })
    },
    document,
    // What is put off is kept, for a test to let happen when it chooses.
    window: { setTimeout: (fn) => timers.push(fn), innerWidth: 1000, innerHeight: 700 },
    navigator: {}
  };
  if (options.view !== false) stubs.BeeInteractView = view;
  const panel = loadBeeModule('js/ui/interact.ts', 'BeeInteract', stubs);
  panel.init();
  const el = document.getElementById;
  return {
    panel,
    el,
    state,
    transport,
    calls,
    sorts,
    modes,
    view,
    timers,
    toasts: stubs.BeeUtils.toasts,
    rows: () => el('objects-rows').rows(),
    note: () => el('objects-rows').innerHTML,
    title: () => el('objects-title').textContent,
    load: async () => { el('objects-refresh').click(); await tick(); }
  };
}

// Where `root` measures its distances from.
const HERE = { x: 100, y: 50, z: 30 };
const scan = (roots) => ({
  ok: true, entries: roots, pending: 0, tracked: roots.length, interest360: true, origin: HERE
});
const ids = (roots) => roots.map((r) => r.id);
const PRESS_LOAD = i18n.html('interact.pressLoad');

test('a Load fills the list and counts it in the line above', async () => {
  const page = boot({ sl_nearby_objects: scan([root(1), root(2)]) });
  page.panel.activate();
  assert.equal(page.rows().length, 0);
  assert.equal(page.note(), '<p class="settings-note">' + i18n.html('interact.pressLoad') + '</p>');
  await page.load();
  assert.equal(page.rows().length, 2);
  assert.equal(page.title(), i18n.t('interact.nearbyObjectsCount', { count: 2, range: '32m' }));
});

test('nothing of the last session is in the list of the next one', async () => {
  const page = boot({ sl_nearby_objects: scan([root(1), root(2)]) });
  await page.load();
  assert.equal(page.rows().length, 2);

  page.state.emit('reset');
  assert.equal(page.rows().length, 0, 'the rows go when the session does');
  assert.equal(page.title(), i18n.t('interact.nearbyObjects'));
  assert.equal(page.note(), '<p class="settings-note">' + i18n.html('interact.pressLoad') + '</p>');

  // Opening the panel after the next login draws the list again: the rows
  // of the old session carried local ids that now mean other objects.
  page.panel.activate();
  assert.equal(page.rows().length, 0);
  assert.equal(page.title(), i18n.t('interact.nearbyObjects'));
});

test('the count follows a list that a filter or a teleport empties', async () => {
  const page = boot({ sl_nearby_objects: scan([root(1), root(2), root(3)]) });
  await page.load();
  const all = i18n.t('interact.nearbyObjectsCount', { count: 3, range: '32m' });
  assert.equal(page.title(), all);

  const filter = page.el('objects-filter');
  filter.value = 'Object 2';
  filter.fire('input');
  assert.equal(page.rows().length, 1);
  assert.equal(page.title(), i18n.t('interact.nearbyObjectsFiltered', { shown: 1, count: 3, range: '32m' }));

  filter.value = 'no such thing';
  filter.fire('input');
  assert.equal(page.rows().length, 0);
  assert.equal(page.title(), i18n.t('interact.nearbyObjectsFiltered', { shown: 0, count: 3, range: '32m' }));

  filter.value = '';
  filter.fire('input');
  assert.equal(page.title(), all);

  page.transport.emit('teleport-finish');
  assert.equal(page.rows().length, 0);
  assert.equal(page.title(), i18n.t('interact.nearbyObjects'));
});

test('the heading the list is sorted by is marked over an empty list too', () => {
  const page = boot();
  page.panel.activate();
  const [distance, name] = page.sorts;
  assert.equal(distance.classList.contains('objects-sort--active'), true);
  name.click();
  assert.equal(name.classList.contains('objects-sort--active'), true);
  assert.equal(distance.classList.contains('objects-sort--active'), false);
});

for (const [what, end] of [
  ['session', (page) => page.state.emit('reset')],
  ['region', (page) => page.transport.emit('teleport-finish')]
]) {
  test(`a Load still asking when the ${what} is left shows nothing of it afterwards`, async () => {
    const waiting = [];
    const page = boot({ sl_nearby_objects: () => new Promise((resolve, reject) => waiting.push({ resolve, reject })) });
    page.el('objects-refresh').click();
    assert.equal(page.el('objects-refresh').disabled, true);
    assert.equal(page.el('objects-range').disabled, true);

    end(page);
    assert.equal(page.el('objects-refresh').disabled, false, 'the controls are given back');
    assert.equal(page.el('objects-range').disabled, false);

    // A new Load, asked where we are now, while the old one is still out.
    page.el('objects-refresh').click();
    assert.equal(waiting.length, 2);
    assert.equal(page.el('objects-refresh').disabled, true);

    // The old answer comes late: its rows are not this place's, and it does
    // not end the wait of the Load that is.
    waiting[0].resolve(scan([root(1)]));
    await tick();
    assert.equal(page.rows().length, 0);
    assert.equal(page.title(), i18n.t('interact.nearbyObjects'));
    assert.equal(page.el('objects-refresh').disabled, true);

    waiting[1].resolve(scan([root(2), root(3)]));
    await tick();
    assert.equal(page.rows().length, 2);
    assert.equal(page.el('objects-refresh').disabled, false);
  });

  test(`a Load that fails after the ${what} is left says nothing`, async () => {
    const waiting = [];
    const page = boot({ sl_nearby_objects: () => new Promise((resolve, reject) => waiting.push({ resolve, reject })) });
    page.el('objects-refresh').click();
    end(page);
    waiting[0].reject(new Error('gone'));
    await tick();
    assert.deepEqual(page.toasts, []);
  });
}

test('the later looks of a Load end with the session it was asked in', async () => {
  const waiting = [];
  let first = true;
  const page = boot({
    sl_nearby_objects: () => {
      if (!first) return new Promise((resolve) => waiting.push(resolve));
      first = false;
      // Something is still unnamed, so the panel looks twice more.
      return Promise.resolve(Object.assign(scan([root(1)]), { pending: 1 }));
    }
  });
  await page.load();
  assert.equal(page.rows().length, 1);
  assert.equal(page.timers.length, 2);

  // One of the two is already asking when the session ends.
  page.timers[0]();
  assert.equal(waiting.length, 1);
  page.state.emit('reset');
  waiting[0](scan([root(1), root(2)]));
  await tick();
  assert.equal(page.rows().length, 0);

  // The other comes due while a Load of the next session is out, and asks
  // nothing.
  page.el('objects-refresh').click();
  assert.equal(waiting.length, 2);
  page.timers[1]();
  assert.equal(waiting.length, 2);
});

test('the later looks of an old Load do not end the wait of a new one', async () => {
  const waiting = [];
  let first = true;
  const page = boot({
    sl_nearby_objects: () => {
      if (!first) return new Promise((resolve) => waiting.push(resolve));
      first = false;
      return Promise.resolve(Object.assign(scan([root(1)]), { pending: 1 }));
    }
  });
  await page.load();
  // Both later looks are out when the region is left, and a new Load is
  // asked in the next one before either answers.
  page.timers[0]();
  page.timers[1]();
  page.transport.emit('teleport-finish');
  page.el('objects-refresh').click();
  assert.equal(waiting.length, 3);

  waiting[0](scan([root(1)]));
  waiting[1](scan([root(1)]));
  await tick();
  assert.equal(page.rows().length, 0);
  assert.equal(page.el('objects-refresh').disabled, true, 'the new Load is still asking');

  waiting[2](scan([root(2)]));
  await tick();
  assert.equal(page.rows().length, 1);
  assert.equal(page.el('objects-refresh').disabled, false);
});

test('a Load that fails where it was asked says so and gives the controls back', async () => {
  const page = boot({ sl_nearby_objects: () => Promise.reject(new Error('no')) });
  await page.load();
  assert.deepEqual(page.toasts, [i18n.t('interact.loadFailed')]);
  assert.equal(page.el('objects-refresh').disabled, false);
});

// --- the picture that can stand in the list's place ---

test('the switch over the list puts the picture in its place, and the list back', async () => {
  const page = boot({ sl_nearby_objects: scan([root(1), root(2)]) });
  const [list, view] = page.modes;
  await page.load();
  assert.deepEqual(page.view.shown, [], 'the list is what a panel starts with');

  view.click();
  assert.equal(page.el('objects-table').hidden, true);
  assert.equal(page.el('objects-view').hidden, false);
  assert.equal(view.classList.contains('objects-mode__btn--active'), true);
  assert.equal(list.classList.contains('objects-mode__btn--active'), false);
  assert.equal(view.getAttribute('aria-pressed'), 'true');
  assert.equal(list.getAttribute('aria-pressed'), 'false');
  assert.deepEqual(page.view.shown, [true]);
  assert.equal(page.view.scenes.length, 1, 'told what to draw before it is shown');

  list.click();
  assert.equal(page.el('objects-table').hidden, false);
  assert.equal(page.el('objects-view').hidden, true);
  assert.equal(list.classList.contains('objects-mode__btn--active'), true);
  assert.equal(view.classList.contains('objects-mode__btn--active'), false);
  assert.equal(list.getAttribute('aria-pressed'), 'true');
  assert.equal(view.getAttribute('aria-pressed'), 'false');
  assert.deepEqual(page.view.shown, [true, false]);
});

test('the picture is handed the rows the list would show, and the point they were measured from', async () => {
  const page = boot({ sl_nearby_objects: scan([root(3), root(1), root(2, { children: [root(7)] })]) });
  await page.load();
  assert.equal(page.view.scenes.length, 0, 'nothing is handed over while the list is up');
  page.modes[1].click();

  const scene = page.view.last();
  assert.deepEqual(scene.origin, HERE);
  assert.equal(scene.range, 32);
  assert.equal(scene.note, '');
  assert.deepEqual(ids(scene.roots), ids([root(1), root(2), root(3)]), 'in the order of the list');
  assert.deepEqual(ids(scene.roots[1].children), ids([root(7)]));
  assert.deepEqual(scene.roots[0].position, root(1).position);
  assert.equal(page.title(), i18n.t('interact.nearbyObjectsCount', { count: 3, range: '32m' }));

  // What the filter leaves is what is drawn, and the line above counts it.
  const filter = page.el('objects-filter');
  filter.value = 'Object 2';
  filter.fire('input');
  assert.deepEqual(ids(page.view.last().roots), ids([root(2)]));
  assert.equal(page.title(), i18n.t('interact.nearbyObjectsFiltered', { shown: 1, count: 3, range: '32m' }));

  // Left with nothing, the picture gets the list's own word for why.
  filter.value = 'no such thing';
  filter.fire('input');
  assert.deepEqual(page.view.last().roots, []);
  assert.equal(page.view.last().note, i18n.html('interact.noFilterMatch', { filter: 'no such thing' }));
  assert.deepEqual(page.view.last().origin, HERE);
});

test('before a Load the picture has the list\'s word to press it, and nowhere to measure from', () => {
  const page = boot();
  page.modes[1].click();
  assert.deepEqual(page.view.last(), { origin: null, range: 32, roots: [], note: PRESS_LOAD });
});

test('a Load asked while the picture is up is drawn there, and the list is built on the way back', async () => {
  let answer = scan([root(1)]);
  const page = boot({ sl_nearby_objects: () => Promise.resolve(answer) });
  await page.load();
  assert.equal(page.rows().length, 1);

  page.modes[1].click();
  answer = scan([root(1), root(2), root(3)]);
  await page.load();
  assert.deepEqual(ids(page.view.last().roots), ids([root(1), root(2), root(3)]));
  assert.equal(page.rows().length, 1, 'only the one on screen is built');
  assert.equal(page.title(), i18n.t('interact.nearbyObjectsCount', { count: 3, range: '32m' }));

  page.modes[0].click();
  assert.equal(page.rows().length, 3);
});

for (const [what, end] of [
  ['session', (page) => page.state.emit('reset')],
  ['region', (page) => page.transport.emit('teleport-finish')]
]) {
  test(`nothing of the ${what} that is left stays in the picture`, async () => {
    const page = boot({ sl_nearby_objects: scan([root(1), root(2)]) });
    await page.load();
    page.modes[1].click();
    assert.equal(page.view.last().roots.length, 2);

    end(page);
    assert.deepEqual(page.view.last(), { origin: null, range: 32, roots: [], note: PRESS_LOAD });
    assert.equal(page.title(), i18n.t('interact.nearbyObjects'));
  });
}

test('a mark\'s menu is the row\'s own, opened where the mark is', async () => {
  const page = boot({ sl_nearby_objects: scan([root(1), root(2, { canTouch: false })]) });
  await page.load();
  page.modes[1].click();
  const menu = page.el('context-menu');
  menu.hidden = true;
  const labels = () => menu.children.map((b) => b.textContent);

  const [first, second] = page.view.last().roots;
  page.view.hooks.menu(first, 240, 180);
  assert.equal(menu.hidden, false);
  assert.equal(menu.style.left, '240px');
  assert.equal(menu.style.top, '180px');
  assert.deepEqual(labels().slice(0, 3), [
    i18n.t('interact.showDetails'), i18n.t('interact.touch'), i18n.t('interact.sitOn')
  ]);

  // Its entries act on the object the mark stands for.
  menu.children[1].click();
  assert.equal(menu.hidden, true);
  assert.deepEqual(page.calls[page.calls.length - 1], { cmd: 'sl_object_touch', args: { localId: first.localId } });

  // What the object does not answer to is not offered there either, and a
  // menu asked for at the edge is kept on the page.
  page.view.hooks.menu(second, 5000, 5000);
  assert.equal(labels().includes(i18n.t('interact.touch')), false);
  assert.equal(menu.style.left, (1000 - 120 - 8) + 'px');
  assert.equal(menu.style.top, (700 - 200 - 8) + 'px');
  menu.children[1].click();
  assert.deepEqual(page.calls[page.calls.length - 1], { cmd: 'sl_object_sit', args: { objectId: second.id } });
});

test('a row\'s menu opened from the keys stands at the row', async () => {
  const page = boot({ sl_nearby_objects: scan([root(1), root(2)]) });
  await page.load();
  const menu = page.el('context-menu');
  menu.hidden = true;
  // Where the menu was last put. A key press carries no pointer, and the
  // menu used to stay there, wherever on the page that was.
  menu.style.left = '700px';
  menu.style.top = '40px';
  const row = page.rows()[1];
  row.getBoundingClientRect = () => ({ left: 300, top: 150, width: 400, height: 28 });
  let held = false;
  row.fire('keydown', { key: 'Enter', preventDefault() { held = true; } });
  assert.equal(menu.hidden, false);
  assert.equal(held, true, 'the key is the row\'s own');
  assert.equal(menu.style.left, '312px', 'a little in from the row\'s edge');
  assert.equal(menu.style.top, '178px', 'and under it');
  // It is that row's menu.
  menu.children[1].click();
  assert.deepEqual(page.calls[page.calls.length - 1], { cmd: 'sl_object_touch', args: { localId: 102 } });

  // Space opens it as well, and no other key does.
  row.fire('keydown', { key: ' ' });
  assert.equal(menu.hidden, false);
  menu.hidden = true;
  held = false;
  row.fire('keydown', { key: 'ArrowDown', preventDefault() { held = true; } });
  assert.equal(menu.hidden, true);
  assert.equal(held, false, 'an arrow is left to move the focus');

  // A pointer still opens it where the pointer is.
  row.fire('click', { clientX: 420, clientY: 160 });
  assert.equal(menu.style.left, '420px');
  assert.equal(menu.style.top, '160px');
  // And a row at the foot of the page has its menu kept on the page.
  row.getBoundingClientRect = () => ({ left: 300, top: 660, width: 400, height: 28 });
  row.fire('keydown', { key: 'Enter' });
  assert.equal(menu.style.left, '312px');
  assert.equal(menu.style.top, (700 - 200 - 8) + 'px');
});

test('the owner named under the picture is the one the list names', async () => {
  const owner = '11111111-1111-1111-1111-111111111111';
  const stranger = '22222222-2222-2222-2222-222222222222';
  const page = boot(
    { sl_nearby_objects: scan([root(1, { ownerId: owner }), root(2, { ownerId: stranger }), root(3)]) },
    { names: { [owner]: 'Ann Example' } }
  );
  await page.load();
  const cells = page.rows().map((row) => row.children[3].textContent);
  assert.deepEqual(cells, ['Ann Example', i18n.t('interact.resolving'), '-']);
  assert.equal(page.view.hooks.owner(owner), 'Ann Example');
  assert.equal(page.view.hooks.owner(stranger), i18n.t('interact.resolving'));
  assert.equal(page.view.hooks.owner(''), '', 'nobody to name is nothing to write');
});

test('the list is all there is where the picture\'s script did not load', async () => {
  const page = boot({ sl_nearby_objects: scan([root(1), root(2)]) }, { view: false });
  await page.load();
  assert.equal(page.rows().length, 2);
  page.modes[1].click();
  assert.equal(page.el('objects-table').hidden, true);
  page.state.emit('reset');
  page.modes[0].click();
  assert.equal(page.el('objects-table').hidden, false);
  assert.equal(page.rows().length, 0);
});

test('a sit that did not come about is said, from another seat as well as standing', () => {
  const page = boot();
  const SEAT = '00000000-0000-0000-0000-000000000009';
  const unanswered = { error: 'no answer', errorKey: 'interact.sitNoResponse', errorArgs: {} };
  const said = i18n.t('interact.sitNoResponse');
  const standing = () => page.el('interact-state').textContent === i18n.t('interact.stateStanding');
  const seated = () => page.el('interact-state').textContent === i18n.t('interact.stateSitting');

  // Asked while standing: still standing, and told why.
  page.transport.emit('sit-state', Object.assign({ sitting: false, objectId: '' }, unanswered));
  assert.deepEqual(page.toasts, [said]);
  assert.ok(standing());
  assert.equal(page.el('interact-stand').disabled, true);

  // Asked from another seat: that seat is kept, and the reason is said all
  // the same - it used to be said only to someone left standing.
  page.transport.emit('sit-state', { sitting: true, objectId: SEAT });
  assert.ok(seated());
  page.transport.emit('sit-state', Object.assign({ sitting: true, objectId: SEAT }, unanswered));
  assert.deepEqual(page.toasts, [said, said]);
  assert.ok(seated(), 'the seat the verdict names is the one sat on');
  assert.equal(page.el('interact-stand').disabled, false);

  // Sitting down and standing up as such say nothing.
  page.transport.emit('sit-state', { sitting: false, objectId: '' });
  page.transport.emit('sit-state', { sitting: true, objectId: SEAT });
  page.transport.emit('sit-state', { sitting: true, objectId: SEAT, error: '' });
  assert.equal(page.toasts.length, 2);
  // What is no verdict at all changes nothing.
  page.transport.emit('sit-state', { error: 'no answer' });
  page.transport.emit('sit-state', null);
  assert.equal(page.toasts.length, 2);
  assert.ok(seated());
});

// The panel reads the point from the answer by these names; the core has to
// write it by them.
test('the core answers a look round with the point it measured from', () => {
  const source = fs.readFileSync(new URL('../src-tauri/src/commands.rs', import.meta.url), 'utf8');
  const start = source.indexOf('pub async fn sl_nearby_objects');
  assert.notEqual(start, -1, 'the command is where it was');
  const end = source.indexOf('\n}\n', start);
  const body = source.slice(start, end).replace(/\s+/g, ' ');
  assert.match(body, /"origin": \{ "x": origin\[0\], "y": origin\[1\], "z": origin\[2\] \}/);
});
