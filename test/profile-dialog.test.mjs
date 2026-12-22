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
  const asked = [];
  const never = () => new Promise(() => {});
  const BeeProfile = loadBeeModule('js/ui/profile.ts', 'BeeProfile', {
    document,
    window: {},
    BeeUtils,
    BeeSlurl: {},
    BeeState: { get: () => ({ agent: { id: 'me' } }), on() {} },
    BeeTransport: { on() {}, getCachedName: () => '', getCachedNameInfo: () => null },
    BeeProfiles: {
      normId: (id) => String(id || '').toLowerCase(),
      isZero: (id) => !id || /^[0-]+$/.test(id),
      onChange() {},
      onlineStatus: () => 'unknown',
      getAvatarProfile: () => null,
      getGroupProfile: () => null,
      needsCapProfileFetch: () => true,
      ensureAvatarExtras() {},
      fetchAvatarProfile: (id) => { asked.push(['avatar', id]); return never(); },
      fetchGroupProfile: (id) => { asked.push(['group', id]); return never(); }
    }
  });
  BeeProfile.init();
  return { BeeProfile, dialog, asked, shown: () => shown };
}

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

test('a closed dialog opens again for the next profile', () => {
  const v = boot();
  v.BeeProfile.openGroup(GROUP);
  assert.equal(v.shown(), 1);
  v.dialog.open = false; // the user closed it
  v.BeeProfile.openAvatar(AVATAR_A);
  assert.equal(v.dialog.open, true);
  assert.equal(v.shown(), 2);
});
