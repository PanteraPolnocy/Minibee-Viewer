// What a profile's About text shows while the fuller half of the profile is
// on its way. A resident's profile comes in two halves: a short one over the
// circuit, whose text is cut off in the middle, and the whole one from the
// AgentProfile cap, which is the slower of the two. The cache
// (src/js/core/sl-profiles.ts) knows when the cap has been asked and not yet
// answered; the dialog (src/js/ui/profile.ts) says "Fetching..." while the
// view on screen waits for it, and never takes a text it has shown off the
// screen again. Both modules are the real ones here; the core is a stand-in
// that answers when the test says so.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule, englishOnlyI18n } from './load-module.mjs';

const ALDER = 'aaaaaaaa-1111-4111-8111-aaaaaaaaaaaa';
const BIRCH = 'bbbbbbbb-2222-4222-8222-bbbbbbbbbbbb';
const t = englishOnlyI18n().t;
const FETCHING = t('profile.fetching');
const NO_TEXT = t('profile.noText');
const BeeSlurl = loadBeeModule('js/core/sl-slurl.ts', 'BeeSlurl', { window: {}, document: {} });

const settled = () => new Promise((resolve) => setImmediate(resolve));
const short = (id, about) => ({ avatarId: id, about, source: 'udp' });
const whole = (id, about) => ({ avatarId: id, about, source: 'cap' });

function makeElement(id) {
  return {
    id, hidden: false, textContent: '', innerHTML: '', className: '', dataset: {},
    classList: { add() {}, remove() {}, toggle() {} },
    addEventListener() {}, appendChild() {}, querySelector: () => null, querySelectorAll: () => []
  };
}

function boot(options = {}) {
  const BeeUtils = loadBeeModule('js/utils.ts', 'BeeUtils', {
    window: {}, document: { createElement: () => ({}) }, navigator: {}, localStorage: {}
  });
  // The core: what it was asked, the cap requests still to answer, and the
  // events it sends the page.
  const handlers = {};
  const invoked = [];
  const capAnswers = [];
  const timers = [];
  const resets = [];
  const setTimeout = (fn, ms) => { timers.push({ fn, ms, live: true }); return timers.length; };
  const BeeState = {
    get: () => ({ agent: { id: 'me' } }),
    gridOnline: () => options.online !== false,
    on(name, fn) { if (name === 'reset') resets.push(fn); }
  };
  const BeeProfiles = loadBeeModule('js/core/sl-profiles.ts', 'BeeProfiles', {
    window: {}, document: undefined, BeeUtils, BeeState, setTimeout,
    BeeBridge: {
      listen(name, fn) { handlers[name] = fn; },
      invoke(cmd, args) {
        invoked.push([cmd, args && args.avatarId]);
        if (cmd !== 'sl_fetch_agent_profile') return Promise.resolve({ ok: true });
        return new Promise((resolve, reject) => { capAnswers.push({ resolve, reject }); });
      }
    }
  });
  const elements = new Map();
  const dialog = Object.assign(makeElement('profile-dialog'), { open: false, showModal() { this.open = true; } });
  elements.set('profile-dialog', dialog);
  const document = {
    activeElement: null,
    getElementById(id) {
      if (!elements.has(id)) elements.set(id, makeElement(id));
      return elements.get(id);
    },
    createElement: () => makeElement('')
  };
  const BeeProfile = loadBeeModule('js/ui/profile.ts', 'BeeProfile', {
    document, window: {}, setTimeout, clearTimeout() {},
    BeeUtils, BeeSlurl, BeeState, BeeProfiles,
    BeeTransport: { on() {}, getCachedName: () => '', getCachedNameInfo: () => null },
    BeeAvatarThumb: { mountIn() {} }
  });
  BeeProfile.init();
  const pane = () => elements.get('profile-content').innerHTML;
  return {
    BeeProfile, BeeProfiles, invoked, capAnswers, timers,
    // What the About block of the pane says.
    about() {
      const found = /<div class="profile-scroll profile-about[^"]*"[^>]*>([\s\S]*?)<\/div>/.exec(pane());
      assert.ok(found, 'the pane has an About block');
      return found[1];
    },
    capsAsked: () => invoked.filter(([cmd]) => cmd === 'sl_fetch_agent_profile').map(([, id]) => id),
    tell(name, payload) { handlers['minibee-viewer://' + name](payload); },
    // The core's answer to the oldest cap request still out.
    async capAnswered(ok) {
      const next = capAnswers.shift();
      if (ok === false) next.reject(new Error('no cap')); else next.resolve({ ok: true });
      await settled();
    },
    // Every timer of that length still to run, run now.
    runOut(ms) {
      timers.filter((timer) => timer.live && timer.ms === ms).forEach((timer) => { timer.live = false; timer.fn(); });
    },
    reset() { resets.forEach((fn) => fn()); }
  };
}

