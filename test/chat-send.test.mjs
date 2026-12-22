// Tests for sending a line of nearby chat: src/js/ui/chat.ts (BeeChat) hands
// it to src/js/core/transport.ts (BeeTransport), which hands it to the
// adapter. A line the core refuses was not said, so its reason is shown and
// the line comes back into the box. Both modules are the real ones; only the
// adapter, the page and the state are stand-ins.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule, englishOnlyI18n } from './load-module.mjs';

const flush = () => new Promise((resolve) => setImmediate(resolve));

// What the core rejects a command with: one of its lines, as a string.
const REFUSAL = JSON.stringify({
  key: 'err.chatChannelRange',
  text: 'Chat channel must be between -2147483648 and 2147483647',
  args: { min: -2147483648, max: 2147483647 }
});

function makeElement(id) {
  const listeners = {};
  return {
    id, value: '', innerHTML: '', focused: 0,
    addEventListener(name, fn) { (listeners[name] = listeners[name] || []).push(fn); },
    fire(name, event) { (listeners[name] || []).forEach((fn) => fn(event)); },
    focus() { this.focused += 1; }
  };
}

function boot(adapter) {
  const elements = new Map();
  const document = {
    getElementById(id) {
      if (!elements.has(id)) elements.set(id, makeElement(id));
      return elements.get(id);
    }
  };
  const i18n = englishOnlyI18n();
  const toasts = [];
  const view = { online: true, resized: 0 };
  const transport = loadBeeModule('js/core/transport.ts', 'BeeTransport', { console: { error() {} } });
  if (adapter) transport.use(adapter);
  const chat = loadBeeModule('js/ui/chat.ts', 'BeeChat', {
    document,
    BeeI18n: i18n,
    BeeSlurl: {},
    BeeState: { on() {}, get: () => ({ activeTab: 'chat' }), gridOnline: () => view.online },
    BeeTransport: transport,
    BeeUtils: {
      bindAutoGrowTextarea: () => () => { view.resized += 1; },
      errText: (err) => i18n.fromCore(err),
      showToast: (text, type) => { toasts.push([text, type]); }
    }
  });
  chat.init();
  const input = document.getElementById('chat-input');
  const volume = document.getElementById('chat-volume');
  const submit = (text) => {
    input.value = text;
    let prevented = 0;
    document.getElementById('chat-form').fire('submit', { preventDefault() { prevented += 1; } });
    assert.equal(prevented, 1, 'the form never posts the page');
  };
  return { input, volume, toasts, view, submit };
}

test('a line the core takes leaves the box empty and says nothing more', async () => {
  const sent = [];
  const v = boot({ sendChat: (text, options) => { sent.push([text, options]); return Promise.resolve({ ok: true }); } });
  v.volume.value = 'shout';
  v.submit('  /5 open  ');
  assert.deepEqual(sent, [['/5 open', { type: 'shout' }]]);
  assert.equal(v.input.value, '');
  assert.equal(v.input.focused, 1, 'the box keeps the cursor');
  await flush();
  assert.equal(v.input.value, '');
  assert.deepEqual(v.toasts, []);

  // No volume chosen is ordinary speech.
  v.volume.value = '';
  v.submit('hello');
  assert.deepEqual(sent[1], ['hello', { type: 'normal' }]);
});

test('a line the core refuses is given back with the reason', async () => {
  const v = boot({ sendChat: () => Promise.reject(REFUSAL) });
  v.submit('/99999999999 secret');
  assert.equal(v.input.value, '', 'emptied at once, as for any line');
  const resizedBefore = v.view.resized;
  await flush();
  assert.deepEqual(v.toasts, [['Chat channel must be between -2147483648 and 2147483647', 'error']]);
  assert.equal(v.input.value, '/99999999999 secret');
  assert.equal(v.view.resized, resizedBefore + 1, 'and the box grows back to fit it');
});

test('a refused line does not take the place of what was typed since', async () => {
  const v = boot({ sendChat: () => Promise.reject(REFUSAL) });
  v.submit('/99999999999 secret');
  v.input.value = 'the next line';
  await flush();
  assert.equal(v.input.value, 'the next line');
  assert.equal(v.toasts.length, 1, 'the reason is still shown');
});

test('a refusal with no words shows none, and the line still comes back', async () => {
  const v = boot({ sendChat: () => Promise.reject(null) });
  v.submit('hello');
  await flush();
  assert.deepEqual(v.toasts, []);
  assert.equal(v.input.value, 'hello');
});

test('nothing is sent for an empty line, or while the grid is out of reach', async () => {
  const sent = [];
  const v = boot({ sendChat: (text) => { sent.push(text); return Promise.resolve(); } });
  v.submit('   ');
  assert.equal(v.input.value, '   ');
  v.view.online = false;
  v.submit('hello');
  assert.equal(v.input.value, 'hello', 'the line stays in the box for when it can be said');
  assert.deepEqual(sent, []);
});

test('the transport hands back a promise whatever the adapter returns', async () => {
  // An adapter that answers with a plain value, and no adapter at all.
  const plain = boot({ sendChat: () => undefined });
  plain.submit('hello');
  await flush();
  assert.equal(plain.input.value, '');
  const none = boot(null);
  none.submit('hello');
  await flush();
  assert.equal(none.input.value, '');
  assert.deepEqual(none.toasts, []);
});
