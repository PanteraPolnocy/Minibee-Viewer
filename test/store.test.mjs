// Tests for the persistent store in src/js/utils.ts: everything the viewer
// remembers between runs is one file, read once at the start and pushed back
// key by key. The file is read again before every push and only the keys this
// run changed are laid over it - so what the push is handed must be the file,
// or nothing: a file that cannot be read just now is never taken for an empty
// one, or the next change would be saved over every other setting.
//
// The module is the real one; the core, the page and the clock are stand-ins.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

const flush = () => new Promise((resolve) => setImmediate(resolve));

// What the core rejects a command with: one of its lines, as a string.
const UNREADABLE = JSON.stringify({
  key: 'err.settingsReadFailed', text: 'Could not read settings: in use', args: { error: 'in use' }
});
const UNWRITABLE = JSON.stringify({
  key: 'err.settingsWriteFailed', text: 'Could not write settings: disk full', args: { error: 'disk full' }
});

// A clock that moves when the test says so.
function makeClock() {
  let now = 0;
  let ids = 0;
  const timers = new Map();
  return {
    setTimeout(fn, ms) { ids += 1; timers.set(ids, { at: now + (ms || 0), fn }); return ids; },
    clearTimeout(id) { timers.delete(id); },
    // Let time pass: each timer that falls due runs in its turn, and what it
    // started has settled before the next one runs.
    async advance(ms) {
      const end = now + ms;
      for (;;) {
        await flush();
        let next = null;
        for (const [id, timer] of timers) {
          if (timer.at <= end && (!next || timer.at < next.timer.at)) next = { id, timer };
        }
        if (!next) break;
        timers.delete(next.id);
        now = next.timer.at;
        next.timer.fn();
      }
      now = end;
      await flush();
    },
    waiting: () => timers.size
  };
}

const copy = (value) => JSON.parse(JSON.stringify(value));

// The core's side of the store: a file, and refusals a test queues up.
function boot(file, backend) {
  const clock = makeClock();
  const disk = { file: copy(file), refuseLoad: [], refuseSave: [], oddLoad: [] };
  const calls = [];
  const listeners = {};
  const listen = (name, fn) => { (listeners[name] = listeners[name] || []).push(fn); };
  // Where notices are shown: each is a line with a look, there until removed.
  const notices = [];
  const corner = { parentNode: {}, appendChild(el) { notices.push(el); } };
  const document = {
    createElement: () => ({ addEventListener() {}, remove() { notices.splice(notices.indexOf(this), 1); } }),
    getElementById: (id) => (id === 'toast-container' ? corner : null),
    elementFromPoint: () => null,
    visibilityState: 'visible',
    addEventListener: listen
  };
  const shown = () => notices.map((el) => [el.textContent, el.className]);
  const BeeBridge = backend || {
    invoke(cmd, args) {
      calls.push(cmd);
      if (cmd === 'settings_load') {
        if (disk.refuseLoad.length) return Promise.reject(disk.refuseLoad.shift());
        if (disk.oddLoad.length) return Promise.resolve(disk.oddLoad.shift());
        return Promise.resolve({ ok: true, settings: copy(disk.file), path: 'settings.json' });
      }
      if (disk.refuseSave.length) return Promise.reject(disk.refuseSave.shift());
      disk.file = copy(args.settings);
      return Promise.resolve({ ok: true });
    }
  };
  const BeeUtils = loadBeeModule('js/utils.ts', 'BeeUtils', {
    window: { addEventListener: listen },
    document,
    navigator: {},
    localStorage: {},
    BeeBridge,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout
  });
  const count = (cmd) => calls.filter((c) => c === cmd).length;
  const fire = (name) => (listeners[name] || []).forEach((fn) => fn());
  return { BeeUtils, clock, disk, calls, count, document, fire, shown };
}

test('the file is read at the start, and a change is laid over what the file holds by then', async () => {
  const v = boot({ theme: 'dark', volume: 40 });
  await v.BeeUtils.storageInit();
  assert.equal(v.BeeUtils.storageGet('theme', 'none'), 'dark');
  assert.equal(v.BeeUtils.storageGet('missing', 'none'), 'none');
  assert.deepEqual(v.BeeUtils.storageKeys().sort(), ['theme', 'volume']);

  // Another instance on the same machine saves its own change meanwhile.
  v.disk.file.volume = 70;
  v.disk.file.radar = true;
  v.BeeUtils.storageSet('theme', 'light');
  assert.equal(v.BeeUtils.storageGet('theme'), 'light', 'read back at once, from memory');
  assert.equal(v.count('settings_save'), 0, 'changes are gathered before they are pushed');
  await v.clock.advance(399);
  assert.equal(v.count('settings_save'), 0);
  await v.clock.advance(1);
  assert.deepEqual(v.disk.file, { theme: 'light', volume: 70, radar: true });
  assert.equal(v.count('settings_save'), 1);
  // Nothing more is pushed while nothing changes.
  await v.clock.advance(60000);
  assert.equal(v.count('settings_save'), 1);
  assert.equal(v.clock.waiting(), 0);
  v.BeeUtils.storageReport();
  assert.deepEqual(v.shown(), [], 'a store that was read has nothing to report');
});

