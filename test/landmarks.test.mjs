// The dialog a picked landmark opens: src/js/ui/landmarks.ts.
//
// A landmark says where it points by a region id and a place in the region.
// Two questions turn that into words: the core's place lookup names the parcel
// there, and the parcel is then asked about by its id - once. A place the
// lookup names no parcel for is not asked about at all, and an answer for a
// landmark that has been left writes nothing under the one on show.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { loadBeeModule, englishOnlyI18n } from './load-module.mjs';

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const words = englishOnlyI18n().t;
const BeeSlurl = loadBeeModule('js/core/sl-slurl.ts', 'BeeSlurl', { window: {}, document: {} });

const HOME = { itemId: 'i1', assetId: 'aa000000-0000-0000-0000-000000000001', name: 'Home' };
const SHOP = { itemId: 'i2', assetId: 'bb000000-0000-0000-0000-000000000002', name: 'Shop' };
const REGION = 'cc000000-0000-0000-0000-000000000003';
const PARCEL = 'dd000000-0000-0000-0000-000000000004';

const settled = () => new Promise((resolve) => setImmediate(resolve));

function node() {
  const listeners = {};
  return {
    textContent: '', hidden: false, value: '', open: false, dataset: {}, children: [],
    addEventListener(type, fn) { (listeners[type] = listeners[type] || []).push(fn); },
    fire(type, event) { (listeners[type] || []).forEach((fn) => fn(event || { preventDefault() {} })); },
    appendChild(child) { this.children.push(child); return child; },
    set innerHTML(_html) { this.children = []; },
    showModal() { this.open = true; }
  };
}

// The page with its landmark list loaded, and what the dialog asked.
async function boot(answers) {
  const nodes = {};
  const asked = [];
  const document = {
    getElementById(id) { return nodes[id] || (nodes[id] = node()); },
    createElement() { return node(); }
  };
  const ask = (name) => (...args) => {
    asked.push([name, ...args]);
    const answer = answers[name];
    return Promise.resolve(typeof answer === 'function' ? answer(...args) : answer);
  };
  const landmarks = loadBeeModule('js/ui/landmarks.ts', 'BeeLandmarks', {
    window: {},
    document,
    BeeSlurl,
    BeeState: { on() {}, get: () => ({ activeTab: 'map' }), gridOnline: () => true },
    BeeUtils: {
      dismissDialog(dialog) { dialog.open = false; },
      errText: (err) => (err && err.message) || '',
      showToast() {}
    },
    BeeTransport: {
      on() {},
      listLandmarks: () => Promise.resolve([HOME, SHOP]),
      landmarkInfo: ask('landmarkInfo'),
      remoteParcel: ask('remoteParcel'),
      fetchParcelInfo: ask('fetchParcelInfo'),
      teleportToLandmark: ask('teleportToLandmark')
    }
  });
  landmarks.init();
  landmarks.activate();
  await settled();
  const pick = (row) => nodes['map-landmarks'].fire('click', {
    target: { closest: () => ({ dataset: { assetId: row.assetId } }) }
  });
  const shown = () => ({
    name: nodes['landmark-name'].textContent,
    place: nodes['landmark-place'].textContent,
    slurl: nodes['landmark-slurl'].textContent
  });
  return { nodes, asked, pick, shown };
}

const byRegionId = { ok: true, regionId: REGION, gridX: null, gridY: null, x: 12.5, y: 200, z: 25 };
const details = { parcelId: PARCEL, name: 'Plot', simName: 'Coral Reach', gridX: 1100, gridY: 1050 };

