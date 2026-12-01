// Tests for the login form in src/js/ui/login.ts (BeeLogin): what happens to
// the password field once the grid has answered. The module is loaded as an
// IIFE with a stand-in document, like the other frontend tests.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

// One element per id, created on first use, with the few members the form
// touches.
function makeDocument() {
  const nodes = new Map();
  const node = (id) => {
    if (!nodes.has(id)) {
      const listeners = {};
      nodes.set(id, {
        id,
        value: '',
        checked: false,
        hidden: false,
        disabled: false,
        textContent: '',
        classList: { toggle: () => {} },
        addEventListener: (type, fn) => { listeners[type] = fn; },
        fire: (type, event) => listeners[type](event)
      });
    }
    return nodes.get(id);
  };
  return { getElementById: node };
}

function load(login) {
  const document = makeDocument();
  const BeeLogin = loadBeeModule('js/ui/login.ts', 'BeeLogin', {
    document,
    window: { BeeApp: { login } },
    console: { error: () => {} },
    BeeSLBridge: {},
    BeeState: { patch: () => {} },
    BeeUtils: {
      storageGet: () => null,
      storageSet: () => {},
      storageRemove: () => {},
      storageKeys: () => [],
      errText: (err) => (err && err.message) || ''
    }
  });
  BeeLogin.init();
  document.getElementById('login-username').value = 'Some One';
  document.getElementById('login-password').value = 'correct horse';
  document.getElementById('login-grid').value = 'agni';
  const submit = () => document.getElementById('login-form').fire('submit', { preventDefault: () => {} });
  return { document, submit };
}

test('a successful login leaves no password in the field', async () => {
  const seen = [];
  const { document, submit } = load(async (credentials) => { seen.push(credentials.password); });
  await submit();
  assert.deepEqual(seen, ['correct horse'], 'the password was handed over once');
  assert.equal(document.getElementById('login-password').value, '');
  assert.equal(document.getElementById('login-username').value, 'Some One', 'the name stays');
});

test('a refused login keeps the password for the retry', async () => {
  const { document, submit } = load(async () => { throw new Error('Wrong password'); });
  await submit();
  assert.equal(document.getElementById('login-password').value, 'correct horse');
  assert.equal(document.getElementById('login-error').textContent, 'Wrong password');
});
