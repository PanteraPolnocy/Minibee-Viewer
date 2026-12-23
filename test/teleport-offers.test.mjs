// A teleport offer is answered to the core by its lure. Whether the offer is
// a summons (one sent by the grid's staff) is the core's own word on it: the
// page hands that back as it came and decides nothing about it.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

const BeeSlurl = loadBeeModule('js/core/sl-slurl.ts', 'BeeSlurl', { window: {}, document: {} });

const ANN = '11111111-1111-1111-1111-111111111111';
const LURE = '33333333-3333-3333-3333-333333333333';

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

test('an accepted offer names its lure, and is a summons only when the core said so', async () => {
  const page = boot();
  await page.transport.acceptTeleportOffer({ fromId: ANN, lureId: LURE, godlike: false });
  await page.transport.acceptTeleportOffer({ fromId: ANN, lureId: LURE, godlike: true });
  // An offer that says nothing about it is an ordinary one.
  await page.transport.acceptTeleportOffer({ fromId: ANN, lureId: LURE });
  await page.transport.acceptTeleportOffer(undefined);
  assert.deepEqual(page.invoked, [
    ['sl_accept_teleport_offer', { lureId: LURE, godlike: false }],
    ['sl_accept_teleport_offer', { lureId: LURE, godlike: true }],
    ['sl_accept_teleport_offer', { lureId: LURE, godlike: false }],
    ['sl_accept_teleport_offer', { lureId: '', godlike: false }]
  ]);
});

test('a declined offer goes back to whoever made it, by its lure', async () => {
  const page = boot();
  await page.transport.declineTeleportOffer({ fromId: ANN, lureId: LURE, godlike: true });
  assert.deepEqual(page.invoked, [['sl_decline_teleport_offer', { toId: ANN, lureId: LURE }]]);
});