test('the place a landmark points at is looked up, asked about once by its id, and named', async () => {
  const page = await boot({
    landmarkInfo: byRegionId,
    remoteParcel: { ok: true, parcelId: PARCEL },
    fetchParcelInfo: details,
    teleportToLandmark: { ok: true }
  });
  page.pick(HOME);
  assert.deepEqual(page.shown(), { name: 'Home', place: '-', slurl: words('landmarks.lookingUp') });
  assert.equal(page.nodes['landmark-dialog'].open, true);
  await settled();

  assert.deepEqual(page.asked, [
    ['landmarkInfo', HOME.assetId],
    // The landmark knows its region by id only: no grid position to give.
    ['remoteParcel', 0, 0, 12.5, 200, 25, REGION],
    ['fetchParcelInfo', PARCEL]
  ]);
  assert.deepEqual(page.shown(), {
    name: 'Home', place: 'Plot', slurl: 'https://maps.secondlife.com/secondlife/Coral%20Reach/13/200/25'
  });

  // What was learnt goes along with the teleport, so the arrival can be named.
  page.nodes['landmark-form'].fire('submit');
  await settled();
  assert.deepEqual(page.asked[3], ['teleportToLandmark', HOME.assetId,
    { gridX: 1100, gridY: 1050, x: 12.5, y: 200, z: 25, regionName: 'Coral Reach' }]);
  assert.equal(page.nodes['landmark-dialog'].open, false);
});

test('a parcel without a name of its own is shown by its region', async () => {
  const page = await boot({
    landmarkInfo: byRegionId,
    remoteParcel: { ok: true, parcelId: PARCEL },
    fetchParcelInfo: { parcelId: PARCEL, name: '', simName: 'Coral Reach', gridX: 1100, gridY: 1050 }
  });
  page.pick(HOME);
  await settled();
  assert.equal(page.shown().place, 'Coral Reach');
});

test('a place the lookup names no parcel for is not asked about', async () => {
  // An older landmark carries a position on the grid; a newer one only a region id.
  const byGrid = { ok: true, regionId: '', gridX: 1000, gridY: 1001, x: 128, y: 128, z: 25 };
  for (const [info, slurl] of [
    [byRegionId, words('landmarks.destinationUnknown')],
    [byGrid, BeeSlurl.formatLocation({ gridX: 1000, gridY: 1001, x: 128, y: 128, z: 25 })]
  ]) {
    for (const none of [{ ok: false }, null, { ok: true, parcelId: '' }, { ok: false, parcelId: PARCEL }]) {
      const page = await boot({ landmarkInfo: info, remoteParcel: none, fetchParcelInfo: details });
      page.pick(HOME);
      await settled();
      assert.deepEqual(page.asked, [['landmarkInfo', HOME.assetId], info === byGrid
        ? ['remoteParcel', 1000, 1001, 128, 128, 25, '']
        : ['remoteParcel', 0, 0, 12.5, 200, 25, REGION]], JSON.stringify(none));
      assert.deepEqual(page.shown(), { name: 'Home', place: '-', slurl });
      // The teleport still goes by the landmark; only a place on the grid can go along.
      page.nodes['landmark-form'].fire('submit');
      await settled();
      assert.deepEqual(page.asked[2], ['teleportToLandmark', HOME.assetId,
        info === byGrid ? { gridX: 1000, gridY: 1001, x: 128, y: 128, z: 25, regionName: '' } : null]);
    }
  }
  assert.match(BeeSlurl.formatLocation({ gridX: 1000, gridY: 1001, x: 128, y: 128, z: 25 }), /1000.*1001.*\(128, 128, 25\)/);
});

test('a parcel nobody answered about leaves the place unnamed, and a landmark that cannot be read says why', async () => {
  const silent = await boot({ landmarkInfo: byRegionId, remoteParcel: { ok: true, parcelId: PARCEL }, fetchParcelInfo: null });
  silent.pick(HOME);
  await settled();
  assert.deepEqual(silent.shown(), { name: 'Home', place: '-', slurl: words('landmarks.destinationUnknown') });

  const unreadable = await boot({ landmarkInfo: () => Promise.reject(new Error('This landmark could not be read')) });
  unreadable.pick(HOME);
  await settled();
  assert.deepEqual(unreadable.shown(), { name: 'Home', place: '-', slurl: 'This landmark could not be read' });
  assert.deepEqual(unreadable.asked.map((call) => call[0]), ['landmarkInfo']);
});

