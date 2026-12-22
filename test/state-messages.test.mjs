// Unit tests for the message patches of src/js/state.ts (BeeState): a card
// that was answered keeps everything it showed. The answer names two fields
// of the card - that it is resolved, and how - and nothing else changes.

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

const DIALOG = {
  objectId: 'aaaaaaaa-0000-0000-0000-00000000000a',
  objectName: 'Door',
  ownerName: 'Ruth Resident',
  message: 'Open the door?',
  buttons: ['Yes', 'No'],
  channel: -77,
  resolved: false,
  response: ''
};

test('an answered script dialog keeps its question, its buttons and its owner', () => {
  const BeeState = boot();
  BeeState.addEventMessage({ id: 'e1', kind: 'script-dialog', text: '', dialog: Object.assign({}, DIALOG) });
  const seen = [];
  BeeState.on('event-updated', (msg) => seen.push(msg));

  assert.equal(BeeState.patchMessage('e1', { dialog: { resolved: true, response: 'Yes' } }), true);

  const msg = BeeState.get().eventMessages[0];
  assert.deepEqual(msg.dialog, Object.assign({}, DIALOG, { resolved: true, response: 'Yes' }));
  assert.equal(seen.length, 1);
  assert.equal(seen[0], msg);
});

test('the same holds for a card in nearby chat', () => {
  const BeeState = boot();
  BeeState.addChatMessage({ id: 'c1', kind: 'script-dialog', text: '', dialog: Object.assign({}, DIALOG) });
  const seen = [];
  BeeState.on('chat-updated', (msg) => seen.push(msg));

  assert.equal(BeeState.patchMessage('c1', { dialog: { resolved: true, response: 'No' } }), true);

  const msg = BeeState.get().chatMessages[0];
  assert.deepEqual(msg.dialog, Object.assign({}, DIALOG, { resolved: true, response: 'No' }));
  assert.equal(seen.length, 1);
});

test('a permission card keeps its list, a prompt its kind, a payment its amount', () => {
  const BeeState = boot();
  const permission = { taskId: 't', itemId: 'i', questions: 2, lines: ['Take money'], caution: true, resolved: false };
  const prompt = { type: 'load-url', objectName: 'Board', url: 'https://example.com/', message: 'Visit', resolved: false };
  const payment = { amount: 250, from: 'Ruth Resident', seen: false };
  BeeState.addEventMessage({ id: 'p1', kind: 'script-permission', permission: Object.assign({}, permission) });
  BeeState.addEventMessage({ id: 'p2', kind: 'interactive-prompt', prompt: Object.assign({}, prompt) });
  BeeState.addEventMessage({ id: 'p3', kind: 'payment', payment: Object.assign({}, payment) });

  BeeState.patchMessage('p1', { permission: { resolved: true, response: 'allowed' } });
  BeeState.patchMessage('p2', { prompt: { resolved: true, response: 'opened' } });
  BeeState.patchMessage('p3', { payment: { seen: true } });

  const [one, two, three] = BeeState.get().eventMessages;
  assert.deepEqual(one.permission, Object.assign({}, permission, { resolved: true, response: 'allowed' }));
  assert.deepEqual(two.prompt, Object.assign({}, prompt, { resolved: true, response: 'opened' }));
  assert.deepEqual(three.payment, Object.assign({}, payment, { seen: true }));
});

test('a field of the message itself is replaced, and a patch is not kept by reference', () => {
  const BeeState = boot();
  BeeState.addEventMessage({ id: 'e2', kind: 'script-dialog', text: 'old', dialog: Object.assign({}, DIALOG) });
  const patch = { text: 'new', dialog: { resolved: true, response: 'Yes' } };

  BeeState.patchMessage('e2', patch);

  const msg = BeeState.get().eventMessages[0];
  assert.equal(msg.text, 'new');
  assert.notEqual(msg.dialog, patch.dialog);
  assert.deepEqual(patch, { text: 'new', dialog: { resolved: true, response: 'Yes' } });
  // A part the message never had is taken as given.
  BeeState.patchMessage('e2', { prompt: { resolved: true } });
  assert.deepEqual(msg.prompt, { resolved: true });
  assert.equal(BeeState.patchMessage('nobody', { text: 'x' }), false);
});
