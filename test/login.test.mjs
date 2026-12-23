// Tests for the login form in src/js/ui/login.ts (BeeLogin): what happens to
// the password field once the grid has answered, and what the form shows
// while the grid hands a login on to another of its servers. The module is
// loaded as an IIFE with a stand-in document, like the other frontend tests.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { loadBeeModule } from './load-module.mjs';

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), 'utf8');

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
        removeEventListener: (type) => { delete listeners[type]; },
        setAttribute: () => {},
        focus: () => {},
        fire: (type, event) => listeners[type](event)
      });
    }
    return nodes.get(id);
  };
  return { getElementById: node };
}

// The page as it is served: the status line is there, and hidden.
function servedDocument() {
  const document = makeDocument();
  document.getElementById('login-status').hidden = true;
  return document;
}

function load(login, options = {}) {
  const document = servedDocument();
  const heard = {};
  const stubs = {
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
      errText: (err) => (err && err.message) || '',
      dismissDialog: () => {}
    }
  };
  if (!options.noTransport) stubs.BeeTransport = { on: (name, fn) => { heard[name] = fn; } };
  const BeeLogin = loadBeeModule('js/ui/login.ts', 'BeeLogin', stubs);
  BeeLogin.init();
  document.getElementById('login-username').value = 'Some One';
  document.getElementById('login-password').value = 'correct horse';
  document.getElementById('login-grid').value = 'agni';
  const submit = () => document.getElementById('login-form').fire('submit', { preventDefault: () => {} });
  // What the core says of a login handed on, as the bridge passes it to the page.
  const core = (payload) => heard['login-progress'](payload);
  const status = () => {
    const line = document.getElementById('login-status');
    return line.hidden ? null : line.textContent;
  };
  return { document, submit, core, status, heard };
}

// A login the test ends by hand, so that it can look at the form meanwhile.
function heldLogin() {
  const held = { credentials: null };
  held.login = (credentials) => new Promise((resolve, reject) => {
    held.credentials = credentials;
    held.accept = resolve;
    held.refuse = reject;
  });
  return held;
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

test('what the grid says of a login it hands on shows while that login is on its way', async () => {
  const held = heldLogin();
  const page = load(held.login);
  assert.equal(page.status(), null, 'nothing to say before a login');
  const done = page.submit();
  assert.equal(page.status(), null, 'nor while the first server is asked');

  page.core({ message: 'Trying the next login server...' });
  assert.equal(page.status(), 'Trying the next login server...', 'the grid\'s own words');
  page.core({ message: 'And one more...' });
  assert.equal(page.status(), 'And one more...', 'the newest of them');

  held.accept();
  await done;
  assert.equal(page.status(), null, 'gone once the login is in');
  assert.equal(page.document.getElementById('login-status').textContent, '', 'with nothing left behind');
});

test('the words go when the login is refused, and the refusal stays', async () => {
  const held = heldLogin();
  const page = load(held.login);
  const done = page.submit();
  page.core({ message: 'Trying the next login server...' });
  held.refuse(new Error('Wrong password'));
  await done;
  assert.equal(page.status(), null);
  assert.equal(page.document.getElementById('login-error').textContent, 'Wrong password');
  assert.equal(page.document.getElementById('login-error').hidden, false);

  // The next login starts with a clean line, and hears its own handover.
  const again = page.submit();
  assert.equal(page.status(), null);
  page.core({ message: 'Once more...' });
  assert.equal(page.status(), 'Once more...');
  held.accept();
  await again;
  assert.equal(page.status(), null);
});

test('a handover with no login from the form under way shows nothing', async () => {
  // A reconnect is handed on as well: the core says so, and the form is not on screen.
  const held = heldLogin();
  const page = load(held.login);
  page.core({ message: 'Trying the next login server...' });
  assert.equal(page.status(), null, 'before any login');
  const done = page.submit();
  held.accept();
  await done;
  page.core({ message: 'Trying the next login server...' });
  assert.equal(page.status(), null, 'and after one');
});

test('words that are none leave the line hidden', async () => {
  const held = heldLogin();
  const page = load(held.login);
  const done = page.submit();
  for (const nothing of [undefined, null, {}, { message: '' }, { message: null }]) {
    page.core(nothing);
    assert.equal(page.status(), null, JSON.stringify(nothing));
  }
  page.core({ message: 'Trying the next login server...' });
  page.core({ message: '' });
  assert.equal(page.status(), null, 'and take a line shown away');
  held.accept();
  await done;
});

test('a question of the grid takes the handover line away', async () => {
  const held = heldLogin();
  const page = load(held.login);
  const done = page.submit();
  page.core({ message: 'Trying the next login server...' });
  assert.equal(page.status(), 'Trying the next login server...');

  // The server the login was handed on to wants a code.
  const answer = held.credentials.onChallenge({ type: 'mfa', message: 'Enter your code' });
  assert.equal(page.status(), null, 'the dialog speaks now');
  page.document.getElementById('challenge-decline').fire('click', {});
  assert.deepEqual(await answer, { action: 'decline' });

  held.refuse(new Error('Login cancelled.'));
  await done;
});

test('the form works where the page has no transport to listen to', async () => {
  const seen = [];
  const { submit, heard } = load(async (credentials) => { seen.push(credentials.username); }, { noTransport: true });
  await submit();
  assert.deepEqual(seen, ['Some One']);
  assert.deepEqual(Object.keys(heard), []);
});

test('the handover of a login has one name from the core to the form, and a line to stand in', () => {
  const NAME = 'login-progress';
  // The core says it where a login is followed from server to server.
  const login = read('src-tauri/src/bridge/login.rs');
  assert.equal(login.split('"minibee-viewer://' + NAME + '"').length, 2, 'said in one place');
  assert.ok(login.includes('app.emit("minibee-viewer://' + NAME + '", json!({ "message": words }))'), 'with the words as its message');

  // The bridge passes it on untouched, once.
  const list = /const PASSTHROUGH = \[([\s\S]*?)\];/.exec(read('src/js/core/sl-bridge.ts'));
  assert.ok(list, 'the bridge lists the events it passes on');
  const names = (list[1].match(/'[^']+'/g) || []).map((quoted) => quoted.slice(1, -1));
  assert.ok(names.includes(NAME), 'the handover among them');
  assert.equal(new Set(names).size, names.length, 'an event listed twice would arrive twice');

  // The form listens, and the page has the line it writes into: hidden until
  // there is something to say, read out politely, and above the button.
  assert.ok(read('src/js/ui/login.ts').includes("BeeTransport.on('" + NAME + "'"), 'the form listens for it');
  const html = read('src/index.html');
  assert.equal(html.split('id="login-status"').length, 2, 'one line');
  assert.match(html, /<p id="login-status" class="login-status" role="status" hidden><\/p>\s*<button type="submit"[^>]*id="login-submit"/);
});
