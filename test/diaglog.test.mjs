// The page's half of the diagnostic log: BeeDiag in src/js/diaglog.ts.
//
// Whether a log is kept is decided once, when the program starts, by the
// core (the --enablelogfiles switch or MINIBEE_ENABLE_LOGFILES); no setting
// of the page has a say in it. The page asks the core once and from then on
// either hands every line over or sends nothing at all.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

const flush = () => new Promise((resolve) => setImmediate(resolve));

// A page with a core that answers the question "is a log kept?" as told.
function boot(answer) {
  const calls = [];
  const hooks = {};
  const BeeBridge = {
    invoke(cmd, args) {
      calls.push(args === undefined ? [cmd] : [cmd, args]);
      if (cmd === 'bridge_log_path') return typeof answer === 'function' ? answer() : Promise.resolve(answer);
      return Promise.resolve({ ok: true });
    }
  };
  const window = { addEventListener(type, fn) { (hooks[type] = hooks[type] || []).push(fn); } };
  const diag = loadBeeModule('js/diaglog.ts', 'BeeDiag', { BeeBridge, window });
  return {
    diag, calls, hooks,
    lines: () => calls.filter((c) => c[0] === 'bridge_log').map((c) => c[1])
  };
}

test('with no log kept, the page sends the core nothing and hooks nothing', async () => {
  const { diag, calls, hooks, lines } = boot({ enabled: false, path: 'C:/tmp/minibee-viewer/minibee-viewer-7.log' });
  diag.log('voice', 'said before the answer');
  assert.equal(await diag.init(), false);
  diag.log('voice', 'joined');
  diag.log('parcel-music', 'stream refused: no host=radio.example');
  await flush();
  assert.deepEqual(calls, [['bridge_log_path']], 'the one question, and no line after it');
  assert.deepEqual(lines(), []);
  assert.deepEqual(Object.keys(hooks), []);
  assert.equal(diag.isEnabled(), false);
});

test('with a log kept, every line goes to the core under its source', async () => {
  const { diag, calls, lines } = boot({ enabled: true, path: 'C:/tmp/minibee-viewer/minibee-viewer-7.log' });
  assert.equal(diag.isEnabled(), false, 'not before the core has said so');
  assert.equal(await diag.init(), true);
  assert.equal(diag.isEnabled(), true);
  assert.deepEqual(calls[0], ['bridge_log_path']);
  assert.deepEqual(lines(), [
    { source: 'js', message: 'frontend diaglog attached; core log at C:/tmp/minibee-viewer/minibee-viewer-7.log' }
  ]);
  diag.log('parcel-music', 'stream refused: no host=radio.example');
  diag.log('', 'a line from nowhere');
  diag.log('voice', 42);
  assert.deepEqual(lines().slice(1), [
    { source: 'parcel-music', message: 'stream refused: no host=radio.example' },
    { source: 'js', message: 'a line from nowhere' },
    { source: 'voice', message: '42' }
  ]);
});

test('the core is asked once, however often the page starts the log', async () => {
  const { diag, calls } = boot({ enabled: true, path: '' });
  assert.equal(await diag.init(), true);
  assert.equal(await diag.init(), true);
  assert.equal(calls.filter((c) => c[0] === 'bridge_log_path').length, 1);
  assert.equal(calls.filter((c) => c[0] === 'bridge_log').length, 1, 'and it says so once');
  assert.equal(calls[1][1].message, 'frontend diaglog attached; core log at ?');
});

test('a core that cannot be asked, or does not say yes, means no log', async () => {
  const answers = [
    () => { throw new Error('no ipc'); },
    () => Promise.reject(new Error('ipc down')),
    null,
    {},
    { enabled: 0, path: 'x' },
    { path: 'C:/tmp/x.log' }
  ];
  for (const answer of answers) {
    const { diag, lines, hooks } = boot(answer);
    assert.equal(await diag.init(), false);
    diag.log('voice', 'joined');
    await flush();
    assert.deepEqual(lines(), []);
    assert.deepEqual(Object.keys(hooks), []);
    assert.equal(diag.isEnabled(), false);
  }
});

test('with a log kept, what the page did not catch is written too', async () => {
  const { diag, hooks, lines } = boot({ enabled: true, path: 'x' });
  await diag.init();
  assert.deepEqual(Object.keys(hooks).sort(), ['error', 'unhandledrejection']);
  hooks.error[0]({ message: 'boom', filename: 'js/app.js', lineno: 3, colno: 7 });
  hooks.error[0]({});
  hooks.unhandledrejection[0]({ reason: { stack: 'Error: late\n    at later (js/app.js:9:1)' } });
  hooks.unhandledrejection[0]({ reason: 'just a word' });
  hooks.unhandledrejection[0]({});
  assert.deepEqual(lines().slice(1), [
    { source: 'js-error', message: 'boom @ js/app.js:3:7' },
    { source: 'js-error', message: 'error' },
    { source: 'js-reject', message: 'Error: late\n    at later (js/app.js:9:1)' },
    { source: 'js-reject', message: 'just a word' },
    { source: 'js-reject', message: 'unhandledrejection' }
  ]);
});

test('a line the core cannot take is nobody\'s error', async () => {
  let broken = false;
  const calls = [];
  const BeeBridge = {
    invoke(cmd) {
      calls.push(cmd);
      if (cmd === 'bridge_log_path') return Promise.resolve({ enabled: true, path: 'x' });
      if (broken) throw new Error('ipc gone');
      return Promise.resolve({ ok: true });
    }
  };
  const diag = loadBeeModule('js/diaglog.ts', 'BeeDiag', { BeeBridge, window: { addEventListener() {} } });
  await diag.init();
  broken = true;
  assert.doesNotThrow(() => diag.log('voice', 'joined'));
  assert.deepEqual(calls, ['bridge_log_path', 'bridge_log', 'bridge_log']);
});
