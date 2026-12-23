// What changes a parcel - its lists, its objects, its autoreturn, its owner -
// names the parcel on the whole way from the Land tab to the grid: by its
// region and its number there. The number alone would name whichever parcel
// has it where the avatar is by the time the command arrives, and one
// region's parcel 7 is not another's.
//
// The Land tab's own side is in land.test.mjs. Here: the transport and the
// adapter hand the parcel on and name it to the core, and the core holds
// every such command against the parcel it holds itself before it sends
// anything.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { loadBeeModule } from './load-module.mjs';

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const BeeSlurl = loadBeeModule('js/core/sl-slurl.ts', 'BeeSlurl', { window: {}, document: {} });

const REGION = 'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa';
const GROUP = '55555555-5555-5555-5555-555555555555';
const ANN = '11111111-1111-1111-1111-111111111111';

// The transport with the adapter attached, and a core that writes down what
// it is asked.
function boot() {
  const invoked = [];
  const transport = loadBeeModule('js/core/transport.ts', 'BeeTransport', { console: { error() {} } });
  const bridge = loadBeeModule('js/core/sl-bridge.ts', 'BeeSLBridge', {
    BeeBridge: {
      invoke(cmd, args) { invoked.push([cmd, args]); return Promise.resolve({ ok: true }); },
      listen() { return Promise.resolve(); }
    },
    BeeSlurl,
    BeeTransport: transport,
    BeeState: { on() {}, get: () => ({}) }
  });
  transport.use(bridge);
  return { transport, invoked };
}

// The commands that change a parcel: how the page asks, and what the core is
// to be told besides the parcel.
const PARCEL = { regionId: REGION, localId: 7, name: 'Beach', area: 512 };
const COMMANDS = [
  ['updateParcelAccess', [1, [{ id: ANN, time: 0 }]], 'sl_update_parcel_access', { flags: 1, entries: [{ id: ANN, time: 0 }] }],
  ['parcelReturnObjects', [16, [ANN]], 'sl_parcel_return_objects', { returnType: 16, ownerIds: [ANN] }],
  ['parcelSetAutoreturn', [30], 'sl_parcel_set_autoreturn', { minutes: 30 }],
  ['parcelBuy', [100, 512], 'sl_parcel_buy', { price: 100, area: 512 }],
  ['parcelBuyPass', [5, 2], 'sl_parcel_buy_pass', { price: 5, hours: 2 }],
  ['parcelRelease', [], 'sl_parcel_release', {}],
  ['parcelDeedToGroup', [GROUP], 'sl_parcel_deed_to_group', { groupId: GROUP }]
];

test('the core is told the region of a parcel with its number, by everything that changes the parcel', async () => {
  for (const [method, rest, command, more] of COMMANDS) {
    const page = boot();
    await page.transport[method](PARCEL, ...rest);
    assert.deepEqual(page.invoked, [[command, Object.assign({ regionId: REGION, localId: 7 }, more)]], method);
  }
});

test('a parcel whose region is not known is named by an empty region, never by a missing one', async () => {
  // The core takes a command without the region's name as one it cannot
  // read; an empty one names a parcel that was said with no region.
  const page = boot();
  await page.transport.parcelRelease({ localId: 7 });
  await page.transport.updateParcelAccess({ localId: 7 }, 2);
  await page.transport.parcelReturnObjects({ localId: 7 }, 16);
  assert.deepEqual(page.invoked, [
    ['sl_parcel_release', { regionId: '', localId: 7 }],
    ['sl_update_parcel_access', { regionId: '', localId: 7, flags: 2, entries: [] }],
    ['sl_parcel_return_objects', { regionId: '', localId: 7, returnType: 16, ownerIds: [] }]
  ]);
  // With no parcel at all there is no number either: the core refuses that.
  page.invoked.length = 0;
  await page.transport.parcelRelease(undefined);
  assert.deepEqual(page.invoked, [['sl_parcel_release', { regionId: '', localId: undefined }]]);
});

// One command of the core, as written: from its name to the end of its body.
function commandSource(name) {
  const source = fs.readFileSync(path.join(ROOT, 'src-tauri/src/commands.rs'), 'utf8');
  const found = new RegExp('#\\[tauri::command\\]\\npub async fn ' + name + '\\(([\\s\\S]*?)\\) -> Cmd \\{\\n([\\s\\S]*?)\\n\\}\\n').exec(source);
  assert.ok(found, 'the core has ' + name);
  return { params: found[1], body: found[2] };
}

test('the core holds each such command against the parcel it holds, before anything is sent', () => {
  for (const [, , command] of COMMANDS) {
    const { params, body } = commandSource(command);
    assert.match(params, /\bregion_id: String\b/, command + ' is told the region');
    assert.match(params, /\blocal_id: i64\b/, command + ' is told the number');
    // Held against the session's own parcel, and stopped there when it is
    // another: the question mark hands the refusal back to the page.
    const guard = /parcel_is_the_one_meant\((s\.parcel_snapshot\(\)\.as_ref\(\)|Some\(&snap\)), &region_id, local_id\)\?;/.exec(body);
    assert.ok(guard, command + ' holds the parcel named against the one held');
    if (guard[1] === 'Some(&snap)') assert.match(body.slice(0, guard.index), /let snap = s\s*\.parcel_snapshot\(\)/, command);
    assert.ok(body.indexOf('send_encoded(') > guard.index, command + ' does so before it sends');
  }
  // The whole parcel saved by Apply Changes is held the same way, whichever
  // of its two ways it goes out.
  const save = commandSource('sl_update_parcel').body;
  const guard = save.indexOf('parcel_is_the_one_meant(s.parcel_snapshot().as_ref(), &g("regionId"), gi("localId"))?;');
  assert.ok(guard >= 0, 'a save holds the parcel named against the one held');
  for (const way of ['send_encoded(', 'update_parcel_via_cap(']) {
    assert.ok(save.indexOf(way) > guard, 'before ' + way);
  }
});
