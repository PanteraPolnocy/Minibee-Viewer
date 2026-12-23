// Tests for sending a private or group message: src/js/ui/im.ts (BeeIm)
// hands it to src/js/core/transport.ts (BeeTransport), which hands it to the
// adapter. The grid does not say our own messages back, so the conversation
// shows the line itself - once the core has taken it. A message the core
// refuses was not sent: it is not shown as sent, its reason is shown, and the
// words come back into the box. Both modules are the real ones; only the
// adapter, the page and the state are stand-ins.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule, englishOnlyI18n } from './load-module.mjs';

const flush = () => new Promise((resolve) => setImmediate(resolve));

// What the core rejects a command with: one of its lines, as a string.
const REFUSAL = JSON.stringify({ key: 'err.noActiveSession', text: 'No active session', args: {} });

const PAT = 'aaaaaaaa-0000-0000-0000-000000000001';
const QUINN = 'aaaaaaaa-0000-0000-0000-000000000002';

function makeElement(id) {
  const listeners = {};
  const classes = new Set();
  return {
    id, value: '', innerHTML: '', textContent: '', title: '', hidden: false, disabled: false, dataset: {},
    classList: {
      toggle(name, on) { if (on) classes.add(name); else classes.delete(name); },
      contains: (name) => classes.has(name)
    },
    addEventListener(name, fn) { (listeners[name] = listeners[name] || []).push(fn); },
    fire(name, event) { (listeners[name] || []).forEach((fn) => fn(event)); },
    setAttribute() {}, removeAttribute() {}, getAttribute: () => null,
    querySelector: () => null, querySelectorAll: () => [], contains: () => false, getClientRects: () => []
  };
}

function boot(adapter) {
  const elements = new Map();
  const document = {
    getElementById(id) {
      if (!elements.has(id)) elements.set(id, makeElement(id));
      return elements.get(id);
    },
    querySelector: () => null,
    querySelectorAll: () => [],
    addEventListener() {}
  };
  const i18n = englishOnlyI18n();
  const toasts = [];
  const shown = [];
  const view = { online: true, resized: 0 };
  // Two private conversations; the first is the open one.
  const state = {
    activeImSession: 'with-pat',
    agent: { id: 'me', name: 'me.myself', displayName: 'Me Myself' },
    imSessions: {
      'with-pat': { type: 'p2p', participant: { id: PAT, name: 'Pat' }, messages: [] },
      'with-quinn': { type: 'p2p', participant: { id: QUINN, name: 'Quinn' }, messages: [] }
    }
  };
  const transport = loadBeeModule('js/core/transport.ts', 'BeeTransport', { console: { error() {} } });
  if (adapter) transport.use(adapter);
  let ids = 0;
  const im = loadBeeModule('js/ui/im.ts', 'BeeIm', {
    window: {},
    document,
    // The pause after which typing counts as stopped never runs out here.
    setTimeout: () => 1,
    clearTimeout() {},
    BeeI18n: i18n,
    BeeNavigation: { isTabActive: () => true },
    BeeState: {
      on() {},
      get: () => state,
      gridOnline: () => view.online,
      addImMessage(sessionId, message) { shown.push([sessionId, message]); }
    },
    BeeTransport: transport,
    BeeUtils: {
      bindAutoGrowTextarea: () => () => { view.resized += 1; },
      errText: (err) => i18n.fromCore(err),
      showToast: (text, type) => { toasts.push([text, type]); },
      uuid: () => 'line-' + (ids += 1)
    }
  });
  im.init();
  const input = document.getElementById('im-input');
  const submit = (text) => {
    input.value = text;
    let prevented = 0;
    document.getElementById('im-form').fire('submit', { preventDefault() { prevented += 1; } });
    assert.equal(prevented, 1, 'the form never posts the page');
  };
  return { input, toasts, shown, view, state, submit };
}

test('a message the core takes is shown in its conversation once it is taken', async () => {
  const sent = [];
  const v = boot({ sendIm: (sessionId, text) => { sent.push([sessionId, text]); return Promise.resolve({ ok: true }); } });
  const resizedBefore = v.view.resized;
  const before = Date.now();
  v.submit('  hello there  ');
  assert.deepEqual(sent, [['with-pat', 'hello there']]);
  assert.equal(v.input.value, '', 'the box is emptied at once');
  assert.equal(v.view.resized, resizedBefore + 1, 'and is as low again as an empty one');
  assert.deepEqual(v.shown, [], 'nothing is shown as sent before the core has taken it');
  await flush();
  assert.equal(v.shown.length, 1);
  const [sessionId, line] = v.shown[0];
  assert.equal(sessionId, 'with-pat');
  assert.equal(line.text, 'hello there');
  assert.equal(line.outgoing, true);
  assert.equal(line.fromId, 'me');
  assert.equal(line.fromName, 'Me Myself');
  assert.equal(line.id, 'line-1');
  assert.ok(line.timestamp >= before && line.timestamp <= Date.now(), 'timed when it was taken');
  assert.equal(v.input.value, '');
  assert.deepEqual(v.toasts, []);
});

