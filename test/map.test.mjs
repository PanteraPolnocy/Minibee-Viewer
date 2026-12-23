// The place chosen on the map and the location field: src/js/ui/map.ts.
//
// A tile can be chosen before its region has a name. The words shown for it
// then are for reading - every language has its own - and no address is made
// of them: the field is left empty, the place is gone to by where it lies on
// the grid, and the name is filled in when it turns up. The field is the
// page's to write only while it holds what the page wrote there itself.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { loadBeeModule, englishOnlyI18n } from './load-module.mjs';

const LANG_DIR = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src', 'lang');
const LANGS = fs.readdirSync(LANG_DIR)
  .filter((name) => name.endsWith('.json'))
  .map((name) => name.slice(0, -'.json'.length))
  .sort();

const CORAL = 'https://maps.secondlife.com/secondlife/Coral%20Reach/';
const settled = () => new Promise((resolve) => setImmediate(resolve));

// English, but for the words a region without a name is shown under: those
// are the language's own.
function i18nOf(code) {
  const english = englishOnlyI18n();
  const words = JSON.parse(fs.readFileSync(path.join(LANG_DIR, code + '.json'), 'utf8'));
  const unnamed = (x, y) => String(words['map.regionAt']).replace('{x}', String(x)).replace('{y}', String(y));
  const t = (key, params) => (key === 'map.regionAt' ? unnamed(params.x, params.y) : english.t(key, params));
  return { i18n: Object.assign({}, english, { t }), unnamed };
}

function node() {
  const listeners = {};
  return {
    textContent: '', value: '', title: '', disabled: false, dataset: {}, style: {},
    classList: { add() {}, remove() {}, toggle() {}, contains: () => false },
    setAttribute() {},
    querySelectorAll: () => [],
    addEventListener(type, fn) { (listeners[type] = listeners[type] || []).push(fn); },
    fire(type, event) {
      return Promise.all((listeners[type] || []).map((fn) => fn(event || { preventDefault() {}, stopPropagation() {} })));
    }
  };
}

// The map page in one language, with what it asked of the transport.
function boot(code, answers = {}) {
  const { i18n, unnamed } = i18nOf(code);
  const nodes = {};
  const handlers = {};
  const asked = [];
  const toasts = [];
  const tabs = [];
  const document = {
    // No viewport: the tiles are never drawn, which these tests do not look at.
    getElementById(id) { return id === 'map-viewport' ? null : (nodes[id] || (nodes[id] = node())); },
    createElement: () => node()
  };
  const state = { activeTab: 'chat', radar: [] };
  const BeeSlurl = loadBeeModule('js/core/sl-slurl.ts', 'BeeSlurl', { window: {}, document: {}, BeeI18n: i18n });
  const map = loadBeeModule('js/ui/map.ts', 'BeeMap', {
    window: { addEventListener() {}, setTimeout: () => 0 },
    document,
    BeeI18n: i18n,
    BeeSlurl,
    BeeState: {
      on() {},
      get: () => state,
      patch(change) { Object.assign(state, change); },
      gridOnline: () => true
    },
    BeeUtils: {
      clamp: (value, low, high) => Math.min(high, Math.max(low, value)),
      debounce: (fn) => fn,
      errText: (err) => (err && err.message) || '',
      showToast(text, kind) { toasts.push([kind, text]); }
    },
    BeeBridge: {},
    BeeNavigation: { switchTab(tab) { tabs.push(tab); } },
    BeeTransport: {
      on(name, fn) { (handlers[name] = handlers[name] || []).push(fn); },
      getMapServerUrl: () => '',
      requestMapArea: () => Promise.resolve([]),
      resolveLocation(input) {
        asked.push(['resolveLocation', input]);
        return Promise.resolve(answers.resolveLocation(input));
      },
      teleportTo(target) {
        asked.push(['teleportTo', Object.assign({}, target)]);
        return Promise.resolve(target);
      }
    }
  });
  map.init();
  const field = nodes['map-location-input'];
  return {
    map,
    asked,
    toasts,
    tabs,
    unnamed,
    field: () => field.value,
    info: () => nodes['map-info'].textContent,
    type(text) { field.value = text; },
    send(name, data) { (handlers[name] || []).forEach((fn) => fn(data)); },
    // A tile a quarter of the way in from its left and bottom edges.
    click(gridX, gridY) {
      return nodes['map-canvas'].fire('click', {
        clientX: 64, clientY: 192,
        target: {
          closest: () => ({
            dataset: { gridX: String(gridX), gridY: String(gridY) },
            getBoundingClientRect: () => ({ left: 0, top: 0, width: 256, height: 256 })
          })
        }
      });
    },
    teleport: () => nodes['map-teleport'].fire('click'),
    async go() {
      await nodes['map-form'].fire('submit');
      await settled();
    }
  };
}