test('an answer for a landmark that has been left writes nothing under the one on show, and asks nothing more', async () => {
  const market = { parcelId: PARCEL, name: 'Market', simName: 'Sleepy', gridX: 900, gridY: 900 };
  const shop = { name: 'Shop', place: 'Market', slurl: 'https://maps.secondlife.com/secondlife/Sleepy/13/200/25' };
  // Each of the three answers in turn is the one that comes late for Home.
  for (const [slow, late] of [
    ['landmarkInfo', byRegionId],
    ['remoteParcel', { ok: true, parcelId: PARCEL }],
    ['fetchParcelInfo', details]
  ]) {
    let answerHome = null;
    const prompt = { landmarkInfo: byRegionId, remoteParcel: { ok: true, parcelId: PARCEL }, fetchParcelInfo: market };
    const answers = Object.assign({}, prompt, { teleportToLandmark: { ok: true } });
    answers[slow] = () => (answerHome ? prompt[slow] : new Promise((resolve) => { answerHome = resolve; }));
    const page = await boot(answers);
    page.pick(HOME);
    await settled();
    assert.equal(typeof answerHome, 'function', slow + ' was asked for Home');
    page.pick(SHOP);
    await settled();
    assert.deepEqual(page.shown(), shop, slow);
    const askedBefore = page.asked.length;

    answerHome(late);
    await settled();
    assert.deepEqual(page.shown(), shop, slow);
    assert.equal(page.asked.length, askedBefore, 'nothing more is asked for Home once ' + slow + ' answers');
    page.nodes['landmark-form'].fire('submit');
    await settled();
    assert.deepEqual(page.asked[page.asked.length - 1], ['teleportToLandmark', SHOP.assetId,
      { gridX: 900, gridY: 900, x: 12.5, y: 200, z: 25, regionName: 'Sleepy' }], slow);
  }
});

test('a landmark left whose lookup then fails says nothing under the one on show', async () => {
  let failHome = null;
  const page = await boot({
    landmarkInfo: () => (failHome ? byRegionId : new Promise((_resolve, reject) => { failHome = reject; })),
    remoteParcel: { ok: true, parcelId: PARCEL },
    fetchParcelInfo: details
  });
  page.pick(HOME);
  await settled();
  page.pick(SHOP);
  await settled();
  const shop = { name: 'Shop', place: 'Plot', slurl: 'https://maps.secondlife.com/secondlife/Coral%20Reach/13/200/25' };
  assert.deepEqual(page.shown(), shop);

  failHome(new Error('This landmark could not be read'));
  await settled();
  assert.deepEqual(page.shown(), shop);
});

test('a landmark picked after another starts from nothing: the other\'s destination does not go with it', async () => {
  let lookups = 0;
  const page = await boot({
    landmarkInfo: byRegionId,
    remoteParcel: () => (++lookups === 1 ? { ok: true, parcelId: PARCEL } : { ok: false }),
    fetchParcelInfo: details,
    teleportToLandmark: { ok: true }
  });
  page.pick(HOME);
  await settled();
  assert.equal(page.shown().place, 'Plot');

  page.pick(SHOP);
  assert.deepEqual(page.shown(), { name: 'Shop', place: '-', slurl: words('landmarks.lookingUp') });
  await settled();
  assert.deepEqual(page.shown(), { name: 'Shop', place: '-', slurl: words('landmarks.destinationUnknown') });
  page.nodes['landmark-form'].fire('submit');
  await settled();
  assert.deepEqual(page.asked[page.asked.length - 1], ['teleportToLandmark', SHOP.assetId, null]);
});

test('the core\'s place lookup names the parcel and asks nothing about it itself', () => {
  // The dialog asks about the parcel by its id; a question sent by the lookup
  // as well would be the same one twice.
  const caps = fs.readFileSync(path.join(ROOT, 'src-tauri/src/bridge/caps.rs'), 'utf8');
  const lookup = /\npub async fn sl_remote_parcel\(([\s\S]*?)\n\}\n/.exec(caps);
  assert.ok(lookup, 'the core has the lookup');
  assert.ok(lookup[1].includes('Ok(remote_parcel_answer(&parsed))'), 'which answers with the parcel it was told');
  assert.doesNotMatch(lookup[1], /send_encoded|send_message|ParcelInfoRequest/, 'and sends nothing over the circuit');
});