test('a message is shown in the conversation it was written in, wherever the reader is by then', async () => {
  const v = boot({ sendIm: () => Promise.resolve({ ok: true }) });
  v.submit('hello');
  v.state.activeImSession = 'with-quinn';
  await flush();
  assert.deepEqual(v.shown.map((s) => s[0]), ['with-pat']);
});

test('an own line is signed with the display name, else the account name, else a word for oneself', async () => {
  const v = boot({ sendIm: () => Promise.resolve({ ok: true }) });
  v.state.agent = { id: 'me', name: 'me.myself' };
  v.submit('one');
  await flush();
  v.state.agent = { id: 'me' };
  v.submit('two');
  await flush();
  v.state.agent = null;
  v.submit('three');
  await flush();
  assert.deepEqual(v.shown.map((s) => [s[1].text, s[1].fromId, s[1].fromName]),
    [['one', 'me', 'me.myself'], ['two', 'me', 'You'], ['three', '', 'You']]);
});

test('sending a message ends the word that its writer is typing', () => {
  const typing = [];
  const v = boot({
    sendIm: () => Promise.resolve({ ok: true }),
    sendTypingState: (sessionId, on) => { typing.push([sessionId, on]); }
  });
  v.input.value = 'hel';
  v.input.fire('input', {});
  assert.deepEqual(typing, [['with-pat', true]]);
  v.submit('hello');
  assert.deepEqual(typing, [['with-pat', true], ['with-pat', false]]);
});

test('a message the core refuses is not shown as sent, and is given back with the reason', async () => {
  const v = boot({ sendIm: () => Promise.reject(REFUSAL) });
  v.submit('a private word');
  assert.equal(v.input.value, '', 'emptied at once, as for any message');
  const resizedBefore = v.view.resized;
  await flush();
  assert.deepEqual(v.shown, [], 'what was not sent is not in the conversation');
  assert.deepEqual(v.toasts, [['No active session', 'error']]);
  assert.equal(v.input.value, 'a private word');
  assert.equal(v.view.resized, resizedBefore + 1, 'and the box grows back to fit it');
});

test('a refused message does not take the place of what was typed since', async () => {
  const v = boot({ sendIm: () => Promise.reject(REFUSAL) });
  v.submit('a private word');
  v.input.value = 'the next line';
  await flush();
  assert.equal(v.input.value, 'the next line');
  assert.equal(v.toasts.length, 1, 'the reason is still shown');
});

test('a refused message never lands in the box of another conversation', async () => {
  // The box is one for all conversations: words meant for Pat, put back while
  // Quinn's conversation is open, would go to Quinn with the next Enter.
  const v = boot({ sendIm: () => Promise.reject(REFUSAL) });
  v.submit('a private word');
  v.state.activeImSession = 'with-quinn';
  await flush();
  assert.equal(v.input.value, '');
  assert.equal(v.toasts.length, 1, 'the reason is still shown');
  assert.deepEqual(v.shown, []);
});

test('a refusal with no words shows none, and the message still comes back', async () => {
  const v = boot({ sendIm: () => Promise.reject(null) });
  v.submit('hello');
  await flush();
  assert.deepEqual(v.toasts, []);
  assert.equal(v.input.value, 'hello');
  assert.deepEqual(v.shown, []);
});

test('nothing is sent for an empty line, with no conversation open, or while the grid is out of reach', async () => {
  const sent = [];
  const v = boot({ sendIm: (sessionId, text) => { sent.push(text); return Promise.resolve(); } });
  v.submit('   ');
  assert.equal(v.input.value, '   ');
  v.view.online = false;
  v.submit('hello');
  assert.equal(v.input.value, 'hello', 'the words stay in the box for when they can be sent');
  v.view.online = true;
  v.state.activeImSession = null;
  v.submit('hello');
  assert.equal(v.input.value, 'hello');
  await flush();
  assert.deepEqual(sent, []);
  assert.deepEqual(v.shown, []);
});

test('the transport hands back a promise whatever the adapter returns', async () => {
  // An adapter that answers with a plain value, and no adapter at all.
  const plain = boot({ sendIm: () => undefined });
  plain.submit('hello');
  await flush();
  assert.equal(plain.input.value, '');
  assert.equal(plain.shown.length, 1);
  const none = boot(null);
  none.submit('hello');
  await flush();
  assert.equal(none.input.value, '');
  assert.deepEqual(none.toasts, []);
});