test('the About text says it is being fetched until the cap has answered, and then is the whole text', async () => {
  const v = boot();
  v.BeeProfile.openAvatar(ALDER);
  assert.deepEqual(v.capsAsked(), [ALDER]);
  assert.equal(v.about(), FETCHING);

  // The short half arrives first, as it usually does: its text is cut off,
  // and is not put up for the moment it would stand.
  v.tell('avatar-profile', short(ALDER, 'Hello, I am Ald'));
  await settled();
  assert.equal(v.about(), FETCHING);

  // The whole one: shown as soon as it is in, before the request is closed.
  v.tell('avatar-profile', whole(ALDER, 'Hello, I am Alder.'));
  assert.equal(v.about(), 'Hello, I am Alder.');
  await v.capAnswered();
  assert.equal(v.about(), 'Hello, I am Alder.');
});

test('a cap that answers with nothing leaves the short text standing', async () => {
  for (const ok of [true, false]) {
    const v = boot();
    v.BeeProfile.openAvatar(ALDER);
    v.tell('avatar-profile', short(ALDER, 'Hello, I am Ald'));
    await settled();
    assert.equal(v.about(), FETCHING);
    await v.capAnswered(ok);
    assert.equal(v.about(), 'Hello, I am Ald', ok ? 'an answer without a profile in it' : 'a request that failed');
  }
});

test('a grid without the cap says the text is being fetched until the short profile is in', async () => {
  const v = boot();
  v.BeeProfile.openAvatar(ALDER);
  // No such cap: the core says so at once, before the circuit has answered.
  await v.capAnswered(false);
  assert.equal(v.about(), FETCHING, 'not "no text" before anything is known');
  // What the resident likes is not yet who they are.
  v.tell('avatar-interests', { avatarId: ALDER, wantToMask: 0, skillsMask: 0 });
  assert.equal(v.about(), FETCHING);
  v.tell('avatar-profile', short(ALDER, 'Hello, I am Alder.'));
  assert.equal(v.about(), 'Hello, I am Alder.');
});

test('a cap that keeps the page waiting does not hold the short text back for long', async () => {
  const v = boot();
  v.BeeProfile.openAvatar(ALDER);
  v.tell('avatar-profile', short(ALDER, 'Hello, I am Ald'));
  await settled();
  assert.equal(v.about(), FETCHING);
  v.runOut(4999);
  assert.equal(v.about(), FETCHING);
  v.runOut(5000);
  assert.equal(v.about(), 'Hello, I am Ald');
  // Its answer, when it comes after all, is taken like any other.
  v.tell('avatar-profile', whole(ALDER, 'Hello, I am Alder.'));
  await v.capAnswered();
  assert.equal(v.about(), 'Hello, I am Alder.');
});

test('a resident nobody answers about is said to have no text only when the wait is over', async () => {
  const v = boot();
  v.BeeProfile.openAvatar(ALDER);
  await v.capAnswered(false);
  assert.equal(v.about(), FETCHING);
  v.runOut(5000);
  assert.equal(v.about(), NO_TEXT);
});