test('a key removed leaves the file, and nothing else does', async () => {
  const v = boot({ theme: 'dark', volume: 40 });
  await v.BeeUtils.storageInit();
  v.BeeUtils.storageRemove('never-there');
  await v.clock.advance(60000);
  assert.deepEqual(v.calls, ['settings_load'], 'a key that was not there changes nothing');
  v.BeeUtils.storageRemove('theme');
  await v.clock.advance(400);
  assert.deepEqual(v.disk.file, { volume: 40 });
  assert.equal(v.BeeUtils.storageGet('theme', 'none'), 'none');
});

test('what is stored is handed back as it is, however little it is', async () => {
  const v = boot({ muted: false, volume: 0, note: '' });
  await v.BeeUtils.storageInit();
  assert.equal(v.BeeUtils.storageGet('muted', true), false);
  assert.equal(v.BeeUtils.storageGet('volume', 50), 0);
  assert.equal(v.BeeUtils.storageGet('note', 'none'), '');
  assert.equal(v.BeeUtils.storageGet('missing'), undefined);
});

test('two pushes at once do not lose what the other one saves', async () => {
  const v = boot({ theme: 'dark' });
  await v.BeeUtils.storageInit();
  v.BeeUtils.storageSet('first', 1);
  const one = v.BeeUtils.storageFlush();
  v.BeeUtils.storageSet('second', 2);
  const two = v.BeeUtils.storageFlush();
  await Promise.all([one, two]);
  assert.deepEqual(v.disk.file, { theme: 'dark', first: 1, second: 2 });
});

test('a file that cannot be read just now is never taken for an empty one', async () => {
  const v = boot({ theme: 'dark', volume: 40, logins: ['kept'] });
  await v.BeeUtils.storageInit();
  v.BeeUtils.storageSet('theme', 'light');
  v.disk.refuseLoad.push(UNREADABLE);
  await v.clock.advance(400);
  assert.equal(v.count('settings_save'), 0, 'nothing is saved over a file that was not read');
  assert.deepEqual(v.disk.file, { theme: 'dark', volume: 40, logins: ['kept'] });
  // The change is not lost either: it is pushed again in a while.
  await v.clock.advance(4999);
  assert.equal(v.count('settings_save'), 0);
  await v.clock.advance(1);
  assert.deepEqual(v.disk.file, { theme: 'light', volume: 40, logins: ['kept'] });
});

test('an answer that holds no settings is no file read either: nothing is saved over it', async () => {
  const v = boot({ theme: 'dark', logins: ['kept'] });
  await v.BeeUtils.storageInit();
  v.BeeUtils.storageRemove('theme');
  v.disk.oddLoad.push(null, { ok: true }, { ok: true, settings: 'no file' });
  await v.clock.advance(400);
  await v.clock.advance(5000);
  await v.clock.advance(5000);
  assert.equal(v.count('settings_load'), 4, 'asked at the start and three times since');
  assert.equal(v.count('settings_save'), 0);
  assert.deepEqual(v.disk.file, { theme: 'dark', logins: ['kept'] });
  await v.clock.advance(5000);
  assert.deepEqual(v.disk.file, { logins: ['kept'] });
});

test('a save the core refuses is tried again, with what was changed since', async () => {
  const v = boot({ theme: 'dark' });
  await v.BeeUtils.storageInit();
  v.BeeUtils.storageSet('theme', 'light');
  v.disk.refuseSave.push(UNWRITABLE);
  await v.clock.advance(400);
  assert.deepEqual(v.disk.file, { theme: 'dark' });
  // A change made meanwhile goes with the next try, not ahead of it.
  v.BeeUtils.storageSet('volume', 55);
  await v.clock.advance(4999);
  assert.deepEqual(v.disk.file, { theme: 'dark' });
  await v.clock.advance(1);
  assert.deepEqual(v.disk.file, { theme: 'light', volume: 55 });
});

test('changes are pushed at once when the page goes out of sight or away', async () => {
  const v = boot({ theme: 'dark' });
  await v.BeeUtils.storageInit();
  v.BeeUtils.storageSet('theme', 'light');
  v.fire('visibilitychange');
  await flush();
  assert.deepEqual(v.disk.file, { theme: 'dark' }, 'a page still in sight waits for its turn');
  v.document.visibilityState = 'hidden';
  v.fire('visibilitychange');
  await flush();
  assert.deepEqual(v.disk.file, { theme: 'light' });
  v.BeeUtils.storageSet('theme', 'blue');
  v.fire('beforeunload');
  await flush();
  assert.deepEqual(v.disk.file, { theme: 'blue' });
  // With nothing changed since, the file is not even read.
  const asked = v.calls.length;
  v.fire('beforeunload');
  await flush();
  assert.equal(v.calls.length, asked);
});

