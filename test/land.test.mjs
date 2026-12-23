// Tests for the Land tab in src/js/ui/land.ts (BeeLand).
//
// Four things are covered. The form's edit protection: parcel patches keep
// arriving while the form is open - the parcel's own id and traffic after the
// tab opens, name resolutions, the sim's own ParcelProperties - and each used
// to rewrite every control, wiping whatever the user had typed. The panes
// behind the form: the access and ban lists, the owner census, the
// environment and the covenant belong to one parcel (or one region), and a
// parcel is named by its region and its local id together. What a parcel's
// description leaves out - its own id and its traffic: when the core is asked
// for them. And the landing point chosen with the buttons: an edit that no
// control holds, kept until it is saved.
//
// The module is loaded as an IIFE with a fake document whose elements are
// created on demand, like the other frontend tests.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule, englishOnlyI18n } from './load-module.mjs';

const CHECKBOXES = new Set([
  'land-push', 'land-build-everyone', 'land-build-group', 'land-scripts-everyone',
  'land-scripts-group', 'land-fly', 'land-safe', 'land-search', 'land-sound-local',
  'land-av-sounds-all', 'land-av-sounds-group', 'land-voice', 'land-voice-estate',
  'land-sell-passes', 'land-mature', 'land-see-avs', 'land-terraform', 'land-entry-all',
  'land-entry-group', 'land-deed-allow', 'land-access-public', 'land-access-group',
  'land-deny-anon', 'land-deny-unverified'
]);
const SELECTS = new Set(['land-category', 'land-landing-type']);
const LAND_TABS = ['general', 'objects', 'options', 'media', 'audio', 'access', 'covenant',
  'environment', 'experiences'];

// Just enough of an element for the form helpers, the permission toggles and
// the list rows: children that an emptied innerHTML drops, and listeners a
// test can fire.
function makeElement(id, tag) {
  const handlers = {};
  let html = '';
  const el = {
    id,
    type: CHECKBOXES.has(id) ? 'checkbox' : 'text',
    tagName: tag ? tag.toUpperCase() : (SELECTS.has(id) ? 'SELECT' : (id === 'land-desc' ? 'TEXTAREA' : 'INPUT')),
    value: '', checked: false, disabled: false, readOnly: false, hidden: false,
    title: '', textContent: '', src: '', className: '',
    dataset: {}, attrs: {}, children: [],
    classList: { toggle() {}, add() {}, remove() {}, contains() { return false; } },
    addEventListener(type, fn) { (handlers[type] = handlers[type] || []).push(fn); },
    // A disabled control hears no click, as in a browser.
    fire(type, event) {
      if (type === 'click' && el.disabled) return Promise.resolve([]);
      return Promise.all((handlers[type] || []).map((fn) => fn(event || {})));
    },
    getAttribute(name) { return Object.prototype.hasOwnProperty.call(el.attrs, name) ? el.attrs[name] : null; },
    setAttribute(name, value) { el.attrs[name] = String(value); },
    removeAttribute(name) { delete el.attrs[name]; },
    appendChild(child) { el.children.push(child); return child; },
    reset() {},
    querySelector() { return null; },
    querySelectorAll() { return []; }
  };
  Object.defineProperty(el, 'innerHTML', {
    get() { return html; },
    set(value) { html = String(value); el.children.length = 0; }
  });
  return el;
}

function makeDocument() {
  const els = new Map();
  const tabs = LAND_TABS.map((name) => {
    const btn = makeElement('', 'button');
    btn.attrs['data-land-tab'] = name;
    return btn;
  });
  return {
    tabs,
    getElementById(id) {
      if (!els.has(id)) els.set(id, makeElement(id));
      return els.get(id);
    },
    createElement(tag) { return makeElement('', tag); },
    querySelectorAll(selector) { return selector === '.land-tab' ? tabs : []; },
    addEventListener() {}
  };
}

const BeeUtils = loadBeeModule('js/utils.ts', 'BeeUtils', {
  window: {},
  document: { createElement: () => ({}) },
  navigator: {},
  localStorage: {}
});

const FLAGS = { access: 1, ban: 2, allowExperience: 8, blockExperience: 16 };

// The module with everything around it stood in: the real state (so a patch
// reaches the module the way it does in the app), a transport that records
// what it was asked and lets a test play the grid's answers, and a document.
function load() {
  const document = makeDocument();
  const store = new Map();
  const BeeState = loadBeeModule('js/state.ts', 'BeeState', {
    BeeUtils: {
      storageGet: (key, fallback) => (store.has(key) ? store.get(key) : fallback),
      storageSet: (key, value) => { store.set(key, value); },
      xorSessionId: () => ''
    },
    console: { error: (...args) => { throw new Error(args.join(' ')); } }
  });
  BeeState.patch({ connected: true, agent: { id: 'me' }, region: {}, position: { x: 1, y: 2, z: 3 } });

  const calls = [];
  const listeners = {};
  const toasts = [];
  const pending = { confirm: null, environment: [] };
  const nav = { tab: 'chat' };
  // What the core turns down, by name, with the reason it gives; and what a
  // test keeps open, to answer when it chooses.
  const refused = new Map();
  const held = new Map();
  const record = (name) => (...args) => {
    calls.push([name, ...args]);
    if (held.has(name)) return new Promise((resolve, reject) => { held.get(name).push({ resolve, reject }); });
    return refused.has(name) ? Promise.reject(new Error(refused.get(name))) : Promise.resolve({ ok: true });
  };
  const BeeTransport = {
    on(event, fn) { (listeners[event] = listeners[event] || []).push(fn); },
    accessListFlags: () => FLAGS,
    getCachedName: () => '',
    getGroupName: () => '',
    queueNameResolve() {},
    requestParcelAccess: record('requestParcelAccess'),
    updateParcel: record('updateParcel'),
    updateParcelAccess: record('updateParcelAccess'),
    requestParcelObjectOwners: record('requestParcelObjectOwners'),
    parcelReturnObjects: record('parcelReturnObjects'),
    parcelSetAutoreturn: record('parcelSetAutoreturn'),
    parcelBuy: record('parcelBuy'),
    parcelBuyPass: record('parcelBuyPass'),
    parcelRelease: record('parcelRelease'),
    parcelDeedToGroup: record('parcelDeedToGroup'),
    requestCovenant: record('requestCovenant'),
    fetchCovenantText: record('fetchCovenantText'),
    experienceNames: record('experienceNames'),
    refreshParcel: record('refreshParcel'),
    requestParcelDwell: record('requestParcelDwell'),
    // Each environment request stays open until the test answers it.
    parcelEnvironment(localId) {
      calls.push(['parcelEnvironment', localId]);
      return new Promise((resolve, reject) => { pending.environment.push({ resolve, reject }); });
    }
  };
  const utils = Object.assign({}, BeeUtils, {
    showToast(text, kind) { toasts.push([kind, text]); },
    // A question stays up until the test answers it through pending.confirm.
    confirm() { return new Promise((resolve) => { pending.confirm = resolve; }); }
  });
  // English only, but a test can announce a language switch: the words painted
  // from then on carry the mark it gives, so that a repaint shows.
  const onLanguage = [];
  const english = englishOnlyI18n();
  let mark = '';
  const BeeI18n = Object.assign({}, english, {
    t: (key, params) => mark + english.t(key, params),
    onChange(fn) { onLanguage.push(fn); return () => {}; }
  });
  const BeeLand = loadBeeModule('js/ui/land.ts', 'BeeLand', {
    document,
    BeeI18n,
    BeeUtils: utils,
    BeeState,
    BeeTransport,
    BeeProfiles: { getGroupName: () => '', queueGroupName() {}, isZero: (id) => /^[0-]*$/.test(String(id || '')), onChange() {} },
    BeeProfile: {},
    BeeNavigation: { isTabActive: (tab) => nav.tab === tab }
  });
  const field = (id) => document.getElementById(id);
  return {
    BeeLand, BeeState, field, calls, toasts, pending, nav, refused, held,
    state: BeeState.get(),
    // The grid says something: every listener of that event hears it.
    grid(event, data) { (listeners[event] || []).forEach((fn) => fn(data)); },
    // The language was switched: everything painted in words is painted again.
    language(next) { mark = next || ''; onLanguage.forEach((fn) => fn()); },
    // The user picks one of the Land tab's own panes.
    pane(name) { return document.tabs[LAND_TABS.indexOf(name)].fire('click'); },
    // How often the transport was asked for something.
    count(name) { return calls.filter((c) => c[0] === name).length; },
    // The rows of a painted list: the text of each, and its button if it has one.
    rows(id) {
      return field(id).children.map((li) => ({
        text: li.children.length ? li.children[0].textContent : li.textContent,
        button: li.children[1] || null
      }));
    }
  };
}

