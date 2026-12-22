// Tests for the questions somebody else can put on the screen: the shared
// confirm dialog in src/js/utils.ts when it is raised from outside (a call
// ringing in), and the teleport prompt in src/js/ui/teleport.ts. Both must
// start on the declining button and stay deaf to an accept for a moment, so
// a key or a click meant for something else accepts nothing. The modules are
// loaded as IIFEs with a stand-in document, like the other frontend tests.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

// A document of elements made on first use, which remembers where the focus
// went last.
function makeDocument() {
  const nodes = new Map();
  const doc = { focusedId: '' };
  // Nothing here is laid out: no point of the window lands on anything.
  doc.elementFromPoint = () => null;
  doc.getElementById = (id) => {
    if (!nodes.has(id)) {
      const listeners = {};
      const node = {
        id,
        value: '',
        hidden: false,
        open: false,
        textContent: '',
        style: { display: '' },
        offsetHeight: 0,
        classList: { toggle: () => {} },
        addEventListener: (type, fn) => { listeners[type] = fn; },
        removeEventListener: (type, fn) => { if (listeners[type] === fn) delete listeners[type]; },
        fire: (type, event) => (listeners[type] ? listeners[type](event || { preventDefault: () => {} }) : undefined),
        focus: () => { doc.focusedId = id; },
        select: () => {},
        contains: () => false,
        showModal: () => { node.open = true; },
        close: () => { node.open = false; },
        setAttribute: () => {},
        removeAttribute: () => {}
      };
      nodes.set(id, node);
    }
    return nodes.get(id);
  };
  return doc;
}

// A clock the test moves by hand.
function makeClock() {
  let now = 1000000;
  class FakeDate extends Date {
    static now() { return now; }
  }
  return { Date: FakeDate, advance: (ms) => { now += ms; } };
}

// Let the promise chains the modules build run to where they wait next.
const settle = () => new Promise((resolve) => setImmediate(resolve));

function loadUtils() {
  const document = makeDocument();
  const clock = makeClock();
  const BeeUtils = loadBeeModule('js/utils.ts', 'BeeUtils', {
    window: {},
    document,
    navigator: {},
    localStorage: {},
    Date: clock.Date
  });
  return { BeeUtils, document, clock };
}

test('a question raised from outside starts on the declining button', async () => {
  const { BeeUtils, document } = loadUtils();
  BeeUtils.confirm({ title: 'Incoming call', message: 'Some One is calling', fromOutside: true });
  await settle();
  assert.equal(document.getElementById('confirm-dialog').open, true);
  assert.equal(document.focusedId, 'confirm-cancel');
});

test('a question raised from outside is deaf to an accept in its first moment', async () => {
  const { BeeUtils, document, clock } = loadUtils();
  let answer = 'no answer yet';
  BeeUtils.confirm({ title: 'Incoming call', message: 'Some One is calling', fromOutside: true })
    .then((ok) => { answer = ok; });
  await settle();
  document.getElementById('confirm-ok').fire('click');
  await settle();
  assert.equal(answer, 'no answer yet', 'the accepting button is not heard straight away');
  assert.equal(document.getElementById('confirm-dialog').open, true, 'and the question stays up');
  clock.advance(599);
  document.getElementById('confirm-ok').fire('click');
  await settle();
  assert.equal(answer, 'no answer yet');
  clock.advance(1);
  document.getElementById('confirm-ok').fire('click');
  await settle();
  assert.equal(answer, true);
});

test('a question raised from outside can be declined at once', async () => {
  const { BeeUtils, document } = loadUtils();
  let answer = 'no answer yet';
  BeeUtils.confirm({ title: 'Incoming call', message: 'Some One is calling', fromOutside: true })
    .then((ok) => { answer = ok; });
  await settle();
  document.getElementById('confirm-cancel').fire('click');
  await settle();
  assert.equal(answer, false);
});

test('a question the user asked for starts on its accepting button and answers at once', async () => {
  const { BeeUtils, document } = loadUtils();
  let answer = 'no answer yet';
  BeeUtils.confirm({ title: 'Log out?', message: 'Are you sure?' }).then((ok) => { answer = ok; });
  await settle();
  assert.equal(document.focusedId, 'confirm-ok');
  document.getElementById('confirm-ok').fire('click');
  await settle();
  assert.equal(answer, true);
});

function loadTeleport() {
  const document = makeDocument();
  const clock = makeClock();
  const handlers = {};
  const calls = [];
  const BeeTeleportUI = loadBeeModule('js/ui/teleport.ts', 'BeeTeleportUI', {
    document,
    Date: clock.Date,
    setTimeout: (fn) => { fn(); },
    BeeState: { on: () => {} },
    BeeUtils: { dismissDialog: (dialog) => { dialog.open = false; }, showToast: () => {} },
    BeeTransport: {
      on: (name, fn) => { handlers[name] = fn; },
      acceptTeleportRequest: async (_payload, message) => { calls.push(['accept request', message]); },
      declineTeleportRequest: async () => { calls.push(['decline request']); },
      acceptTeleportOffer: async () => { calls.push(['accept offer']); },
      declineTeleportOffer: async () => { calls.push(['decline offer']); }
    }
  });
  BeeTeleportUI.init();
  return { document, clock, calls, raise: (name, payload) => handlers[name](payload) };
}

test('a teleport request starts on Decline, not in its reply field', async () => {
  const { document, raise } = loadTeleport();
  raise('teleport-request', { fromName: 'Some One', message: 'Can I come over?' });
  await settle();
  assert.equal(document.getElementById('teleport-prompt').open, true);
  assert.equal(document.getElementById('teleport-reply-wrap').hidden, false, 'the reply field is there');
  assert.equal(document.focusedId, 'teleport-decline');
});

test('a teleport request cannot be accepted in its first moment', async () => {
  const { document, clock, calls, raise } = loadTeleport();
  raise('teleport-request', { fromName: 'Some One' });
  await settle();
  document.getElementById('teleport-prompt-form').fire('submit');
  await settle();
  assert.deepEqual(calls, [], 'nothing was sent');
  assert.equal(document.getElementById('teleport-prompt').open, true, 'and the prompt stays up');
  clock.advance(600);
  document.getElementById('teleport-reply').value = '  On my way  ';
  document.getElementById('teleport-prompt-form').fire('submit');
  await settle();
  assert.deepEqual(calls, [['accept request', 'On my way']]);
});

test('a teleport prompt can be declined at once', async () => {
  const { document, calls, raise } = loadTeleport();
  raise('teleport-offer', { fromName: 'Some One' });
  await settle();
  assert.equal(document.focusedId, 'teleport-decline');
  document.getElementById('teleport-decline').fire('click');
  await settle();
  assert.deepEqual(calls, [['decline offer']]);
});
