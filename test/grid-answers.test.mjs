// Questions the grid answers with an event of its own - what a parcel is,
// whether a group was joined or left - as the adapter to the core asks them:
// fetchParcelInfo, joinGroup and leaveGroup in src/js/core/sl-bridge.ts.
//
// The answer travels to the page on another road than the core's word that
// the question was sent, and from a grid next door it can be the first to
// arrive. So whoever asks is waiting before the question leaves.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

const BeeSlurl = loadBeeModule('js/core/sl-slurl.ts', 'BeeSlurl', { window: {}, document: {} });

const PARCEL = 'dd000000-0000-0000-0000-000000000004';
const OTHER = 'ee000000-0000-0000-0000-000000000005';
const GROUP = 'ff000000-0000-0000-0000-000000000006';

const settled = () => new Promise((resolve) => setImmediate(resolve));

// The adapter with its listeners bound, a core whose answers the test holds
// back or refuses, and a clock the test turns by hand.
async function boot() {
  const listeners = {};
  const invoked = [];
  const timers = [];
  const stops = [];
  const held = {};
  const BeeBridge = {
    invoke(cmd, args) {
      invoked.push({ cmd, args });
      if (held[cmd]) return new Promise((resolve, reject) => { held[cmd] = { resolve, reject }; });
      return Promise.resolve({ ok: true });
    },
    listen(name, fn) { listeners[name] = fn; return Promise.resolve(); }
  };
  const bridge = loadBeeModule('js/core/sl-bridge.ts', 'BeeSLBridge', {
    BeeBridge,
    BeeSlurl,
    BeeTransport: { emit() {}, on() {} },
    BeeState: { on() {}, get: () => ({}) },
    setTimeout(fn, ms) { timers.push({ fn, ms, cleared: false }); return timers.length; },
    clearTimeout(id) { stops.push(id); if (timers[id - 1]) timers[id - 1].cleared = true; }
  });
  // Binding happens on the way into a session; this one goes no further.
  await bridge.reconnect().catch(() => {});
  invoked.length = 0;
  return {
    bridge, invoked, timers, stops, held,
    grid(event, data) { listeners['minibee-viewer://' + event](data); },
    running() { return timers.filter((timer) => !timer.cleared); }
  };
}

// What a promise has come to by now, without waiting for it.
async function stateOf(promise) {
  const pending = Symbol('pending');
  // A refusal is looked at below; until then it is not one nobody caught.
  promise.catch(() => {});
  await settled();
  return Promise.race([promise, Promise.resolve(pending)]).then(
    (value) => (value === pending ? 'pending' : { value }),
    (error) => ({ error })
  );
}

test('an answer that is back before the core has said the question was sent is taken', async () => {
  const page = await boot();
  page.held.sl_request_parcel_info = true;
  page.held.sl_group_join = true;
  const info = page.bridge.fetchParcelInfo(PARCEL);
  const joined = page.bridge.joinGroup(GROUP);
  assert.deepEqual(page.invoked.map((call) => call.cmd), ['sl_request_parcel_info', 'sl_group_join']);

  // The core has not answered either call yet.
  page.grid('parcel-info', { parcelId: PARCEL, name: 'Plot' });
  page.grid('group-action', { action: 'join', groupId: GROUP, success: true });
  assert.deepEqual(await stateOf(info), { value: { parcelId: PARCEL, name: 'Plot' } });
  assert.deepEqual(await stateOf(joined), { value: { action: 'join', groupId: GROUP, success: true } });

  // Its word, when it does come, changes nothing.
  page.held.sl_request_parcel_info.resolve({ ok: true });
  page.held.sl_group_join.resolve({ ok: true });
  await settled();
  assert.deepEqual(page.running(), [], 'no clock is left running');
});