const PARCEL_A = {
  localId: 7, name: 'Beach', desc: 'Sand', area: 512, dwell: 10,
  primsUsed: 12, primsTotal: 117, canEdit: true,
  ownerId: '11111111-1111-1111-1111-111111111111', ownerName: 'Ann Owner',
  allowFly: true, allowBuildEveryone: false, showInSearch: false
};

test('an untouched form follows every parcel patch', () => {
  const { BeeLand, field } = load();
  BeeLand.populateForm(PARCEL_A);
  assert.equal(field('land-name').value, 'Beach');
  assert.equal(field('land-fly').checked, true);
  BeeLand.applyParcel(Object.assign({}, PARCEL_A, { name: 'Renamed', allowFly: false, dwell: 99 }));
  assert.equal(field('land-name').value, 'Renamed');
  assert.equal(field('land-fly').checked, false);
  assert.equal(field('land-traffic').value, '99');
});

test('an unsaved edit survives a patch for the same parcel; read-only fields still update', () => {
  const { BeeLand, field } = load();
  BeeLand.populateForm(PARCEL_A);
  // The user types a new name, edits the description and flips two boxes.
  field('land-name').value = 'Beach 2';
  field('land-desc').value = 'Sand and sun';
  field('land-fly').checked = false;
  field('land-search').checked = true;
  // The parcel is said again with its own id and traffic in it, and the sim
  // reports a different prim count.
  BeeLand.applyParcel(Object.assign({}, PARCEL_A, {
    parcelId: 'aaaaaaaa-0000-0000-0000-000000000000', dwell: 1234, primsUsed: 40
  }));
  assert.equal(field('land-name').value, 'Beach 2', 'the typed name stays');
  assert.equal(field('land-desc').value, 'Sand and sun', 'the typed description stays');
  assert.equal(field('land-fly').checked, false, 'the flipped checkbox stays');
  assert.equal(field('land-search').checked, true, 'the flipped checkbox stays');
  assert.equal(field('land-uuid').value, 'aaaaaaaa-0000-0000-0000-000000000000', 'derived: parcel UUID');
  assert.equal(field('land-traffic').value, '1234', 'derived: traffic');
  assert.equal(field('land-prims').value, '40 / 117', 'derived: prims');
  assert.equal(field('land-owner').value, 'Ann Owner', 'derived: owner');
});

test('a different parcel replaces the edit', () => {
  const { BeeLand, field } = load();
  BeeLand.populateForm(PARCEL_A);
  field('land-name').value = 'Beach 2';
  field('land-fly').checked = false;
  BeeLand.applyParcel({ localId: 8, name: 'Hills', allowFly: true, canEdit: true, primsTotal: 1 });
  assert.equal(field('land-name').value, 'Hills');
  assert.equal(field('land-fly').checked, true);
  // ...and the new parcel is what the form is now clean against.
  BeeLand.applyParcel({ localId: 8, name: 'Hills renamed', allowFly: true, canEdit: true, primsTotal: 1 });
  assert.equal(field('land-name').value, 'Hills renamed');
});

test('an explicit refresh may rewrite an edit; a plain patch afterwards follows the sim again', () => {
  const { BeeLand, field } = load();
  BeeLand.populateForm(PARCEL_A);
  field('land-name').value = 'Beach 2';
  BeeLand.applyParcel(Object.assign({}, PARCEL_A, { name: 'From sim' }), true);
  assert.equal(field('land-name').value, 'From sim');
  BeeLand.applyParcel(Object.assign({}, PARCEL_A, { name: 'From sim again' }));
  assert.equal(field('land-name').value, 'From sim again', 'the forced fill left the form clean');
});

test('an edit reverted by hand no longer counts as an edit', () => {
  const { BeeLand, field } = load();
  BeeLand.populateForm(PARCEL_A);
  field('land-name').value = 'Beach 2';
  field('land-name').value = 'Beach';
  BeeLand.applyParcel(Object.assign({}, PARCEL_A, { name: 'Renamed' }));
  assert.equal(field('land-name').value, 'Renamed');
});

test('a stub parcel is ignored rather than clearing the edit', () => {
  const { BeeLand, field } = load();
  BeeLand.populateForm(PARCEL_A);
  field('land-name').value = 'Beach 2';
  BeeLand.applyParcel({ stub: true });
  BeeLand.populateForm(null);
  assert.equal(field('land-name').value, 'Beach 2');
});

// --- A parcel is its region and its local id together ---------------------

const REGION_A = 'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa';
const REGION_B = 'bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb';
const ANN = '11111111-1111-1111-1111-111111111111';
const BOB = '22222222-2222-2222-2222-222222222222';
const CAT = '33333333-3333-3333-3333-333333333333';
const DAN = '44444444-4444-4444-4444-444444444444';

// A parcel the avatar may edit, complete enough that opening the tab does not
// ask for it again.
function parcel(regionId, localId, extra) {
  return Object.assign({
    regionId, localId, name: 'Plot ' + localId, area: 512, canEdit: true,
    parcelFlags: 1, primsUsed: 3, primsTotal: 100, ownerId: 'me', ownerName: 'Me', stub: false
  }, extra || {});
}

// The Land tab open on a parcel, with one of its panes on screen.
async function openOn(env, where, paneName) {
  env.BeeLand.init();
  env.BeeState.patch({ parcel: where });
  env.nav.tab = 'land';
  await env.BeeLand.activate();
  if (paneName) await env.pane(paneName);
}

// The grid's two answers to a request for the access and ban lists.
function listsArrive(env, localId, allowed, banned) {
  env.grid('parcel-access', { localId, flags: FLAGS.access, entries: allowed.map((id) => ({ id, time: 0 })) });
  env.grid('parcel-access', { localId, flags: FLAGS.ban, entries: banned.map((id) => ({ id, time: 0 })) });
}

// What changes a parcel is handed the parcel meant. Here it is told as the
// core is told: by its region, and its number there.
const named = (call) => [call[0], call[1].regionId, call[1].localId, ...call.slice(2)];
const sent = (env, name) => env.calls.filter((c) => c[0] === name).map(named);
const updates = (env) => sent(env, 'updateParcelAccess');
const flush = () => new Promise((resolve) => setImmediate(resolve));

test('an unsaved edit does not follow the avatar onto a parcel numbered alike in another region', () => {
  const { BeeLand, field } = load();
  BeeLand.populateForm(parcel(REGION_A, 7, { name: 'Beach' }));
  field('land-name').value = 'Beach 2';
  BeeLand.applyParcel(parcel(REGION_B, 7, { name: 'Quarry' }));
  assert.equal(field('land-name').value, 'Quarry', 'the form is the parcel stood on, not the edit made elsewhere');
  // The region is compared as an id: its letters' case says nothing.
  field('land-name').value = 'Quarry 2';
  BeeLand.applyParcel(parcel(REGION_B.toUpperCase(), 7, { name: 'Quarry', primsUsed: 9 }));
  assert.equal(field('land-name').value, 'Quarry 2', 'the same parcel keeps the edit');
});