test('a tile chosen before its region is named is gone to by its place on the grid, in every language', async () => {
  assert.ok(LANGS.length > 30, 'the language files are found');
  for (const code of LANGS) {
    const page = boot(code);
    page.click(1000, 1000);
    assert.equal(page.info(), page.unnamed(1000, 1000) + ' (64, 64, 25)', code);
    assert.equal(page.field(), '', code + ': no address is made of the words shown');

    await page.teleport();
    assert.deepEqual(page.asked, [
      ['teleportTo', { regionName: '', gridX: 1000, gridY: 1000, x: 64, y: 64, z: 25 }]
    ], code);

    // The name turns up: the selection and the field take it.
    page.send('map-blocks', [{ gridX: 1000, gridY: 1000, name: 'Coral Reach', access: 13, agents: 2 }]);
    assert.equal(page.info(), 'Coral Reach (64, 64, 25)', code);
    assert.equal(page.field(), CORAL + '64/64/25', code);
  }
});

test('an arrival that names no region is named when the region says who it is, in every language', () => {
  for (const [turn, code] of LANGS.entries()) {
    const page = boot(code);
    // A place chosen in some other region - beside this one, or above it -
    // does not travel along.
    if (turn % 2) page.click(1000, 1050); else page.click(1100, 1000);
    page.send('teleport-finish', { gridX: 1100, gridY: 1050 });
    assert.equal(page.info(), page.unnamed(1100, 1050) + ' (128, 128, 25)', code);
    page.send('region', { name: 'Coral Reach', x: 1100, y: 1050 });
    assert.equal(page.info(), 'Coral Reach (128, 128, 25)', code);
    // The arrival said no place within the region: its middle stands for it.
    assert.equal(page.field(), CORAL + '128/128/25', code);
  }
});

test('a name that turns up is not written over what has been typed', () => {
  const page = boot('en');
  page.click(1000, 1000);
  page.type('Ahern');
  page.send('map-blocks', [{ gridX: 1000, gridY: 1000, name: 'Coral Reach' }]);
  assert.equal(page.info(), 'Coral Reach (64, 64, 25)');
  assert.equal(page.field(), 'Ahern');

  // Nor is a later word about a tile that has its name already.
  page.click(1000, 1000);
  assert.equal(page.field(), CORAL + '64/64/25');
  page.send('map-blocks', [{ gridX: 1000, gridY: 1000, name: 'Coral Reach', agents: 3 }]);
  assert.equal(page.field(), CORAL + '64/64/25');
  page.type('Ahern/1/2/3');
  page.send('map-blocks', [{ gridX: 1000, gridY: 1000, name: 'Coral Reach', agents: 4 }]);
  assert.equal(page.field(), 'Ahern/1/2/3');
});

test('a place shown without a region name does not leave the place before it in the field', async () => {
  const page = boot('en');
  page.send('map-blocks', [{ gridX: 1000, gridY: 1000, name: 'Coral Reach' }]);
  page.click(1000, 1000);
  assert.equal(page.field(), CORAL + '64/64/25');

  page.map.showLocation({ regionName: '', gridX: 1100, gridY: 1050, x: 10, y: 20, z: 30 });
  assert.equal(page.info(), page.unnamed(1100, 1050) + ' (10, 20, 30)');
  assert.equal(page.field(), '');
  await page.teleport();
  assert.deepEqual(page.asked, [
    ['teleportTo', { regionName: '', gridX: 1100, gridY: 1050, x: 10, y: 20, z: 30 }]
  ]);
});

