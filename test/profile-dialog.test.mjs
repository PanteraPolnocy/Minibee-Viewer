// Tests for opening a profile from inside a profile, in src/js/ui/profile.ts
// (BeeProfile): the dialog is up already, and a WebView older than the
// middle of 2023 throws when an open dialog is asked to open again. The
// module runs its real open paths against a dialog that behaves that way;
// the pane itself is left out (no element to paint into), so only what
// happens around the dialog is exercised.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

const AVATAR_A = 'aaaaaaaa-1111-4111-8111-aaaaaaaaaaaa';
const AVATAR_B = 'bbbbbbbb-2222-4222-8222-bbbbbbbbbbbb';
const GROUP = 'cccccccc-3333-4333-8333-cccccccccccc';

function makeElement(id) {
  return {
    id, hidden: false, textContent: '', innerHTML: '', className: '', dataset: {},
    classList: { add() {}, remove() {}, toggle() {} },
    addEventListener() {}, querySelector: () => null, querySelectorAll: () => []
  };
}

function boot() {
  const elements = new Map();
  let shown = 0;
  const dialog = Object.assign(makeElement('profile-dialog'), {
    open: false,
    showModal() {
      if (this.open) {
        const err = new Error("Failed to execute 'showModal' on 'HTMLDialogElement': The element already has an 'open' attribute");
        err.name = 'InvalidStateError';
        throw err;
      }
      this.open = true;
      shown += 1;
    }
  });
  elements.set('profile-dialog', dialog);
  const document = {
    // No pane: the open paths stop short of painting one.
    getElementById(id) {
      if (id === 'profile-content') return null;
      if (!elements.has(id)) elements.set(id, makeElement(id));
      return elements.get(id);
    },
    createElement: () => makeElement('')
  };
  const BeeUtils = loadBeeModule('js/utils.ts', 'BeeUtils', {
    window: {}, document: { createElement: () => ({}) }, navigator: {}, localStorage: {}
  });
  // What was asked of the grid, each with its answer still to give; what is
  // held of a resident already; and the timers the page has set.
  const asked = [];
  const answers = [];
  const held = new Map();
  const timers = [];
  const ask = (kind, id) => {
    asked.push([kind, id]);
    return new Promise((resolve) => { answers.push(resolve); });
  };
  const BeeProfile = loadBeeModule('js/ui/profile.ts', 'BeeProfile', {
    document,
    window: {},
    setTimeout: (fn) => { timers.push(fn); return timers.length; },
    clearTimeout() {},
    BeeUtils,
    BeeSlurl: {},
    BeeState: { get: () => ({ agent: { id: 'me' } }), gridOnline: () => true, on() {} },
    BeeTransport: { on() {}, getCachedName: () => '', getCachedNameInfo: () => null },
    BeeProfiles: {
      normId: (id) => String(id || '').toLowerCase(),
      isZero: (id) => !id || /^[0-]+$/.test(id),
      onChange() {},
      onlineStatus: () => 'unknown',
      getAvatarProfile: (id) => held.get(id) || null,
      getGroupProfile: () => null,
      needsCapProfileFetch: () => true,
      hasAgentProfileCap: () => true,
      isCapFetchActive: () => false,
      ensureAvatarExtras() {},
      fetchAvatarProfile: (id) => ask('avatar', id),
      fetchGroupProfile: (id) => ask('group', id)
    }
  });
  BeeProfile.init();
  return {
    BeeProfile, dialog, asked, answers, held, shown: () => shown,
    title: () => elements.get('profile-title').textContent,
    // Every timer set so far runs out.
    later() { timers.splice(0).forEach((fn) => fn()); }
  };
}

const settled = () => new Promise((resolve) => setImmediate(resolve));

test('a profile opened from inside a profile is fetched, and the dialog opens once', () => {
  const v = boot();
  v.BeeProfile.openAvatar(AVATAR_A);
  assert.equal(v.dialog.open, true);
  assert.equal(v.dialog.dataset.agentId, AVATAR_A);

  // A group from that resident's list, then a resident from the group.
  assert.doesNotThrow(() => v.BeeProfile.openGroup(GROUP));
  assert.equal(v.dialog.dataset.groupId, GROUP);
  assert.equal(v.dialog.dataset.agentId, undefined);
  assert.doesNotThrow(() => v.BeeProfile.openAvatar(AVATAR_B));
  assert.equal(v.dialog.dataset.agentId, AVATAR_B);

  assert.deepEqual(v.asked, [['avatar', AVATAR_A], ['group', GROUP], ['avatar', AVATAR_B]], 'each one was asked for');
  assert.equal(v.shown(), 1);
});

test('a late answer about a resident looked at before does not take the dialog of the one on screen', async () => {
  const alder = { avatarId: AVATAR_A, name: 'Alder Resident' };
  const v = boot();
  v.held.set(AVATAR_B, { avatarId: AVATAR_B, name: 'Birch Resident' });
  v.BeeProfile.openAvatar(AVATAR_A);
  v.answers[0](alder);
  await settled();
  assert.equal(v.title(), 'Alder Resident');
  // The first answer left more to ask, and a little later the page asks again.
  v.later();
  assert.deepEqual(v.asked, [['avatar', AVATAR_A], ['avatar', AVATAR_A]]);

  // Before that second answer is back, another resident is opened.
  v.BeeProfile.openAvatar(AVATAR_B);
  assert.equal(v.title(), 'Birch Resident');
  v.answers[1](alder);
  await settled();
  assert.equal(v.title(), 'Birch Resident');

  // An answer about the resident on screen is taken, however its id is spelt.
  v.answers[2]({ avatarId: AVATAR_B.toUpperCase(), name: 'Birch the Second' });
  await settled();
  assert.equal(v.title(), 'Birch the Second');
});

test('a closed dialog opens again for the next profile', () => {
  const v = boot();
  v.BeeProfile.openGroup(GROUP);
  assert.equal(v.shown(), 1);
  v.dialog.open = false; // the user closed it
  v.BeeProfile.openAvatar(AVATAR_A);
  assert.equal(v.dialog.open, true);
  assert.equal(v.shown(), 2);
});