test('the lists start empty on a parcel numbered like the last one, and are asked for again', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'access');
  assert.equal(env.count('requestParcelAccess'), 1);
  listsArrive(env, 7, [ANN], [BOB]);
  assert.deepEqual(env.rows('land-allow-list').map((r) => r.text), [ANN]);
  assert.deepEqual(env.rows('land-ban-list').map((r) => r.text), [BOB]);

  // More news of the same parcel changes nothing in its lists.
  env.BeeState.patch({ parcel: parcel(REGION_A, 7, { primsUsed: 4 }) });
  assert.deepEqual(env.rows('land-allow-list').map((r) => r.text), [ANN]);
  assert.equal(env.count('requestParcelAccess'), 1);
  assert.equal(env.field('land-allow-add').disabled, false);

  env.BeeState.patch({ parcel: parcel(REGION_B, 7) });
  assert.deepEqual(env.rows('land-allow-list'), [], 'no row of the parcel left stays on screen');
  assert.deepEqual(env.rows('land-ban-list'), []);
  assert.equal(env.field('land-allow-add').disabled, true, 'nor is there a list to add to yet');
  assert.equal(env.count('requestParcelAccess'), 2, 'the parcel arrived at is asked for its own lists');

  listsArrive(env, 7, [CAT], []);
  assert.deepEqual(env.rows('land-allow-list').map((r) => r.text), [CAT]);
  assert.deepEqual(env.rows('land-ban-list').map((r) => r.text), ['Nobody listed.']);
  await env.rows('land-allow-list')[0].button.fire('click');
  assert.deepEqual(updates(env), [['updateParcelAccess', REGION_B, 7, FLAGS.access, []]],
    'removing the one resident on the list sends this parcel its own list, now empty');
});

test('a row of the parcel left cannot change the list of the parcel arrived at', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'access');
  listsArrive(env, 7, [ANN, BOB], [CAT]);
  const staleRemove = env.rows('land-allow-list')[0].button;
  const staleUnban = env.rows('land-ban-list')[0].button;

  // The avatar moves on while another tab is on screen: nothing repaints.
  env.nav.tab = 'chat';
  env.BeeState.patch({ parcel: parcel(REGION_B, 7) });
  await staleRemove.fire('click');
  await staleUnban.fire('click');
  assert.deepEqual(updates(env), [], 'what the old rows hold is another parcel\'s list');

  // An answer still on its way for the parcel left is not this parcel's.
  listsArrive(env, 7, [ANN, BOB], [CAT]);
  env.nav.tab = 'land';
  await env.BeeLand.activate();
  assert.deepEqual(env.rows('land-allow-list'), [], 'back on the tab the lists are empty until this parcel answers');
  assert.deepEqual(env.rows('land-ban-list'), []);
  assert.equal(env.count('requestParcelAccess'), 2);
  await staleRemove.fire('click');
  assert.deepEqual(updates(env), []);
});

test('a list is only added to once the parcel has reported it', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'access');
  const editors = ['land-allow-add-id', 'land-allow-add', 'land-ban-add-id', 'land-ban-hours', 'land-ban-add'];
  // A list goes out whole: one sent before it was read would replace the
  // parcel's own with the single name just typed.
  assert.deepEqual(editors.map((id) => env.field(id).disabled), [true, true, true, true, true],
    'nothing to add to before the lists arrive');

  env.grid('parcel-access', { localId: 7, flags: FLAGS.access, entries: [{ id: ANN, time: 0 }] });
  assert.deepEqual(editors.map((id) => env.field(id).disabled), [false, false, true, true, true],
    'the allow list is known, the ban list is not');

  env.field('land-allow-add-id').value = DAN;
  await env.field('land-allow-add').fire('click');
  assert.deepEqual(updates(env), [
    ['updateParcelAccess', REGION_A, 7, FLAGS.access, [{ id: ANN, time: 0 }, { id: DAN, time: 0 }]]
  ], 'the resident is added to the list the parcel reported');
  assert.equal(env.field('land-allow-add-id').value, '');

  env.grid('parcel-access', { localId: 7, flags: FLAGS.ban, entries: [] });
  assert.deepEqual(editors.map((id) => env.field(id).disabled), [false, false, false, false, false]);
});

test('a list that names another parcel is not taken', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'access');
  listsArrive(env, 9, [ANN], [BOB]);
  assert.deepEqual(env.rows('land-allow-list'), []);
  assert.equal(env.field('land-allow-add').disabled, true, 'and it does not make this parcel\'s list known');
});

test('where the parcel may not be edited the lists show without a way to change them', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7, { canEdit: false }), 'access');
  listsArrive(env, 7, [ANN], [BOB]);
  assert.deepEqual(env.rows('land-allow-list'), [{ text: ANN, button: null }]);
  assert.equal(env.field('land-allow-add').disabled, true);
  assert.equal(env.field('land-ban-add').disabled, true);

  // A button painted while the parcel could still be edited sends nothing
  // once it cannot.
  const lost = load();
  await openOn(lost, parcel(REGION_A, 7), 'access');
  listsArrive(lost, 7, [ANN], []);
  const painted = lost.rows('land-allow-list')[0].button;
  lost.BeeState.patch({ parcel: parcel(REGION_A, 7, { canEdit: false }) });
  await painted.fire('click');
  assert.deepEqual(updates(lost), []);
});

test('the buttons of a row come and go with the right to edit the parcel', async () => {
  const env = load();
  // Seen first without the right: group land, say, before the group's powers
  // are known.
  await openOn(env, parcel(REGION_A, 7, { canEdit: false }), 'access');
  listsArrive(env, 7, [ANN], [BOB]);
  await env.pane('objects');
  env.grid('parcel-object-owners', { owners: [{ id: CAT, isGroup: false, count: 5 }] });
  assert.equal(env.rows('land-allow-list')[0].button, null);
  assert.equal(env.rows('land-ban-list')[0].button, null);
  assert.equal(env.rows('land-owners-list')[0].button, null);

  env.BeeState.patch({ parcel: parcel(REGION_A, 7) });
  assert.equal(env.rows('land-allow-list')[0].button.textContent, 'Remove');
  assert.equal(env.rows('land-ban-list')[0].button.textContent, 'Remove');
  assert.equal(env.rows('land-owners-list')[0].button.textContent, 'Return');
  assert.equal(env.count('requestParcelAccess'), 1, 'painted from what is known, not asked for again');
  assert.equal(env.count('requestParcelObjectOwners'), 1);

  // More news of the parcel under the same right leaves the rows as they are.
  const listed = env.field('land-allow-list').children[0];
  const counted = env.field('land-owners-list').children[0];
  env.BeeState.patch({ parcel: parcel(REGION_A, 7, { primsUsed: 9 }) });
  assert.equal(env.field('land-allow-list').children[0], listed);
  assert.equal(env.field('land-owners-list').children[0], counted);

  env.BeeState.patch({ parcel: parcel(REGION_A, 7, { canEdit: false }) });
  assert.equal(env.rows('land-allow-list')[0].button, null);
  assert.equal(env.rows('land-ban-list')[0].button, null);
  assert.equal(env.rows('land-owners-list')[0].button, null);

  // A count that has not arrived is not painted for the occasion.
  const early = load();
  await openOn(early, parcel(REGION_A, 7, { canEdit: false }), 'objects');
  early.BeeState.patch({ parcel: parcel(REGION_A, 7) });
  assert.equal(early.field('land-owners-status').textContent, 'Searching...');
  assert.deepEqual(early.rows('land-owners-list'), []);
});