test('a named place goes by its address, and the field takes the name as the grid spells it', async () => {
  const found = { regionName: 'Coral Reach', gridX: 1000, gridY: 1000, x: 10, y: 20, z: 30 };
  const page = boot('en', { resolveLocation: () => Object.assign({}, found) });
  page.send('map-blocks', [{ gridX: 1000, gridY: 1000, name: 'Coral Reach' }]);
  page.click(1000, 1000);
  await page.teleport();
  assert.deepEqual(page.asked, [
    ['resolveLocation', CORAL + '64/64/25'],
    ['teleportTo', found]
  ]);
  assert.equal(page.field(), CORAL + '10/20/30');

  // The arrival says which region, not where in it: the place chosen stays
  // chosen when the region then says who it is.
  page.send('teleport-finish', { gridX: 1000, gridY: 1000, regionName: 'Coral Reach' });
  page.send('position', { position: { x: 11, y: 21, z: 31 }, region: { name: 'Coral Reach', x: 1000, y: 1000 } });
  assert.equal(page.info(), 'Coral Reach (10, 20, 30)');
  assert.equal(page.field(), CORAL + '10/20/30');

  // Typed, then looked at before going there.
  page.type('coral reach/10/20/30');
  await page.go();
  assert.equal(page.field(), CORAL + '10/20/30');
  assert.equal(page.info(), 'Coral Reach (10, 20, 30)');

  // Asked for by name from elsewhere in the page.
  page.type('');
  page.map.showLocation('coral reach/10/20/30');
  await settled();
  assert.equal(page.field(), CORAL + '10/20/30');
});

// A link pressed in a line of chat is handed to the map as it was written.
test('a command link is shown by the place it names, and one that names none is not looked up', async () => {
  const found = { regionName: 'Coral Reach', gridX: 1000, gridY: 1000, x: 10, y: 20, z: 30 };
  for (const link of [
    'secondlife:///app/teleport/Coral%20Reach/10/20/30',
    'secondlife:///app/worldmap/Coral%20Reach/10/20/30',
    'secondlife:///app/region/Coral%20Reach/10/20/30'
  ]) {
    const page = boot('en', { resolveLocation: () => Object.assign({}, found) });
    page.map.showLocation(link);
    await settled();
    assert.equal(page.asked.length, 1, link);
    const [what, place] = page.asked[0];
    assert.deepEqual([what, place.regionName, place.x, place.y, place.z],
      ['resolveLocation', 'Coral Reach', 10, 20, 30], link);
    assert.deepEqual(page.tabs, ['map'], link);
    assert.deepEqual(page.toasts, [], link);
    assert.equal(page.field(), CORAL + '10/20/30', link);
  }

  // A command that names no place is no region called by its own name:
  // nothing is looked up, and the tab on screen stays.
  for (const link of [
    'secondlife:///app/objectim/11223344-5566-7788-99aa-bbccddeeff00?name=Box',
    'secondlife:///app/maptrackavatar/11223344-5566-7788-99aa-bbccddeeff00',
    'secondlife:///app/teleport'
  ]) {
    const page = boot('en', { resolveLocation: () => assert.fail('looked up ' + link) });
    page.map.showLocation(link);
    await settled();
    assert.deepEqual(page.asked, [], link);
    assert.deepEqual(page.tabs, [], link);
    assert.deepEqual(page.toasts, [['error', 'Could not parse SLURL']], link);
  }
});

test('a place typed by where it lies on the grid takes the region\'s name when it turns up', async () => {
  // The address grammar reads "Region 1000,1000" as a place on the grid, in
  // that one spelling whatever the language of the page.
  for (const code of ['en', 'fr', 'ja']) {
    const typed = { regionName: 'Region 1000,1000', gridX: 1000, gridY: 1000, x: 128, y: 128, z: 25 };
    const page = boot(code, { resolveLocation: () => Object.assign({}, typed) });
    page.type('Region 1000,1000');
    await page.go();
    assert.equal(page.field(), 'https://maps.secondlife.com/secondlife/Region%201000,1000/128/128/25', code);
    page.send('map-blocks', [{ gridX: 1000, gridY: 1000, name: 'Coral Reach' }]);
    assert.equal(page.info(), 'Coral Reach (128, 128, 25)', code);
    assert.equal(page.field(), CORAL + '128/128/25', code);
  }
});
