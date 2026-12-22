// Unit tests for the parcel side of src/js/state.ts (BeeState): what names a
// parcel, and how a description of one is taken. A local id is only unique
// within its region, so two parcels that carry the same number on either side
// of a border are two parcels.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

function boot() {
  const store = new Map();
  return loadBeeModule('js/state.ts', 'BeeState', {
    BeeUtils: {
      storageGet: (key, fallback) => (store.has(key) ? store.get(key) : fallback),
      storageSet: (key, value) => { store.set(key, value); },
      xorSessionId: () => ''
    },
    console: { error: () => {} }
  });
}

const REGION_A = 'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa';
const REGION_B = 'bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb';

test('a parcel is named by its region and its local id together', () => {
  const key = boot().parcelKey;
  const here = key({ regionId: REGION_A, localId: 7 });
  assert.equal(key({ regionId: REGION_A, localId: 7, name: 'Renamed' }), here, 'the same parcel, whatever else it says');
  assert.notEqual(key({ regionId: REGION_B, localId: 7 }), here, 'the same number in another region');
  assert.notEqual(key({ regionId: REGION_A, localId: 8 }), here, 'another number in the same region');
  assert.equal(key({ regionId: REGION_A.toUpperCase(), localId: 7 }), here, 'a region id reads the same in either case');
  assert.notEqual(key({ regionId: '', localId: 7 }), here, 'an unknown region is not this region');
  assert.notEqual(key({ localId: 7 }), here);
  assert.equal(key({ localId: 7 }), key({ regionId: '', localId: 7 }));
});

test('a region is read as an id, and an unknown one as none', () => {
  const region = boot().parcelRegion;
  assert.equal(region({ regionId: REGION_A.toUpperCase() }), REGION_A);
  assert.equal(region({ regionId: REGION_B }), REGION_B);
  assert.equal(region({}), '');
  assert.equal(region(null), '');
});

test('without a local id a parcel goes by its own id, and no parcel by nothing', () => {
  const key = boot().parcelKey;
  assert.equal(key(null), '');
  assert.equal(key(undefined), '');
  assert.equal(key({ parcelId: 'ABCDEF' }), key({ parcelId: 'abcdef' }));
  assert.notEqual(key({ parcelId: 'abcdef' }), key({ parcelId: 'abcdee' }));
  // The stub a session starts with is no parcel of any region.
  assert.notEqual(key({ stub: true, localId: 0 }), key({ regionId: REGION_A, localId: 7 }));
  assert.notEqual(key({ stub: true, localId: 0 }), key({ localId: 7 }));
  assert.notEqual(key({ stub: true, localId: 0 }), '');
});

test('a description of a parcel takes the place of the one held, whole', () => {
  const BeeState = boot();
  BeeState.patch({
    parcel: { regionId: REGION_A, localId: 7, name: 'Beach', parcelId: 'abcdef', dwell: 12, groupName: 'Bee Keepers' }
  });
  const told = [];
  BeeState.on('change', (partial) => { if (partial.parcel) told.push(partial.parcel); });

  const next = { regionId: REGION_A, localId: 8, name: 'Hills' };
  BeeState.takeParcel(next);
  assert.deepEqual(BeeState.get().parcel, { regionId: REGION_A, localId: 8, name: 'Hills' },
    'nothing of the parcel left stays under the one arrived at');
  assert.deepEqual(told, [next], 'whoever follows the parcel hears of it once');

  // No description is no news: the parcel held stays.
  BeeState.takeParcel(null);
  BeeState.takeParcel(undefined);
  assert.deepEqual(BeeState.get().parcel, next);
  assert.equal(told.length, 1);
});