test('after a save, taken or refused, the list on screen is the one the parcel holds', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'access');
  listsArrive(env, 7, [ANN], []);
  assert.equal(env.count('requestParcelAccess'), 1);

  await env.rows('land-allow-list')[0].button.fire('click');
  await flush();
  assert.equal(env.count('requestParcelAccess'), 2, 'a save that went through reads the list back');
  assert.deepEqual(env.toasts[env.toasts.length - 1], ['success', 'Allowed list saved.']);

  // The core turns the next one down: the row is gone from the screen but not
  // from the parcel, so the parcel is asked what it holds.
  listsArrive(env, 7, [ANN], []);
  env.refused.set('updateParcelAccess', 'No.');
  await env.rows('land-allow-list')[0].button.fire('click');
  await flush();
  assert.deepEqual(env.toasts[env.toasts.length - 1], ['error', 'No.']);
  assert.equal(env.count('requestParcelAccess'), 3, 'a refused save reads the list back too');
});

test('objects are returned on the parcel their count was taken on, or not at all', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'objects');
  assert.equal(env.count('requestParcelObjectOwners'), 1);
  env.grid('parcel-object-owners', { owners: [{ id: ANN, isGroup: false, count: 5 }] });
  const row = env.rows('land-owners-list')[0];
  assert.match(row.text, /5/);

  // Asked and confirmed where it was counted: the return goes out.
  const asking = row.button.fire('click');
  env.pending.confirm(true);
  await asking;
  assert.deepEqual(sent(env, 'parcelReturnObjects'), [['parcelReturnObjects', REGION_A, 7, 16, [ANN]]]);

  // The question is up while the avatar is carried on to a parcel numbered
  // alike: saying yes then returns nothing, and says so.
  env.grid('parcel-object-owners', { owners: [{ id: BOB, isGroup: false, count: 2 }] });
  const second = env.rows('land-owners-list')[0].button.fire('click');
  env.BeeState.patch({ parcel: parcel(REGION_B, 7) });
  env.pending.confirm(true);
  await second;
  assert.equal(env.count('parcelReturnObjects'), 1, 'nothing is returned on the parcel arrived at');
  assert.deepEqual(env.toasts[env.toasts.length - 1], ['error', 'Could not return the objects.']);
  assert.deepEqual(env.rows('land-owners-list'), [], 'and the count of the parcel left is off the screen');

  // Even when the parcel arrived at has had its own objects counted by the
  // time of the answer, the yes was about the parcel left.
  const late = load();
  await openOn(late, parcel(REGION_A, 7), 'objects');
  late.grid('parcel-object-owners', { owners: [{ id: ANN, isGroup: false, count: 5 }] });
  const third = late.rows('land-owners-list')[0].button.fire('click');
  late.BeeState.patch({ parcel: parcel(REGION_B, 7) });
  late.grid('parcel-object-owners', { owners: [{ id: ANN, isGroup: false, count: 1 }] });
  assert.equal(late.rows('land-owners-list').length, 1);
  late.pending.confirm(true);
  await third;
  assert.equal(late.count('parcelReturnObjects'), 0);
  assert.deepEqual(late.toasts[late.toasts.length - 1], ['error', 'Could not return the objects.']);

  // The same when the avatar moved on behind another tab, where nothing is
  // painted again while the question waits.
  const away = load();
  await openOn(away, parcel(REGION_A, 7), 'objects');
  away.grid('parcel-object-owners', { owners: [{ id: ANN, isGroup: false, count: 5 }] });
  const fourth = away.rows('land-owners-list')[0].button.fire('click');
  away.nav.tab = 'chat';
  away.BeeState.patch({ parcel: parcel(REGION_B, 7) });
  away.pending.confirm(true);
  await fourth;
  assert.equal(away.count('parcelReturnObjects'), 0);

  // Nor when, behind that other tab, the parcel stood on stopped being known:
  // it still carries the numbers of the one left, and is no longer it.
  const unknown = load();
  await openOn(unknown, parcel(REGION_A, 7), 'objects');
  unknown.grid('parcel-object-owners', { owners: [{ id: ANN, isGroup: false, count: 5 }] });
  const fifth = unknown.rows('land-owners-list')[0].button.fire('click');
  unknown.nav.tab = 'chat';
  unknown.BeeState.patch({ parcel: parcel(REGION_A, 7, { stub: true }) });
  unknown.pending.confirm(true);
  await fifth;
  assert.equal(unknown.count('parcelReturnObjects'), 0);

  // Saying no returns nothing and complains of nothing.
  const no = load();
  await openOn(no, parcel(REGION_A, 7), 'objects');
  no.grid('parcel-object-owners', { owners: [{ id: ANN, isGroup: false, count: 5 }] });
  const declined = no.rows('land-owners-list')[0].button.fire('click');
  no.pending.confirm(false);
  await declined;
  assert.equal(no.count('parcelReturnObjects'), 0);
  assert.deepEqual(no.toasts, []);
});

test('a count of objects is shown for the parcel it was asked on and for no other', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'objects');
  env.grid('parcel-object-owners', { owners: [{ id: ANN, isGroup: false, count: 5 }] });
  const stale = env.rows('land-owners-list')[0].button;

  // Away from the tab the avatar moves on; the answer to a question asked on
  // the parcel left arrives late.
  env.nav.tab = 'chat';
  env.BeeState.patch({ parcel: parcel(REGION_B, 7) });
  env.grid('parcel-object-owners', { owners: [{ id: BOB, isGroup: false, count: 9 }] });
  env.pending.confirm = null;
  await stale.fire('click');
  assert.equal(env.pending.confirm, null, 'a row of the parcel left does not even ask');
  assert.equal(env.count('parcelReturnObjects'), 0);

  env.nav.tab = 'land';
  await env.BeeLand.activate();
  assert.deepEqual(env.rows('land-owners-list'), [], 'the late answer was not taken for this parcel');
  assert.equal(env.count('requestParcelObjectOwners'), 2, 'this parcel is asked for its own count');
  assert.equal(env.field('land-owners-status').textContent, 'Searching...');
  await stale.fire('click');
  assert.equal(env.pending.confirm, null, 'nor does the old row ask once the tab is back');

  // Nothing was asked for yet on a parcel whose Objects pane was never opened.
  const fresh = load();
  await openOn(fresh, parcel(REGION_A, 7), 'general');
  fresh.grid('parcel-object-owners', { owners: [{ id: ANN, isGroup: false, count: 5 }] });
  assert.deepEqual(fresh.rows('land-owners-list'), []);
});

test('names arriving do not paint a count that has not arrived', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'objects');
  env.grid('names-updated');
  assert.equal(env.field('land-owners-status').textContent, 'Searching...',
    'not "no objects": nothing is known yet');
  env.grid('parcel-object-owners', { owners: [{ id: ANN, isGroup: false, count: 5 }] });
  env.grid('names-updated');
  assert.equal(env.rows('land-owners-list').length, 1, 'a count that did arrive is painted again with the names');
});

test('a save that finishes after the avatar moved on does not put another parcel\'s list on screen', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'access');
  listsArrive(env, 7, [ANN, BOB], []);
  env.held.set('updateParcelAccess', []);
  await env.rows('land-allow-list')[0].button.fire('click');
  // The avatar walks into the next region with another tab up; the core
  // confirms the save there, and the list is read back where it stands.
  env.nav.tab = 'chat';
  env.BeeState.patch({ parcel: parcel(REGION_B, 7) });
  env.held.get('updateParcelAccess')[0].resolve({ ok: true });
  await flush();
  assert.equal(env.count('requestParcelAccess'), 2);
  listsArrive(env, 7, [CAT], []);
  // ...and walks back before looking at the Land tab again.
  env.BeeState.patch({ parcel: parcel(REGION_A, 7) });
  env.nav.tab = 'land';
  await env.BeeLand.activate();
  assert.deepEqual(env.rows('land-allow-list'), [], 'the list read next door is not shown as this parcel\'s');
  assert.equal(env.count('requestParcelAccess'), 3);
});