test('a resident with no text is said to have none only once that is known', async () => {
  const v = boot();
  v.BeeProfile.openAvatar(ALDER);
  v.tell('avatar-profile', short(ALDER, ''));
  await settled();
  assert.equal(v.about(), FETCHING, 'not "no text" while the whole profile is still to come');
  v.tell('avatar-profile', { avatarId: ALDER, source: 'cap' });
  assert.equal(v.about(), NO_TEXT);
  await v.capAnswered();
  assert.equal(v.about(), NO_TEXT);
});

test('a text that has been shown is not taken off the screen by a later request', async () => {
  const v = boot();
  v.BeeProfile.openAvatar(ALDER);
  v.tell('avatar-profile', short(ALDER, 'Hello, I am Ald'));
  await settled();
  await v.capAnswered(false);
  assert.equal(v.about(), 'Hello, I am Ald');
  // The dialog asks once more, two seconds on.
  v.runOut(2000);
  assert.deepEqual(v.capsAsked(), [ALDER, ALDER]);
  assert.equal(v.about(), 'Hello, I am Ald', 'the text stays where it is being read');
  v.tell('avatar-profile', short(ALDER, 'Hello, I am Ald'));
  await settled();
  assert.equal(v.about(), 'Hello, I am Ald');
  // This time the cap answers: the whole text takes the place of the short one.
  v.tell('avatar-profile', whole(ALDER, 'Hello, I am Alder.'));
  assert.equal(v.about(), 'Hello, I am Alder.');
  await v.capAnswered();
  assert.equal(v.about(), 'Hello, I am Alder.');
});

test('while a second request is out, the failure of the first settles nothing', async () => {
  const v = boot();
  v.BeeProfile.openAvatar(ALDER);
  v.tell('avatar-profile', short(ALDER, 'Hello, I am Ald'));
  await settled();
  v.runOut(2000);
  assert.equal(v.capAnswers.length, 2, 'asked again while the first is still out');
  await v.capAnswered(false);
  assert.equal(v.about(), FETCHING, 'one is still out');
  await v.capAnswered(false);
  assert.equal(v.about(), 'Hello, I am Ald');
});

test('a short profile kept from a list is not put up in place of the whole one on its way', async () => {
  const v = boot();
  v.tell('avatar-profile', short(ALDER, 'Hello, I am Ald'));
  v.BeeProfile.openAvatar(ALDER);
  assert.equal(v.about(), FETCHING);
  v.tell('avatar-profile', whole(ALDER, 'Hello, I am Alder.'));
  assert.equal(v.about(), 'Hello, I am Alder.');

  // The same on a grid without the cap: the kept text is all there is, and
  // is up as soon as the core has said so.
  const bare = boot();
  bare.tell('avatar-profile', short(ALDER, 'Hello, I am Alder.'));
  bare.BeeProfile.openAvatar(ALDER);
  assert.equal(bare.about(), FETCHING);
  await bare.capAnswered(false);
  assert.equal(bare.about(), 'Hello, I am Alder.');
});

test('a profile already had whole is shown at once and is not asked for again', () => {
  const v = boot();
  v.tell('avatar-profile', whole(ALDER, 'Hello, I am Alder.'));
  v.BeeProfile.openAvatar(ALDER);
  assert.equal(v.about(), 'Hello, I am Alder.');
  assert.deepEqual(v.capsAsked(), []);
  // Asked for again on purpose, it stays up while the answer is on its way.
  v.BeeProfile.openAvatar(ALDER, { force: true });
  assert.deepEqual(v.capsAsked(), [ALDER]);
  assert.equal(v.about(), 'Hello, I am Alder.');
});