test('at the start a file that cannot be read just now is asked for again', async () => {
  const v = boot({ theme: 'dark', logins: ['kept'] });
  v.disk.refuseLoad.push(UNREADABLE, UNREADABLE);
  let ready = false;
  const starting = v.BeeUtils.storageInit().then(() => { ready = true; });
  await v.clock.advance(249);
  assert.equal(v.count('settings_load'), 1);
  await v.clock.advance(1);
  assert.equal(v.count('settings_load'), 2);
  assert.equal(ready, false);
  await v.clock.advance(250);
  await starting;
  assert.equal(v.count('settings_load'), 3);
  assert.equal(v.BeeUtils.storageGet('theme', 'none'), 'dark', 'the settings are there once the file can be read');
  // And from then on the store is the file's: a change is saved over it.
  v.BeeUtils.storageSet('theme', 'light');
  await v.clock.advance(400);
  assert.deepEqual(v.disk.file, { theme: 'light', logins: ['kept'] });
  v.BeeUtils.storageReport();
  assert.deepEqual(v.shown(), [], 'a file read in the end is nothing to report');
});

test('a file that stays unreadable is left as it is: the store is memory-only for this run', async () => {
  const v = boot({ theme: 'dark', logins: ['kept'] });
  for (let i = 0; i < 8; i += 1) v.disk.refuseLoad.push(UNREADABLE);
  const starting = v.BeeUtils.storageInit();
  await v.clock.advance(1000);
  await starting;
  assert.equal(v.count('settings_load'), 5, 'asked five times, a quarter of a second apart');
  assert.equal(v.clock.waiting(), 0, 'and not again');
  assert.equal(v.BeeUtils.storageGet('theme', 'none'), 'none');
  // What is set is remembered while the viewer runs, and never written: the
  // file may hold everything, and nothing of it was read.
  v.BeeUtils.storageSet('theme', 'light');
  v.BeeUtils.storageRemove('logins');
  assert.equal(v.BeeUtils.storageGet('theme'), 'light');
  await v.clock.advance(60000);
  assert.equal(v.count('settings_save'), 0);
  assert.equal(v.count('settings_load'), 5);
  assert.deepEqual(v.disk.file, { theme: 'dark', logins: ['kept'] });
});

test('why nothing is remembered in this run is said once, in the words of the core', async () => {
  const v = boot({ theme: 'dark' });
  for (let i = 0; i < 4; i += 1) v.disk.refuseLoad.push(UNREADABLE);
  v.disk.refuseLoad.push(JSON.stringify({
    key: 'err.settingsReadFailed', text: 'Could not read settings: locked', args: { error: 'locked' }
  }));
  const starting = v.BeeUtils.storageInit();
  await v.clock.advance(1000);
  await starting;
  assert.deepEqual(v.shown(), [], 'not before the page can show it');
  v.BeeUtils.storageReport();
  assert.deepEqual(v.shown(), [['Could not read settings: locked', 'toast toast--error']],
    'the reason of the last try, as an error');
  v.BeeUtils.storageReport();
  assert.equal(v.shown().length, 1, 'and not a second time');
  // It stays long enough to be read.
  await v.clock.advance(11999);
  assert.equal(v.shown().length, 1);
  await v.clock.advance(1);
  assert.deepEqual(v.shown(), []);
});

test('with no backend at all the store is memory-only at once', async () => {
  let asked = 0;
  const v = boot({}, { invoke() { asked += 1; return Promise.reject(new Error('Minibee backend unavailable')); } });
  await v.BeeUtils.storageInit();
  assert.equal(asked, 1, 'a page without the app does not wait for a file');
  assert.equal(v.clock.waiting(), 0);
  v.BeeUtils.storageSet('theme', 'light');
  await v.clock.advance(60000);
  assert.equal(asked, 1);
  assert.equal(v.BeeUtils.storageGet('theme'), 'light');
  v.BeeUtils.storageReport();
  assert.deepEqual(v.shown(), [], 'and a page without the app has no file to speak of');
});

test('an answer that holds no settings is an empty store, not a failure', async () => {
  const v = boot({}, { invoke: (cmd) => Promise.resolve(cmd === 'settings_load' ? null : { ok: true }) });
  await v.BeeUtils.storageInit();
  assert.deepEqual(v.BeeUtils.storageKeys(), []);
  assert.equal(v.clock.waiting(), 0);
});