test('a return that finishes after the avatar moved on does not put another parcel\'s count on screen', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'objects');
  env.grid('parcel-object-owners', { owners: [{ id: ANN, isGroup: false, count: 5 }] });
  env.held.set('parcelReturnObjects', []);
  const asking = env.rows('land-owners-list')[0].button.fire('click');
  env.pending.confirm(true);
  await asking;
  env.nav.tab = 'chat';
  env.BeeState.patch({ parcel: parcel(REGION_B, 7) });
  env.held.get('parcelReturnObjects')[0].resolve({ ok: true });
  await flush();
  assert.equal(env.count('requestParcelObjectOwners'), 2, 'the count is taken again where the avatar stands');
  env.grid('parcel-object-owners', { owners: [{ id: CAT, isGroup: false, count: 2 }] });
  env.BeeState.patch({ parcel: parcel(REGION_A, 7) });
  env.nav.tab = 'land';
  await env.BeeLand.activate();
  assert.deepEqual(env.rows('land-owners-list'), [], 'the count taken next door is not shown as this parcel\'s');
  assert.equal(env.count('requestParcelObjectOwners'), 3);
});

test('the experiences of the parcel left are not shown on the parcel arrived at', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'experiences');
  assert.equal(env.count('requestParcelAccess'), 1, 'the pane asks for the lists it shows');
  env.grid('parcel-access', { localId: 7, flags: FLAGS.allowExperience, entries: [{ id: ANN }] });
  env.grid('parcel-access', { localId: 7, flags: FLAGS.blockExperience, entries: [{ id: BOB }] });
  assert.deepEqual(env.rows('land-exp-allow-list').map((r) => r.text), [ANN]);
  assert.deepEqual(env.rows('land-exp-block-list').map((r) => r.text), [BOB]);
  env.BeeState.patch({ parcel: parcel(REGION_B, 7) });
  assert.deepEqual(env.rows('land-exp-allow-list').map((r) => r.text), ['Nobody listed.']);
  assert.deepEqual(env.rows('land-exp-block-list').map((r) => r.text), ['Nobody listed.']);
});

test('after a moment without a known parcel the pane asks again, even for the same parcel', async () => {
  const env = load();
  const here = parcel(REGION_A, 7);
  await openOn(env, here, 'access');
  listsArrive(env, 7, [ANN], []);
  env.BeeState.patch({ parcel: { stub: true } });
  assert.deepEqual(env.rows('land-allow-list'), [], 'nothing of the parcel stays while none is known');
  env.BeeState.patch({ parcel: here });
  assert.equal(env.count('requestParcelAccess'), 2);
  assert.deepEqual(env.rows('land-allow-list'), [], 'and nothing shows until it answers');
});

test('the environment shown is the one of the parcel stood on, whichever answer comes last', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'environment');
  assert.equal(env.count('parcelEnvironment'), 1);
  env.BeeState.patch({ parcel: parcel(REGION_B, 7) });
  assert.equal(env.count('parcelEnvironment'), 2, 'the parcel arrived at is asked for its own');

  // The second answer comes first, the first one late.
  env.pending.environment[1].resolve({ ok: true, isDefault: false, dayName: 'Dusk over B' });
  await flush();
  env.pending.environment[0].resolve({ ok: true, isDefault: false, dayName: 'Noon over A' });
  await flush();
  assert.match(env.field('land-env-summary').innerHTML, /Dusk over B/);
  assert.doesNotMatch(env.field('land-env-summary').innerHTML, /Noon over A/);

  // Nor does a late failure wipe what the parcel stood on answered.
  const other = load();
  await openOn(other, parcel(REGION_A, 7), 'environment');
  other.BeeState.patch({ parcel: parcel(REGION_B, 7) });
  other.pending.environment[1].resolve({ ok: true, isDefault: true, dayName: 'Dawn over B' });
  await flush();
  other.pending.environment[0].reject(new Error('gone'));
  await flush();
  assert.match(other.field('land-env-summary').innerHTML, /Dawn over B/);

  // An answer that comes once no parcel is known any more paints nothing.
  const cleared = load();
  await openOn(cleared, parcel(REGION_A, 7), 'environment');
  cleared.BeeState.patch({ parcel: { stub: true } });
  cleared.pending.environment[0].resolve({ ok: true, isDefault: false, dayName: 'Noon over A' });
  await flush();
  assert.equal(cleared.field('land-env-summary').innerHTML, '');

  // Asked twice on one parcel, the answer shown is the one to the second
  // question, though the first comes later.
  const again = load();
  await openOn(again, parcel(REGION_A, 7), 'environment');
  await again.field('land-env-refresh').fire('click');
  assert.equal(again.count('parcelEnvironment'), 2);
  again.pending.environment[1].resolve({ ok: true, isDefault: false, dayName: 'Second look' });
  await flush();
  again.pending.environment[0].resolve({ ok: true, isDefault: false, dayName: 'First look' });
  await flush();
  assert.match(again.field('land-env-summary').innerHTML, /Second look/);
});

test('back on the tab the environment is the one of the parcel now stood on', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'environment');
  env.pending.environment[0].resolve({ ok: true, isDefault: false, dayName: 'Noon over A' });
  await flush();
  assert.match(env.field('land-env-summary').innerHTML, /Noon over A/);
  env.nav.tab = 'chat';
  env.BeeState.patch({ parcel: parcel(REGION_B, 7) });
  env.nav.tab = 'land';
  await env.BeeLand.activate();
  assert.equal(env.count('parcelEnvironment'), 2);
  assert.doesNotMatch(env.field('land-env-summary').innerHTML, /Noon over A/);
  env.pending.environment[1].resolve({ ok: true, isDefault: false, dayName: 'Dusk over B' });
  await flush();
  // Coming back to the same parcel asks for nothing: what is on screen holds.
  env.nav.tab = 'chat';
  env.nav.tab = 'land';
  await env.BeeLand.activate();
  assert.equal(env.count('parcelEnvironment'), 2);
  assert.match(env.field('land-env-summary').innerHTML, /Dusk over B/);
});

test('the covenant follows the region, not the parcel', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'covenant');
  assert.equal(env.count('requestCovenant'), 1);
  env.grid('covenant', { estateName: 'Mainland', covenantId: ANN, timestamp: 0 });
  assert.equal(env.field('land-estate-name').value, 'Mainland');

  // Another parcel of the same region: the covenant on screen still holds.
  env.BeeState.patch({ parcel: parcel(REGION_A, 8) });
  assert.equal(env.count('requestCovenant'), 1);
  assert.equal(env.field('land-estate-name').value, 'Mainland');

  // Another region: the old estate's covenant goes, the new one is asked for.
  env.BeeState.patch({ parcel: parcel(REGION_B, 8) });
  assert.equal(env.field('land-estate-name').value, '', 'the covenant of the region left is not shown here');
  assert.equal(env.count('requestCovenant'), 2);
  assert.equal(env.count('fetchCovenantText'), 2);
});

test('a covenant left behind is replaced when its pane is next opened', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'covenant');
  env.grid('covenant', { estateName: 'Mainland', covenantId: ANN, timestamp: 0 });
  await env.pane('general');
  env.BeeState.patch({ parcel: parcel(REGION_B, 3) });
  assert.equal(env.count('requestCovenant'), 1, 'nothing is asked for a pane that is not on screen');
  await env.pane('covenant');
  assert.equal(env.count('requestCovenant'), 2);
  assert.equal(env.field('land-estate-name').value, '');
  // Opened again in the same region, the covenant on screen is kept.
  await env.pane('general');
  await env.pane('covenant');
  assert.equal(env.count('requestCovenant'), 2);
});