test('the wait is the view\'s own: the resident opened next is not cut short by it', async () => {
  const v = boot();
  v.BeeProfile.openAvatar(ALDER);
  const alders = v.timers.filter((timer) => timer.ms === 5000);
  assert.equal(alders.length, 1);
  v.BeeProfile.openAvatar(BIRCH);
  v.tell('avatar-profile', short(BIRCH, 'Birch he'));
  await settled();
  assert.equal(v.about(), FETCHING);
  // Alder's five seconds run out while Birch is on screen: Birch's wait
  // goes on, also when the pane is next drawn.
  alders[0].live = false;
  alders[0].fn();
  assert.equal(v.about(), FETCHING);
  v.tell('avatar-interests', { avatarId: BIRCH, wantToMask: 0, skillsMask: 0 });
  assert.equal(v.about(), FETCHING);
  // Nor do Alder's late answers paint over Birch.
  v.tell('avatar-profile', whole(ALDER, 'Hello, I am Alder.'));
  await v.capAnswered();
  assert.equal(v.about(), FETCHING);
  v.tell('avatar-profile', whole(BIRCH, 'Birch here.'));
  assert.equal(v.about(), 'Birch here.');
});

test('with no grid to ask, nothing is waited for', () => {
  const v = boot({ online: false });
  v.BeeProfile.openAvatar(ALDER);
  assert.equal(v.about(), NO_TEXT);
  const kept = boot({ online: false });
  kept.tell('avatar-profile', short(ALDER, 'Hello, I am Ald'));
  kept.BeeProfile.openAvatar(ALDER);
  assert.equal(kept.about(), 'Hello, I am Ald');
});

test('two requests for the same resident are both waited for', async () => {
  const v = boot();
  v.BeeProfiles.fetchAvatarProfile(ALDER);
  v.BeeProfiles.fetchAvatarProfile(ALDER);
  assert.equal(v.capAnswers.length, 2);
  assert.equal(v.BeeProfiles.isCapFetchActive(ALDER), true);
  assert.equal(v.BeeProfiles.isCapFetchActive(ALDER.toUpperCase()), true, 'however the id is spelt');
  assert.equal(v.BeeProfiles.isCapFetchActive(BIRCH), false, 'and nobody else\'s');
  await v.capAnswered();
  assert.equal(v.BeeProfiles.isCapFetchActive(ALDER), true, 'one is still out');
  await v.capAnswered(false);
  assert.equal(v.BeeProfiles.isCapFetchActive(ALDER), false);
});

test('the page is told once, when the last request for a resident is over', async () => {
  const v = boot();
  const told = [];
  v.BeeProfiles.onChange((change) => told.push(change.kind + ' ' + change.id));
  v.BeeProfiles.fetchAvatarProfile(ALDER);
  v.BeeProfiles.fetchAvatarProfile(ALDER);
  assert.deepEqual(told, []);
  await v.capAnswered();
  assert.deepEqual(told, []);
  await v.capAnswered(false);
  assert.deepEqual(told, ['avatar-fetched ' + ALDER]);
  // Nothing is asked about nobody.
  v.BeeProfiles.fetchAvatarProfile('00000000-0000-0000-0000-000000000000');
  v.BeeProfiles.fetchAvatarProfile('');
  assert.equal(v.capAnswers.length, 0);
  assert.equal(told.length, 1);
});

test('what was asked for one account is not waited for under the next', async () => {
  const v = boot();
  v.BeeProfiles.fetchAvatarProfile(ALDER);
  v.reset();
  assert.equal(v.BeeProfiles.isCapFetchActive(ALDER), false);
  // The next account asks about the same resident; the old answer, late,
  // does not close the new request.
  v.BeeProfiles.fetchAvatarProfile(ALDER);
  assert.equal(v.BeeProfiles.isCapFetchActive(ALDER), true);
  await v.capAnswered();
  assert.equal(v.BeeProfiles.isCapFetchActive(ALDER), true);
  await v.capAnswered();
  assert.equal(v.BeeProfiles.isCapFetchActive(ALDER), false);
});
