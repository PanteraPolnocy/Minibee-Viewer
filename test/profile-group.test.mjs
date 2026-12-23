// Tests for the group profile in src/js/ui/profile.ts (BeeProfile): what is
// held of a group is shown at once and asked for again, the pane follows an
// answer that differs from what it shows, and the question before joining
// names the fee the group asks now. The module runs whole against a pane
// that counts how often it is built.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule, englishOnlyI18n } from './load-module.mjs';

const GROUP = 'cccccccc-3333-4333-8333-cccccccccccc';
const OTHER = 'dddddddd-4444-4444-8444-dddddddddddd';
const t = englishOnlyI18n().t;

function makeElement(id) {
  const node = {
    id, hidden: false, textContent: '', className: '', dataset: {}, children: [], html: '', built: 0, on: {},
    classList: { add() {}, remove() {}, toggle() {} },
    addEventListener(name, fn) { node.on[name] = fn; },
    appendChild(child) { node.children.push(child); },
    querySelectorAll: () => [],
    // The one thing the module looks for in a pane it built: the panel a
    // pane that is up already is recognised by.
    querySelector(selector) {
      return selector === '.profile-main-panel' && node.html.includes('profile-main-panel') ? makeElement('panel') : null;
    },
    get firstElementChild() { return node.html ? makeElement('child') : null; }
  };
  Object.defineProperty(node, 'innerHTML', {
    get() { return node.html; },
    set(value) { node.html = String(value); node.children = []; node.built += 1; }
  });
  return node;
}

function boot(options) {
  const member = !!(options && options.member);
  const elements = new Map();
  const el = (id) => {
    if (!elements.has(id)) elements.set(id, makeElement(id));
    return elements.get(id);
  };
  const dialog = Object.assign(el('profile-dialog'), { open: false, showModal() { dialog.open = true; } });
  const held = new Map();
  const asked = [];
  const answers = [];
  const listeners = [];
  const timers = [];
  const joins = [];
  const toasts = [];
  const question = { asked: null, answer: null };
  const BeeUtils = Object.assign({}, loadBeeModule('js/utils.ts', 'BeeUtils', {
    window: {}, document: { createElement: () => ({}) }, navigator: {}, localStorage: {}
  }), {
    showToast(text, kind) { toasts.push([kind, text]); },
    dismissDialog(node) { node.open = false; },
    confirm(what) { question.asked = what; return new Promise((resolve) => { question.answer = resolve; }); }
  });
  const BeeProfile = loadBeeModule('js/ui/profile.ts', 'BeeProfile', {
    document: { getElementById: el, createElement: () => makeElement('') },
    window: {},
    setTimeout: (fn, ms) => { timers.push({ fn, ms, live: true }); return timers.length; },
    clearTimeout: (id) => { if (id) timers[id - 1].live = false; },
    BeeUtils,
    BeeSlurl: { linkify: (raw, escape) => escape(raw), bindLinks() {} },
    BeeAvatarThumb: { mountIn() {} },
    BeeState: { get: () => ({ agent: { id: 'me' } }), on() {}, gridOnline: () => true },
    BeeTransport: {
      on() {}, getCachedName: () => '', getCachedNameInfo: () => null, queueNameResolve() {},
      joinGroup(id) { joins.push(id); return Promise.resolve({ success: true }); }
    },
    BeeProfiles: {
      normId: (id) => String(id || '').toLowerCase(),
      isZero: (id) => !id || /^[0-]+$/.test(id),
      onChange(fn) { listeners.push(fn); },
      getGroupProfile: (id) => held.get(id) || null,
      getGroupInsigniaId: () => '',
      getGroupTitles: () => (member ? { titles: [{ roleId: 'r1', title: 'Regular', selected: true }], complete: true } : null),
      hasGroupTitlesCache: () => member,
      isGroupTitlesFetchSettled: () => member,
      fetchGroupTitles: () => new Promise(() => {}),
      getGroupNoticeDetail: () => null,
      isAgentInGroup: () => member,
      isActiveGroup: () => false,
      fetchGroupProfile(id) {
        asked.push(id);
        return new Promise((resolve) => { answers.push(resolve); });
      }
    }
  });
  BeeProfile.init();
  const pane = el('profile-content');
  return {
    BeeProfile, pane, asked, answers, joins, toasts, question, held,
    loading: () => !el('profile-loading').hidden,
    // The grid's answer about a group: the cache takes it and tells the page.
    told(id, profile) {
      held.set(id, profile);
      listeners.forEach((fn) => fn({ kind: 'group', id }));
    },
    // Every timer that is still to run, run.
    later() {
      timers.filter((timer) => timer.live).forEach((timer) => { timer.live = false; timer.fn(); });
    },
    action(label) {
      return el('profile-actions').children.find((button) => button.textContent === label) || null;
    },
    labels: () => el('profile-actions').children.map((button) => button.textContent)
  };
}

function group(extra) {
  return Object.assign({
    groupId: GROUP, name: 'Sand Castles', charter: 'We build.', openEnrollment: true, membershipFee: 0,
    maturePublish: false, money: 0, rolesCount: 2, showInList: true, memberCount: 12
  }, extra || {});
}

const settled = () => new Promise((resolve) => setImmediate(resolve));