test('everyone waiting for a parcel gets its answer, however the id is spelt, and nobody waiting for another', async () => {
  const page = await boot();
  const first = page.bridge.fetchParcelInfo(PARCEL.toUpperCase());
  const second = page.bridge.fetchParcelInfo(PARCEL);
  const other = page.bridge.fetchParcelInfo(OTHER);
  await settled();
  assert.deepEqual(page.invoked.map((call) => call.args), [{ parcelId: PARCEL }, { parcelId: PARCEL }, { parcelId: OTHER }],
    'asked in lower case, each question put');

  const answer = { parcelId: PARCEL.toUpperCase(), name: 'Plot' };
  page.grid('parcel-info', answer);
  assert.deepEqual(await stateOf(first), { value: answer });
  assert.deepEqual(await stateOf(second), { value: answer });
  assert.equal(await stateOf(other), 'pending');
  assert.equal(page.running().length, 1, 'only the other parcel is still waited for');

  // An answer nobody waits for any more is nobody's.
  page.grid('parcel-info', answer);
  page.grid('parcel-info', null);
  page.grid('parcel-info', { name: 'no id at all' });
  assert.equal(await stateOf(other), 'pending');
});

test('a parcel nobody answers about is given up after twelve seconds, a group after fifteen', async () => {
  const page = await boot();
  const info = page.bridge.fetchParcelInfo(PARCEL);
  const left = page.bridge.leaveGroup(GROUP);
  await settled();
  assert.deepEqual(page.timers.map((timer) => timer.ms), [12000, 15000]);
  assert.equal(await stateOf(info), 'pending');

  page.timers[0].fn();
  assert.deepEqual(await stateOf(info), { value: null });
  assert.equal(await stateOf(left), 'pending');
  page.timers[1].fn();
  assert.deepEqual(await stateOf(left), { value: { success: false, timedOut: true } });

  // Answers that come after all: nobody is waiting, so no clock is stopped again.
  const stops = page.stops.length;
  page.grid('parcel-info', { parcelId: PARCEL, name: 'Plot' });
  page.grid('group-action', { action: 'leave', groupId: GROUP, success: true });
  assert.deepEqual(await stateOf(info), { value: null });
  assert.equal(page.stops.length, stops);
});

test('joining and leaving are two questions about one group', async () => {
  const page = await boot();
  const joined = page.bridge.joinGroup(GROUP);
  await settled();
  assert.deepEqual(page.invoked, [{ cmd: 'sl_group_join', args: { groupId: GROUP } }]);

  const leave = { action: 'leave', groupId: GROUP, success: true };
  page.grid('group-action', leave);
  assert.equal(await stateOf(joined), 'pending', 'an answer about leaving does not answer a join');
  const join = { action: 'join', groupId: GROUP.toUpperCase(), success: false };
  page.grid('group-action', join);
  assert.deepEqual(await stateOf(joined), { value: join });
  assert.deepEqual(page.running(), []);

  // The id may be spelt either way on either side.
  const left = page.bridge.leaveGroup(GROUP.toUpperCase());
  await settled();
  assert.deepEqual(page.invoked[1], { cmd: 'sl_group_leave', args: { groupId: GROUP.toUpperCase() } });
  page.grid('group-action', leave);
  assert.deepEqual(await stateOf(left), { value: leave });
});

test('a question the core refuses is refused at once, and nobody is left waiting for its answer', async () => {
  const page = await boot();
  page.held.sl_request_parcel_info = true;
  const info = page.bridge.fetchParcelInfo(PARCEL);
  await settled();
  page.held.sl_request_parcel_info.reject(new Error('No active session'));
  const outcome = await stateOf(info);
  assert.equal(outcome.error && outcome.error.message, 'No active session');
  assert.deepEqual(page.running(), [], 'the clock is stopped');

  // A stray answer for that parcel finds nobody.
  const stops = page.stops.length;
  page.grid('parcel-info', { parcelId: PARCEL, name: 'Plot' });
  assert.equal(page.stops.length, stops);

  // No parcel named: nothing is asked.
  const none = await stateOf(page.bridge.fetchParcelInfo(''));
  assert.equal(none.error && none.error.message, 'No parcel id');
  assert.equal(page.invoked.length, 1);
});
