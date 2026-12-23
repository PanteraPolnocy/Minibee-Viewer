// The lock shown while a teleport runs (src/js/ui/teleport-progress.ts) and
// its Cancel button. Whether a trip may be called off is the core's word,
// given with the start and with every progress note; the page shows the
// button on that word alone, and a press goes to the core through the
// transport and the bridge, which are the real ones here.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

const BeeSlurl = loadBeeModule('js/core/sl-slurl.ts', 'BeeSlurl', { window: {}, document: {} });

// A page with the lock in it, a clock the test turns, and a core that writes
// down what it is asked. `television` is a pad that says it is on.
function boot(options = {}) {
  const clock = { now: 1000 };
  const timers = [];
  const invoked = [];
  const answers = [];
  const document = { activeElement: null };
  function node(id) {
    const n = {
      id, hidden: false, disabled: false, open: false, textContent: '', style: {}, heard: {},
      addEventListener(name, fn) { n.heard[name] = fn; },
      focus() { if (!n.hidden && !n.disabled) document.activeElement = n; }
    };
    return n;
  }
  const dialog = node('teleport-progress-dialog');
  const cancel = node('teleport-progress-cancel');
  cancel.hidden = true; // as the page is written
  // What the button looked like at the moment the lock came up.
  const atOpen = [];
  dialog.showModal = () => { dialog.open = true; atOpen.push({ hidden: cancel.hidden, disabled: cancel.disabled }); };
  const nodes = [dialog, cancel, node('teleport-progress-bar'), node('teleport-progress-label')];
  document.getElementById = (id) => nodes.find((n) => n.id === id) || null;

  const transport = loadBeeModule('js/core/transport.ts', 'BeeTransport', { console: { error() {} } });
  const bridge = loadBeeModule('js/core/sl-bridge.ts', 'BeeSLBridge', {
    BeeBridge: {
      invoke(cmd, args) {
        invoked.push([cmd, args]);
        return new Promise((resolve, reject) => { answers.push({ resolve, reject }); });
      },
      listen() { return Promise.resolve(); }
    },
    BeeSlurl,
    BeeTransport: transport,
    BeeState: { on() {}, get: () => ({}) }
  });
  transport.use(bridge);
  const stubs = {
    document,
    BeeTransport: transport,
    BeeUtils: { dismissDialog(d) { d.open = false; } },
    Date: { now: () => clock.now },
    setTimeout: (fn, ms) => { timers.push({ fn, ms }); return timers.length; },
    clearTimeout: () => {}
  };
  if (options.television) stubs.BeeRemoteNav = { isEnabled: () => true };
  const lock = loadBeeModule('js/ui/teleport-progress.ts', 'BeeTeleportProgress', stubs);
  lock.init();
  return {
    lock, transport, dialog, cancel, invoked, answers, clock, timers, atOpen, document,
    press() { cancel.heard.click({ type: 'click' }); },
    // The core's answer to the cancel, and the turn the page needs to hear it.
    async answer(ok) {
      const next = answers.shift();
      if (ok) next.resolve({ ok: true }); else next.reject(new Error('no session'));
      await new Promise((resolve) => setImmediate(resolve));
    }
  };
}

test('the lock carries Cancel only while the core says the trip may be called off', () => {
  const page = boot();
  page.transport.emit('teleport-started', { flags: 0, canCancel: true });
  assert.equal(page.dialog.open, true);
  assert.deepEqual([page.cancel.hidden, page.cancel.disabled], [false, false]);

  // Each note speaks for the trip as it stands.
  page.transport.emit('teleport-progress', { message: 'resolving', canCancel: false });
  assert.deepEqual([page.cancel.hidden, page.cancel.disabled], [true, true]);
  page.transport.emit('teleport-progress', { message: 'resolving', canCancel: true });
  assert.deepEqual([page.cancel.hidden, page.cancel.disabled], [false, false]);

  // A start or a note that says nothing about it leaves no way out.
  for (const said of [{ flags: 0 }, undefined, { canCancel: 0 }]) {
    const quiet = boot();
    quiet.transport.emit('teleport-started', said);
    assert.equal(quiet.dialog.open, true);
    assert.deepEqual([quiet.cancel.hidden, quiet.cancel.disabled], [true, true]);
    quiet.press();
    quiet.clock.now += 5000;
    quiet.press();
    assert.deepEqual(quiet.invoked, []);
  }
});