test('a group whose profile is held is shown at once, and asked about again', () => {
  const v = boot();
  v.held.set(GROUP, group());
  v.BeeProfile.openGroup(GROUP);
  assert.equal(v.pane.built, 1, 'what is held is on screen without a wait');
  assert.equal(v.loading(), false);
  assert.ok(v.pane.html.includes(t('groups.feeFree')));
  assert.deepEqual(v.asked, [GROUP], 'and the group is asked what it says now');

  // A group nothing is held of waits for its answer.
  const fresh = boot();
  fresh.BeeProfile.openGroup(GROUP);
  assert.equal(fresh.pane.built, 0);
  assert.equal(fresh.loading(), true);
  assert.deepEqual(fresh.asked, [GROUP]);
  fresh.told(GROUP, group());
  fresh.later();
  assert.equal(fresh.pane.built, 1);
  assert.equal(fresh.loading(), false);
});

test('the question before joining names the fee the group asks now', async () => {
  const v = boot();
  v.held.set(GROUP, group());
  v.BeeProfile.openGroup(GROUP);
  assert.deepEqual(v.labels(), [t('groups.join')]);

  // The group has put a fee on joining since it was last told.
  v.told(GROUP, group({ membershipFee: 250 }));
  v.later();
  assert.equal(v.pane.built, 2, 'the pane is built again for the answer that differs');
  assert.ok(v.pane.html.includes('L$ 250') && !v.pane.html.includes(t('groups.feeFree')));
  assert.deepEqual(v.labels(), [t('groups.joinWithFee', { fee: '250' })]);

  v.action(t('groups.joinWithFee', { fee: '250' })).on.click();
  assert.equal(v.question.asked.message, t('groups.joinMessageFee', { name: 'Sand Castles', fee: '250' }));
  v.question.answer(true);
  await settled();
  assert.deepEqual(v.joins, [GROUP]);
  assert.deepEqual(v.toasts, [['success', t('groups.joined', { name: 'Sand Castles' })]]);

  // A no to the question joins nothing.
  const no = boot();
  no.held.set(GROUP, group());
  no.BeeProfile.openGroup(GROUP);
  no.action(t('groups.join')).on.click();
  assert.equal(no.question.asked.message, t('groups.joinMessage', { name: 'Sand Castles' }));
  no.question.answer(false);
  await settled();
  assert.deepEqual(no.joins, []);

  // A group that takes in nobody who asks offers no joining.
  const closed = boot();
  closed.held.set(GROUP, group({ openEnrollment: false, membershipFee: 250 }));
  closed.BeeProfile.openGroup(GROUP);
  assert.deepEqual(closed.labels(), []);
});

test('the pane is built again for whatever it prints, and left alone by an answer that changes nothing', () => {
  const changes = [
    { openEnrollment: false }, { membershipFee: 10 }, { maturePublish: true }, { money: 500 },
    { rolesCount: 3 }, { showInList: false }, { name: 'Sand Forts' }, { charter: 'We dig.' }
  ];
  for (const change of changes) {
    const v = boot();
    v.held.set(GROUP, group());
    v.BeeProfile.openGroup(GROUP);
    v.told(GROUP, group());
    v.later();
    assert.equal(v.pane.built, 1, 'the same answer again builds nothing');
    v.told(GROUP, group(change));
    v.later();
    assert.equal(v.pane.built, 2, JSON.stringify(change));
  }
});

test('a member\'s pane follows an answer that differs as well', () => {
  const v = boot({ member: true });
  v.held.set(GROUP, group());
  v.BeeProfile.openGroup(GROUP);
  assert.equal(v.pane.built, 1);
  assert.equal(v.action(t('groups.join')), null, 'a member is not offered to join');
  v.told(GROUP, group({ charter: 'We dig.', membershipFee: 40 }));
  v.later();
  assert.equal(v.pane.built, 2);
  assert.ok(v.pane.html.includes('We dig.') && v.pane.html.includes('L$ 40'));
});

test('a group that does not answer, with nothing held of it, says it could not be loaded', async () => {
  const v = boot();
  v.BeeProfile.openGroup(GROUP);
  assert.equal(v.loading(), true);
  v.answers[0](null);
  await settled();
  assert.equal(v.loading(), false);
  assert.ok(v.pane.html.includes(t('groups.loadFailed')));

  // The wait that ran out with a profile held leaves that profile up.
  const kept = boot();
  kept.held.set(GROUP, group());
  kept.BeeProfile.openGroup(GROUP);
  kept.answers[0](kept.held.get(GROUP));
  await settled();
  assert.equal(kept.pane.built, 1);
  assert.ok(!kept.pane.html.includes(t('groups.loadFailed')));
});

test('an answer about a group opened before does not take the pane of the one open now', async () => {
  const v = boot();
  v.held.set(OTHER, group({ groupId: OTHER, name: 'Tide Pools' }));
  v.BeeProfile.openGroup(GROUP);
  v.BeeProfile.openGroup(OTHER);
  assert.equal(v.pane.built, 1);
  // The first group answers at last, or never does.
  v.answers[0](group());
  await settled();
  assert.equal(v.pane.built, 1);
  assert.ok(v.pane.html.includes(OTHER) && !v.pane.html.includes(GROUP));

  const silent = boot();
  silent.held.set(OTHER, group({ groupId: OTHER, name: 'Tide Pools' }));
  silent.BeeProfile.openGroup(GROUP);
  silent.BeeProfile.openGroup(OTHER);
  silent.answers[0](null);
  await settled();
  assert.ok(!silent.pane.html.includes(t('groups.loadFailed')));
});