test('a parcel whose region is not known has its covenant asked for all the same', async () => {
  const env = load();
  const here = parcel(undefined, 7);
  await openOn(env, here, 'covenant');
  assert.equal(env.count('requestCovenant'), 1);
  // Once: opened again, the covenant on screen is kept.
  await env.pane('general');
  await env.pane('covenant');
  assert.equal(env.count('requestCovenant'), 1);
  // Wiped from the screen, it is asked for again.
  env.BeeState.patch({ parcel: { stub: true } });
  env.BeeState.patch({ parcel: here });
  assert.equal(env.count('requestCovenant'), 2);
});

test('a covenant wiped from the screen is asked for again, in the same region too', async () => {
  const env = load();
  const here = parcel(REGION_A, 7);
  await openOn(env, here, 'covenant');
  env.grid('covenant', { estateName: 'Mainland', covenantId: ANN, timestamp: 0 });
  // The parcel is not known for a moment: the whole display is cleared.
  env.BeeState.patch({ parcel: { stub: true } });
  assert.equal(env.field('land-estate-name').value, '');
  env.BeeState.patch({ parcel: here });
  assert.equal(env.count('requestCovenant'), 2);
});

test('a language switch paints again what is known, and nothing that is not', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'covenant');
  env.grid('covenant', { estateName: 'Mainland', covenantId: ANN, timestamp: 0 });
  env.grid('covenant-text', { ok: false, error: 'No covenant text.' });
  await env.pane('environment');
  env.pending.environment[0].resolve({ ok: true, isDefault: false, dayName: 'Noon over A' });
  await flush();
  await env.pane('objects');
  env.grid('parcel-object-owners', { owners: [{ id: ANN, isGroup: false, count: 5 }] });
  await env.pane('access');
  listsArrive(env, 7, [ANN], []);
  // The words of the new language are marked, to tell them from the old.
  env.language('~');
  assert.equal(env.field('land-estate-name').value, 'Mainland');
  assert.equal(env.field('land-covenant-text').value, 'No covenant text.');
  assert.match(env.field('land-env-summary').innerHTML, /Noon over A/);
  assert.match(env.rows('land-owners-list')[0].text, /^~.*5/);
  assert.deepEqual(env.rows('land-allow-list').map((r) => r.text), [ANN]);
  assert.equal(env.rows('land-allow-list')[0].button.textContent, '~Remove');
  assert.deepEqual(env.rows('land-ban-list').map((r) => r.text), ['~Nobody listed.']);

  // In another region none of that is known any more.
  env.BeeState.patch({ parcel: parcel(REGION_B, 3) });
  await env.pane('covenant');
  env.language();
  assert.equal(env.field('land-estate-name').value, '');
  assert.equal(env.field('land-covenant-text').value, '');
  assert.equal(env.field('land-env-summary').innerHTML, '');
  assert.deepEqual(env.rows('land-owners-list'), []);
  assert.deepEqual(env.rows('land-allow-list'), []);
  assert.deepEqual(env.rows('land-ban-list'), [], 'a list not yet read does not say "nobody"');

  // A look at the environment that failed is not papered over with the
  // answer before it.
  const failed = load();
  await openOn(failed, parcel(REGION_A, 7), 'environment');
  failed.pending.environment[0].resolve({ ok: true, isDefault: false, dayName: 'Noon over A' });
  await flush();
  await failed.field('land-env-refresh').fire('click');
  failed.pending.environment[1].reject(new Error('gone'));
  await flush();
  failed.language('~');
  assert.doesNotMatch(failed.field('land-env-summary').innerHTML, /Noon over A/);
  assert.match(failed.field('land-env-summary').innerHTML, /field-hint/);
});

test('panes emptied while the tab was away are filled when it comes back', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'access');
  listsArrive(env, 7, [ANN], []);
  env.nav.tab = 'chat';
  // Something applies the next parcel while the tab is away (an arrival, a save).
  const next = parcel(REGION_B, 7);
  env.BeeState.patch({ parcel: next });
  env.BeeLand.applyParcel(next);
  assert.deepEqual(env.rows('land-allow-list'), []);
  assert.equal(env.count('requestParcelAccess'), 1, 'nothing is asked for a tab that is not on screen');
  env.nav.tab = 'land';
  await env.BeeLand.activate();
  assert.equal(env.count('requestParcelAccess'), 2, 'the pane on screen asks for this parcel\'s lists');
});

test('when the session ends nothing of a parcel stays on screen', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7), 'access');
  listsArrive(env, 7, [ANN], [BOB]);
  env.grid('parcel-access', { localId: 7, flags: FLAGS.allowExperience, entries: [{ id: CAT }] });
  assert.deepEqual(env.rows('land-exp-allow-list').map((r) => r.text), [CAT]);
  const stale = env.rows('land-allow-list')[0].button;
  await env.pane('objects');
  env.grid('parcel-object-owners', { owners: [] });
  assert.equal(env.field('land-owners-status').textContent, 'No objects from other residents.');
  env.BeeState.reset();
  assert.deepEqual(env.rows('land-allow-list'), []);
  assert.deepEqual(env.rows('land-ban-list'), []);
  assert.deepEqual(env.rows('land-exp-allow-list').map((r) => r.text), ['Nobody listed.']);
  assert.equal(env.field('land-owners-status').textContent, '');
  assert.equal(env.field('land-allow-add').disabled, true);
  await stale.fire('click');
  assert.deepEqual(updates(env), []);
});

// --- What a parcel's description leaves out --------------------------------

const OWN_ID = 'cccccccc-0000-0000-0000-00000000000c';

test('a parcel\'s own id and traffic are asked for when the tab opens on it, and again on the next parcel', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7));
  assert.equal(env.count('requestParcelDwell'), 1, 'asked when the tab opens');

  // The answer is the parcel said again, with the two in it: they are shown,
  // and nothing more is asked.
  env.BeeState.takeParcel(parcel(REGION_A, 7, { parcelId: OWN_ID, dwell: 123.4 }));
  assert.equal(env.field('land-uuid').value, OWN_ID);
  assert.equal(env.field('land-traffic').value, '123');
  assert.equal(env.count('requestParcelDwell'), 1, 'what was asked for has arrived');

  // The avatar walks onto the next parcel. Nothing of the one left is shown
  // for it, and its own are asked for.
  env.BeeState.takeParcel(parcel(REGION_A, 8));
  assert.equal(env.field('land-uuid').value, '');
  assert.equal(env.field('land-traffic').value, '');
  assert.equal(env.count('requestParcelDwell'), 2);
});

test('nothing is asked about a parcel that is not known yet, or for a tab that is not on screen', async () => {
  const env = load();
  await openOn(env, { stub: true, localId: 0 });
  assert.equal(env.count('requestParcelDwell'), 0, 'there is no parcel to ask about');
  env.BeeState.takeParcel(parcel(REGION_A, 7));
  assert.equal(env.count('requestParcelDwell'), 1, 'the parcel has arrived under the open tab');

  // Away from the tab parcels come and go unasked, an arrival included.
  env.nav.tab = 'chat';
  env.BeeState.takeParcel(parcel(REGION_A, 8));
  env.grid('teleport-finish', {});
  await flush();
  assert.equal(env.count('requestParcelDwell'), 1);
  // Every return to the tab asks: traffic moves.
  env.nav.tab = 'land';
  await env.BeeLand.activate();
  assert.equal(env.count('requestParcelDwell'), 2);
  await env.BeeLand.activate();
  assert.equal(env.count('requestParcelDwell'), 3);
});

test('the Refresh button asks for the traffic again, and a question turned down shows no error', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7));
  assert.equal(env.count('requestParcelDwell'), 1);
  await env.field('land-refresh').fire('click');
  assert.equal(env.count('requestParcelDwell'), 2);

  env.refused.set('requestParcelDwell', 'No active session');
  await env.field('land-refresh').fire('click');
  await flush();
  assert.equal(env.count('requestParcelDwell'), 3);
  assert.deepEqual(env.toasts, []);
});

// --- The landing point chosen with the buttons ----------------------------

