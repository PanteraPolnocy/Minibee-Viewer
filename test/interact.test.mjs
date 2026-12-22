// The Interactions panel's list (src/js/ui/interact.ts): what a Load puts in
// it, what the line over it says, and what is left of it once the session or
// the region it was read in is gone.

import { test } from 'node:test';
import assert from 'node:assert/strict';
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
// `answers` is what the core says to each command.
function boot(answers = {}) {
  const fixed = {};
  const sorts = ['distance', 'name', 'owner'].map((key) => {
    const btn = new FakeNode('button');
    btn.dataset.objectsSort = key;
    return btn;
  });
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
    querySelectorAll: (selector) => (selector === '[data-objects-sort]' ? sorts : [])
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
    getCachedName: () => '',
    getCachedNameInfo: () => null,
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
    window: { setTimeout: (fn) => timers.push(fn) },
    navigator: {}
  };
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
    timers,
    toasts: stubs.BeeUtils.toasts,
    rows: () => el('objects-rows').rows(),
    note: () => el('objects-rows').innerHTML,
    title: () => el('objects-title').textContent,
    load: async () => { el('objects-refresh').click(); await tick(); }
  };
}

const scan = (roots) => ({ ok: true, entries: roots, pending: 0, tracked: roots.length, interest360: true });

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