test('a press calls the trip off through the core, once, and the lock goes when the core has taken it', async () => {
  const page = boot();
  page.transport.emit('teleport-started', { flags: 0, canCancel: true });
  page.clock.now += 700;
  page.press();
  assert.deepEqual(page.invoked, [['sl_teleport_cancel', {}]]);
  assert.deepEqual([page.cancel.hidden, page.cancel.disabled], [false, true], 'greyed out while it is on its way');
  page.press();
  page.press();
  assert.equal(page.invoked.length, 1, 'asked once');
  // A note that was already on its way does not wake the button.
  page.transport.emit('teleport-progress', { message: 'resolving', canCancel: true });
  assert.equal(page.cancel.disabled, true);

  const heard = [];
  page.transport.on('teleport-cancelled', () => heard.push('cancelled'));
  await page.answer(true);
  assert.deepEqual(heard, ['cancelled'], 'everything that waits on the trip is told');
  assert.equal(page.dialog.open, false);
  assert.deepEqual([page.cancel.hidden, page.cancel.disabled], [true, true]);

  // The next trip starts with a button of its own.
  page.transport.emit('teleport-started', { flags: 0, canCancel: true });
  assert.deepEqual([page.dialog.open, page.cancel.hidden, page.cancel.disabled], [true, false, false]);
});

test('a cancel the core could not send leaves the trip running and the button to try again', async () => {
  const page = boot();
  page.transport.emit('teleport-started', { flags: 0, canCancel: true });
  page.clock.now += 700;
  page.press();
  await page.answer(false);
  assert.equal(page.dialog.open, true);
  assert.deepEqual([page.cancel.hidden, page.cancel.disabled], [false, false]);
  page.press();
  assert.equal(page.invoked.length, 2);
});

test('Cancel does not hear a press that was on its way before it came up', () => {
  const page = boot();
  page.transport.emit('teleport-started', { flags: 0, canCancel: true });
  page.press();
  page.clock.now += 599;
  page.press();
  assert.deepEqual(page.invoked, [], 'deaf for a moment after it comes up');
  page.clock.now += 1;
  page.press();
  assert.equal(page.invoked.length, 1);

  // A button that comes up later, on a note, is deaf from then.
  const late = boot();
  late.transport.emit('teleport-started', { flags: 0, canCancel: false });
  late.clock.now += 5000;
  late.transport.emit('teleport-progress', { message: 'resolving', canCancel: true });
  late.press();
  assert.deepEqual(late.invoked, []);
  // Notes that follow do not put the moment off.
  late.clock.now += 300;
  late.transport.emit('teleport-progress', { message: 'sending', canCancel: true });
  late.clock.now += 300;
  late.press();
  assert.equal(late.invoked.length, 1);

  // A key held down since before repeats into whatever has the focus.
  const stopped = [];
  for (const repeat of [true, false]) {
    page.cancel.heard.keydown({ repeat, preventDefault() { stopped.push(repeat ? 'held' : 'fresh'); } });
  }
  assert.deepEqual(stopped, ['held'], 'only a fresh press is the button\'s');
});

test('the lock comes up with nothing in it to take the focus, except under a television\'s pad', () => {
  const page = boot();
  page.transport.emit('teleport-started', { flags: 0, canCancel: true });
  assert.deepEqual(page.atOpen, [{ hidden: true, disabled: true }], 'Cancel is out of the way while the lock opens');
  assert.equal(page.document.activeElement, null, 'and is not handed the focus after');

  // A pad presses only what has the focus: there the button gets it, once.
  const tv = boot({ television: true });
  tv.transport.emit('teleport-started', { flags: 0, canCancel: true });
  assert.deepEqual(tv.atOpen, [{ hidden: true, disabled: true }]);
  assert.equal(tv.document.activeElement, tv.cancel);
  tv.document.activeElement = null;
  tv.transport.emit('teleport-progress', { message: 'resolving', canCancel: true });
  assert.equal(tv.document.activeElement, null, 'a note does not take the focus back');
  // And never a button that cannot be pressed.
  const forced = boot({ television: true });
  forced.transport.emit('teleport-started', { flags: 2048, canCancel: false });
  assert.equal(forced.document.activeElement, null);
});

test('at the arrival nothing is left to call off, and the button keeps its place until the lock goes', () => {
  const page = boot();
  page.transport.emit('teleport-started', { flags: 0, canCancel: true });
  page.clock.now += 700;
  page.transport.emit('teleport-finish', {});
  assert.equal(page.dialog.open, true);
  assert.deepEqual([page.cancel.hidden, page.cancel.disabled], [false, true]);
  page.press();
  assert.deepEqual(page.invoked, []);
  // The lock goes a moment later, and the button with it.
  page.timers.filter((timer) => timer.ms === 450).forEach((timer) => timer.fn());
  assert.equal(page.dialog.open, false);
  assert.deepEqual([page.cancel.hidden, page.cancel.disabled], [true, true]);
});

test('a failure, a lost session and a logout close the lock and take the button with it', () => {
  for (const word of ['teleport-failed', 'session-lost', 'disconnected']) {
    const page = boot();
    page.transport.emit('teleport-started', { flags: 0, canCancel: true });
    page.transport.emit(word, {});
    assert.equal(page.dialog.open, false, word);
    assert.deepEqual([page.cancel.hidden, page.cancel.disabled], [true, true], word);
  }
});