// A landing point as the core describes it: the exact place, and the same in
// whole metres for the eye. A place of zeros is no landing point.
function landing(x, y, z) {
  return {
    userLocation: { x, y, z }, userLookAt: { x: 0, y: 1, z: 0 },
    landingPoint: { x: Math.round(x), y: Math.round(y), z: Math.round(z) }
  };
}

// The user presses Apply Changes; a save is the parcel handed to the core.
async function apply(env) {
  await env.field('land-form').fire('submit', { preventDefault() {} });
  await flush();
}
const saves = (env) => env.calls.filter((c) => c[0] === 'updateParcel').map((c) => c[1]);

test('a landing point chosen stays chosen until it is saved, whatever is said of the parcel meanwhile', async () => {
  const env = load();
  const home = parcel(REGION_A, 7, Object.assign({ landingType: 2 }, landing(0, 0, 0)));
  await openOn(env, home);
  assert.equal(env.field('land-landing').value, '', 'a parcel without a landing point shows none');
  assert.equal(env.field('land-landing-type').value, '2');

  env.BeeState.patch({ position: { x: 10.4, y: 20.6, z: 30.2 } });
  await env.field('land-landing-set').fire('click');
  assert.equal(env.field('land-landing').value, '10, 21, 30', 'shown at once, in whole metres');
  assert.equal(env.field('land-landing-type').value, '1', 'and arrivals are sent to it');
  assert.deepEqual(env.toasts.pop(), ['info', 'Landing point staged - press Apply Changes to save.']);

  // The parcel is said again - its own id and its traffic arrive - and the
  // sim's word of it still has no landing point: the choice stays.
  env.BeeState.takeParcel(Object.assign({}, home, { parcelId: OWN_ID, dwell: 5 }));
  assert.equal(env.field('land-landing').value, '10, 21, 30');
  assert.equal(env.field('land-landing-type').value, '1');
  assert.equal(env.field('land-uuid').value, OWN_ID);

  await apply(env);
  assert.equal(saves(env).length, 1);
  assert.deepEqual(saves(env)[0].userLocation, { x: 10.4, y: 20.6, z: 30.2 }, 'the exact place is saved');
  assert.deepEqual(saves(env)[0].userLookAt, { x: 1, y: 0, z: 0 });
  assert.equal(saves(env)[0].landingType, 1);
  assert.equal(saves(env)[0].parcelId, OWN_ID, 'with the rest of the parcel as it is known by then');
  assert.deepEqual(env.toasts.pop(), ['success', 'Parcel updated']);

  // Once saved it is the parcel's own, and the parcel is followed again.
  env.BeeState.takeParcel(Object.assign({}, home, { landingType: 1 }, landing(50, 60, 70)));
  assert.equal(env.field('land-landing').value, '50, 60, 70');
  await apply(env);
  assert.deepEqual(saves(env)[1].userLocation, { x: 50, y: 60, z: 70 });
});

test('a new landing point is kept on a parcel that already sends arrivals to one', async () => {
  const env = load();
  const home = parcel(REGION_A, 7, Object.assign({ landingType: 1 }, landing(5, 6, 7)));
  await openOn(env, home);
  assert.equal(env.field('land-landing').value, '5, 6, 7');
  env.BeeState.patch({ position: { x: 100, y: 110, z: 22.5 } });
  await env.field('land-landing-set').fire('click');
  // No control differs from the parcel here: the form counts as untouched,
  // and is filled again from every description of the parcel.
  env.BeeState.takeParcel(Object.assign({}, home, { dwell: 9 }));
  assert.equal(env.field('land-traffic').value, '9');
  assert.equal(env.field('land-landing').value, '100, 110, 23');
  await apply(env);
  assert.deepEqual(saves(env)[0].userLocation, { x: 100, y: 110, z: 22.5 });
  assert.deepEqual(saves(env)[0].userLookAt, { x: 1, y: 0, z: 0 });
});

test('a landing point cleared stays cleared until it is saved', async () => {
  const env = load();
  const home = parcel(REGION_A, 7, Object.assign({ landingType: 1 }, landing(5, 6, 7)));
  await openOn(env, home);
  await env.field('land-landing-clear').fire('click');
  assert.equal(env.field('land-landing').value, '');
  assert.deepEqual(env.toasts.pop(), ['info', 'Landing point cleared - press Apply Changes to save.']);
  env.BeeState.takeParcel(Object.assign({}, home, { dwell: 9 }));
  assert.equal(env.field('land-landing').value, '', 'the parcel said again does not bring it back');
  await apply(env);
  assert.deepEqual(saves(env)[0].userLocation, { x: 0, y: 0, z: 0 });
  assert.deepEqual(saves(env)[0].userLookAt, { x: 0, y: 0, z: 0 });
  assert.equal(saves(env)[0].landingType, 1, 'where arrivals go is the select\'s to say');
});

test('a landing point chosen goes with the parcel it was chosen on, and with a Refresh', async () => {
  const env = load();
  const home = parcel(REGION_A, 7, Object.assign({ landingType: 1 }, landing(5, 6, 7)));
  const next = parcel(REGION_B, 7, Object.assign({ landingType: 1 }, landing(40, 41, 42)));
  await openOn(env, home);
  env.BeeState.patch({ position: { x: 100, y: 110, z: 22 } });
  await env.field('land-landing-set').fire('click');

  // Carried on to a parcel numbered alike: its own point shows, and is what
  // a save there sends.
  env.BeeState.takeParcel(next);
  assert.equal(env.field('land-landing').value, '40, 41, 42');
  await apply(env);
  assert.deepEqual(saves(env)[0].userLocation, { x: 40, y: 41, z: 42 });
  // Back on the first parcel the choice has not waited there.
  env.BeeState.takeParcel(home);
  assert.equal(env.field('land-landing').value, '5, 6, 7');

  // Refresh drops every edit, this one with them.
  await env.field('land-landing-set').fire('click');
  assert.equal(env.field('land-landing').value, '100, 110, 22');
  await env.field('land-refresh').fire('click');
  assert.equal(env.field('land-landing').value, '5, 6, 7');
  await apply(env);
  assert.deepEqual(saves(env)[1].userLocation, { x: 5, y: 6, z: 7 });
});

test('a landing point chosen is still there after a save that was turned down', async () => {
  const env = load();
  const home = parcel(REGION_A, 7, Object.assign({ landingType: 1 }, landing(5, 6, 7)));
  await openOn(env, home);
  env.BeeState.patch({ position: { x: 100, y: 110, z: 22 } });
  await env.field('land-landing-set').fire('click');
  env.toasts.length = 0;
  env.refused.set('updateParcel', 'No.');
  await apply(env);
  assert.deepEqual(env.toasts, [['error', 'No.']]);
  assert.equal(env.field('land-landing').value, '100, 110, 22');
  env.refused.delete('updateParcel');
  await apply(env);
  assert.deepEqual(saves(env)[1].userLocation, { x: 100, y: 110, z: 22 });
});

test('a place of exactly zero is no landing point, and any other place is one', () => {
  const { BeeLand, field } = load();
  for (const [x, y, z] of [[12, 0, 0], [0, 21, 0], [0, 0, 25]]) {
    BeeLand.applyParcel(parcel(REGION_A, 7, landing(x, y, z)));
    assert.equal(field('land-landing').value, x + ', ' + y + ', ' + z);
  }
  BeeLand.applyParcel(parcel(REGION_A, 7, landing(0, 0, 0)));
  assert.equal(field('land-landing').value, '');
  // The exact place decides, not the whole metres shown.
  BeeLand.applyParcel(parcel(REGION_A, 7, landing(0.3, 0.2, 0.4)));
  assert.equal(field('land-landing').value, '0, 0, 0');
});

// --- What changes a parcel names the parcel meant --------------------------

const GROUP = '55555555-5555-5555-5555-555555555555';

// The buttons that ask first, the command a yes sends, and what it says
// besides the parcel when the parcel has these terms.
const TERMS = { forSale: true, salePrice: 100, sellPasses: true, passPrice: 5, passHours: 2, groupId: GROUP };
const QUESTIONS = [
  ['land-abandon', 'parcelRelease', []],
  ['land-deed', 'parcelDeedToGroup', [GROUP]],
  ['land-buy', 'parcelBuy', [100, 512]],
  ['land-buy-pass', 'parcelBuyPass', [5, 2]]
];

test('the yes to a question about a parcel is carried out on that parcel, wherever the avatar is by then', async () => {
  // While the question is up the avatar can be carried on - a teleport that
  // was under way, a ride across a border - onto a parcel numbered alike. The
  // yes was about the parcel the question showed: that one is named to the
  // core, with the terms the question showed, and the core then acts on it
  // or not at all.
  const there = {
    forSale: true, salePrice: 900, area: 1024, sellPasses: true, passPrice: 50, passHours: 20,
    groupId: '66666666-6666-6666-6666-666666666666'
  };
  for (const [button, command, rest] of QUESTIONS) {
    const env = load();
    await openOn(env, parcel(REGION_A, 7, TERMS));
    const asking = env.field(button).fire('click');
    env.BeeState.patch({ parcel: parcel(REGION_B, 7, there) });
    env.pending.confirm(true);
    await asking;
    assert.deepEqual(sent(env, command), [[command, REGION_A, 7, ...rest]], button);
  }
});

test('a no to a question about a parcel changes nothing and says nothing', async () => {
  for (const [button, command] of QUESTIONS) {
    const env = load();
    await openOn(env, parcel(REGION_A, 7, TERMS));
    env.toasts.length = 0;
    const asking = env.field(button).fire('click');
    env.pending.confirm(false);
    await asking;
    await flush();
    assert.deepEqual(sent(env, command), [], button);
    assert.deepEqual(env.toasts, [], button);
  }
});

test('a new autoreturn time is saved on the parcel whose form it was typed into', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7, { otherCleanTime: 10 }));
  env.field('land-autoreturn').value = '30';
  await env.field('land-autoreturn').fire('change');
  assert.deepEqual(sent(env, 'parcelSetAutoreturn'), [['parcelSetAutoreturn', REGION_A, 7, 30]]);
  assert.deepEqual(env.toasts.pop(), ['success', 'Autoreturn saved.']);
  assert.equal(env.BeeState.get().parcel.otherCleanTime, 30);
});

// An autoreturn time typed in and on its way to the core, with the answer
// still to come.
async function autoreturnOnItsWay(env, typed) {
  env.held.set('parcelSetAutoreturn', []);
  env.field('land-autoreturn').value = typed;
  await env.field('land-autoreturn').fire('change');
  return env.held.get('parcelSetAutoreturn')[0];
}

test('a saved autoreturn time is noted on the parcel as it is known by then', async () => {
  // The same parcel, told anew by the grid while the save was on its way:
  // what the grid said stays, and only the time is noted on it.
  const env = load();
  await openOn(env, parcel(REGION_A, 7, { otherCleanTime: 10 }));
  const save = await autoreturnOnItsWay(env, '30');
  env.BeeState.patch({ parcel: parcel(REGION_A, 7, { otherCleanTime: 10, name: 'Renamed', primsUsed: 9 }) });
  save.resolve({ ok: true });
  await flush();
  const held = env.BeeState.get().parcel;
  assert.deepEqual([held.name, held.primsUsed, held.otherCleanTime], ['Renamed', 9, 30]);
  assert.deepEqual(env.toasts.pop(), ['success', 'Autoreturn saved.']);
});

test('a saved autoreturn time is not written onto another parcel, nor onto none', async () => {
  // The avatar walked on, or was carried over a border onto a parcel numbered
  // alike, while the save was on its way: the parcel stood on stays as it is.
  for (const where of [parcel(REGION_A, 8, { otherCleanTime: 5 }), parcel(REGION_B, 7, { otherCleanTime: 5 })]) {
    const env = load();
    await openOn(env, parcel(REGION_A, 7, { otherCleanTime: 10 }));
    const save = await autoreturnOnItsWay(env, '30');
    env.BeeState.patch({ parcel: where });
    save.resolve({ ok: true });
    await flush();
    assert.deepEqual(env.BeeState.get().parcel, where);
    assert.equal(env.field('land-autoreturn').value, '5');
    assert.deepEqual(env.toasts.pop(), ['success', 'Autoreturn saved.'], 'the save itself did go through');
  }

  // The session ended meanwhile: no parcel comes back into a state that holds none.
  const gone = load();
  await openOn(gone, parcel(REGION_A, 7, { otherCleanTime: 10 }));
  const save = await autoreturnOnItsWay(gone, '30');
  gone.BeeState.patch({ parcel: null });
  save.resolve({ ok: true });
  await flush();
  assert.equal(gone.BeeState.get().parcel, null);
});

test('an autoreturn time saved on its own does not leave the form looking edited', async () => {
  // Were the control still counted as an edit, what the grid says next about
  // the parcel would not reach the fields a user can type into.
  const env = load();
  await openOn(env, parcel(REGION_A, 7, { otherCleanTime: 10 }));
  env.field('land-autoreturn').value = '30';
  await env.field('land-autoreturn').fire('change');
  await flush();
  env.BeeState.patch({ parcel: parcel(REGION_A, 7, { otherCleanTime: 30, name: 'Renamed' }) });
  assert.equal(env.field('land-name').value, 'Renamed');

  // A save the core refuses leaves the time typed in as the edit it still is.
  const refused = load();
  await openOn(refused, parcel(REGION_A, 7, { otherCleanTime: 10 }));
  refused.refused.set('parcelSetAutoreturn', 'No.');
  refused.field('land-autoreturn').value = '30';
  await refused.field('land-autoreturn').fire('change');
  await flush();
  assert.deepEqual(refused.toasts.pop(), ['error', 'No.']);
  assert.equal(refused.BeeState.get().parcel.otherCleanTime, 10);
  refused.BeeState.patch({ parcel: parcel(REGION_A, 7, { otherCleanTime: 10, name: 'Renamed' }) });
  assert.equal(refused.field('land-autoreturn').value, '30');
  assert.equal(refused.field('land-name').value, 'Plot 7', 'an edit in progress is not trampled');
});

test('an autoreturn time is saved in whole minutes, and one that changes nothing is not sent', async () => {
  const env = load();
  await openOn(env, parcel(REGION_A, 7, { otherCleanTime: 10 }));
  for (const typed of ['10', '10.9', ' 10 ']) {
    env.field('land-autoreturn').value = typed;
    await env.field('land-autoreturn').fire('change');
  }
  assert.deepEqual(sent(env, 'parcelSetAutoreturn'), []);
  env.field('land-autoreturn').value = '2.5';
  await env.field('land-autoreturn').fire('change');
  assert.deepEqual(sent(env, 'parcelSetAutoreturn'), [['parcelSetAutoreturn', REGION_A, 7, 2]]);

  // Less than nothing, or a field emptied, is no autoreturn.
  for (const typed of ['-5', '']) {
    const off = load();
    await openOn(off, parcel(REGION_A, 7, { otherCleanTime: 10 }));
    off.field('land-autoreturn').value = typed;
    await off.field('land-autoreturn').fire('change');
    assert.deepEqual(sent(off, 'parcelSetAutoreturn'), [['parcelSetAutoreturn', REGION_A, 7, 0]], typed);
  }

  // A parcel that is somebody else's to change is asked nothing.
  const theirs = load();
  await openOn(theirs, parcel(REGION_A, 7, { otherCleanTime: 10, canEdit: false }));
  theirs.field('land-autoreturn').value = '30';
  await theirs.field('land-autoreturn').fire('change');
  assert.deepEqual(sent(theirs, 'parcelSetAutoreturn'), []);
});
