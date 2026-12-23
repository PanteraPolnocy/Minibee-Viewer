// Tests for the cards of src/js/ui/chat.ts (BeeChat) that ask for an answer:
// a script's dialog, a script's request for permissions, an offer. A card
// counts as answered once the core has taken the answer, and until then a
// second press must not send a second one. The module is the real one; its
// cards are painted into stand-in nodes that find their buttons in the
// markup the module wrote.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule, englishOnlyI18n } from './load-module.mjs';

const settled = () => new Promise((resolve) => setImmediate(resolve));
const i18n = englishOnlyI18n();
const t = i18n.t;

function makeButton(dataset) {
  const node = {
    dataset: dataset || {}, disabled: false, hidden: false, textContent: '', value: '', tagName: 'BUTTON',
    classList: { add() {} },
    addEventListener(name, fn) { node['on' + name] = fn; },
    press() { if (!node.disabled && node.onclick) node.onclick({ preventDefault() {}, stopPropagation() {} }); }
  };
  return node;
}

// A card: whatever the module asks it for is looked up in the markup the
// module gave it, so a button that was not painted is not there to press.
function makeCard() {
  const found = new Map();
  const card = {
    className: '', dataset: {}, innerHTML: '', classes: [],
    classList: { add(name) { card.classes.push(name); } },
    querySelector(selector) {
      const name = selector.replace(/^\./, '');
      if (!card.innerHTML.includes(name)) return null;
      if (!found.has(selector)) found.set(selector, makeButton());
      return found.get(selector);
    },
    querySelectorAll(selector) {
      if (selector === '[data-dialog-button]') {
        if (!found.has(selector)) {
          const buttons = [];
          const pattern = /data-dialog-index="(\d+)" data-dialog-label="([^"]*)"/g;
          for (let hit = pattern.exec(card.innerHTML); hit; hit = pattern.exec(card.innerHTML)) {
            buttons.push(makeButton({ dialogIndex: hit[1], dialogLabel: hit[2] }));
          }
          found.set(selector, buttons);
        }
        return found.get(selector);
      }
      // Everything a finished card switches off: the nodes handed out so far.
      if (selector.includes('button')) return Array.from(found.values()).flat();
      return [];
    }
  };
  return card;
}

function boot() {
  const sent = [];
  const waiting = [];
  const patches = [];
  const toasts = [];
  const question = { asked: null, answer: null };
  // Each call to the core is noted and stays open until the test answers it;
  // one named in `broken` fails on the spot, once.
  const broken = new Set();
  const call = (name) => (...args) => {
    sent.push([name, ...args]);
    if (broken.delete(name)) throw new Error('no core to call');
    return new Promise((resolve, reject) => { waiting.push({ resolve, reject }); });
  };
  const BeeUtils = Object.assign({}, loadBeeModule('js/utils.ts', 'BeeUtils', {
    window: {}, document: { createElement: () => ({}) }, navigator: {}, localStorage: {}
  }), {
    showToast(text, kind) { toasts.push([kind, text]); },
    confirm(what) { question.asked = what; return new Promise((resolve) => { question.answer = resolve; }); }
  });
  const BeeChat = loadBeeModule('js/ui/chat.ts', 'BeeChat', {
    document: { createElement: () => makeCard(), getElementById: () => null },
    BeeI18n: i18n,
    BeeUtils,
    BeeSlurl: {},
    BeeState: { on() {}, get: () => ({}), patchMessage(id, partial) { patches.push([id, partial]); } },
    BeeTransport: {
      on() {},
      replyScriptDialog: call('replyScriptDialog'),
      replyScriptPermission: call('replyScriptPermission'),
      acceptFriendship: call('acceptFriendship'),
      declineFriendship: call('declineFriendship')
    },
    BeeBridge: { invoke: call('invoke') }
  });
  return { BeeChat, sent, waiting, patches, toasts, question, broken };
}

const DIALOG = {
  id: 'd1', kind: 'script-dialog', timestamp: 0,
  dialog: { objectId: 'obj', objectName: 'Vendor', message: 'Buy?', buttons: ['Yes', 'No'], chatChannel: -77 }
};
const fresh = (msg) => JSON.parse(JSON.stringify(msg));

test('a button of a script dialog pressed twice answers once', async () => {
  const v = boot();
  const card = v.BeeChat.renderMessage(fresh(DIALOG));
  const [yes, no] = card.querySelectorAll('[data-dialog-button]');
  yes.press();
  yes.press();
  no.press();
  card.querySelector('.script-dialog__ignore').press();
  assert.deepEqual(v.sent, [['replyScriptDialog', 'obj', 0, 'Yes', -77]]);
  assert.deepEqual(v.patches, [], 'not answered until the core has taken it');

  v.waiting[0].resolve({ sent: true });
  await settled();
  assert.deepEqual(v.patches, [['d1', { dialog: { resolved: true, response: 'Yes' } }]]);
  assert.equal(yes.disabled, true);
  assert.equal(no.disabled, true);
  assert.equal(card.querySelector('.script-dialog__response').textContent, t('chat.youChose', { choice: 'Yes' }));
});

test('an answer the core did not take leaves the card to be answered again', async () => {
  for (const fail of [(call) => call.resolve({ sent: false }), (call) => call.resolve(null), (call) => call.reject(new Error('gone'))]) {
    const v = boot();
    const card = v.BeeChat.renderMessage(fresh(DIALOG));
    const [yes, no] = card.querySelectorAll('[data-dialog-button]');
    yes.press();
    fail(v.waiting[0]);
    await settled();
    assert.deepEqual(v.toasts, [['warning', t('chat.dialogReplyFailed')]]);
    assert.deepEqual(v.patches, []);
    assert.equal(yes.disabled, false);

    no.press();
    assert.deepEqual(v.sent[1], ['replyScriptDialog', 'obj', 1, 'No', -77], 'the next press is a new answer');
    v.waiting[1].resolve({ sent: true });
    await settled();
    assert.deepEqual(v.patches, [['d1', { dialog: { resolved: true, response: 'No' } }]]);
  }
});

test('a press that could not even be handed to the core does not close the card for good', async () => {
  const v = boot();
  v.broken.add('replyScriptPermission');
  const card = v.BeeChat.renderMessage({
    id: 'p9', kind: 'script-permission', timestamp: 0,
    permission: { taskId: 'task', itemId: 'item', questions: 48, objectName: 'Dance ball', lines: [] }
  });
  const allow = card.querySelector('.script-permission__allow');
  assert.doesNotThrow(() => allow.press());
  await settled();
  allow.press();
  assert.equal(v.sent.length, 2, 'the second press is taken');
  v.waiting[0].resolve({ sent: true });
  await settled();
  assert.deepEqual(v.patches, [['p9', { permission: { resolved: true, response: 'allowed' } }]]);
});

test('one card waiting for the core does not hold up another', async () => {
  const v = boot();
  const first = v.BeeChat.renderMessage(fresh(DIALOG));
  const second = v.BeeChat.renderMessage(Object.assign(fresh(DIALOG), { id: 'd2' }));
  first.querySelectorAll('[data-dialog-button]')[0].press();
  second.querySelectorAll('[data-dialog-button]')[1].press();
  assert.deepEqual(v.sent.map((call) => call[3]), ['Yes', 'No']);
});

test('a dialog set aside is closed at once, with nothing sent', () => {
  const v = boot();
  const card = v.BeeChat.renderMessage(fresh(DIALOG));
  const ignore = card.querySelector('.script-dialog__ignore');
  ignore.press();
  assert.deepEqual(v.sent, []);
  assert.deepEqual(v.patches, [['d1', { dialog: { resolved: true, response: 'ignored' } }]]);
  assert.equal(ignore.disabled, true);
});

test('a permission asked for is granted or refused once', async () => {
  const v = boot();
  const card = v.BeeChat.renderMessage({
    id: 'p1', kind: 'script-permission', timestamp: 0,
    permission: { taskId: 'task', itemId: 'item', questions: 48, objectName: 'Dance ball', lines: [] }
  });
  const allow = card.querySelector('.script-permission__allow');
  const deny = card.querySelector('.script-permission__deny');
  allow.press();
  allow.press();
  deny.press();
  assert.deepEqual(v.sent, [['replyScriptPermission', 'task', 'item', 48]]);
  v.waiting[0].resolve({ sent: true });
  await settled();
  assert.deepEqual(v.patches, [['p1', { permission: { resolved: true, response: 'allowed' } }]]);
  assert.equal(deny.disabled, true);
});

test('an offer accepted twice, or accepted and then declined, is answered once', async () => {
  const offer = {
    id: 'o1', kind: 'interactive-prompt', timestamp: 0,
    prompt: { type: 'friendship-offer', transactionId: 'tx', fromId: 'ann', fromName: 'Ann Resident', message: 'Friends?' }
  };
  const v = boot();
  const card = v.BeeChat.renderMessage(fresh(offer));
  const accept = card.querySelector('.interactive-prompt__accept');
  const decline = card.querySelector('.interactive-prompt__decline');
  accept.press();
  accept.press();
  decline.press();
  assert.deepEqual(v.sent, [['acceptFriendship', 'tx', 'ann', 'Ann Resident']]);
  v.waiting[0].resolve({ sent: true });
  await settled();
  assert.deepEqual(v.patches, [['o1', { prompt: { resolved: true, response: 'accepted' } }]]);
});

test('an invitation that costs to accept asks once, and a no leaves it open', async () => {
  const invite = {
    id: 'g1', kind: 'interactive-prompt', timestamp: 0,
    prompt: {
      type: 'group-invitation', transactionId: 'aaaaaaaa-0000-0000-0000-000000000009', groupId: 'grp',
      groupName: 'Sand Castles', fee: 250, fromName: 'Ann Resident', message: 'Join us'
    }
  };
  const v = boot();
  const card = v.BeeChat.renderMessage(fresh(invite));
  const accept = card.querySelector('.interactive-prompt__accept');
  accept.press();
  const first = v.question.answer;
  accept.press();
  assert.equal(v.question.answer, first, 'the question is not put a second time over the first');
  assert.equal(v.question.asked.message, t('chat.joinCost', { name: 'Sand Castles', fee: '250' }));
  first(false);
  await settled();
  assert.deepEqual(v.sent, []);
  assert.deepEqual(v.patches, []);

  // Asked again, and answered with a yes this time.
  accept.press();
  assert.notEqual(v.question.answer, first);
  v.question.answer(true);
  await settled();
  assert.deepEqual(v.sent, [['invoke', 'sl_group_invitation_respond', {
    groupId: 'grp', transactionId: 'aaaaaaaa-0000-0000-0000-000000000009', accept: true
  }]]);
  v.waiting[0].resolve({ ok: true });
  await settled();
  assert.deepEqual(v.patches, [['g1', { prompt: { resolved: true, response: 'joined' } }]]);
});

// --- the owner of an object that asks to open a page -----------------------

const ANN = 'aaaaaaaa-0000-0000-0000-00000000000a';
const GUILD = 'cccccccc-0000-0000-0000-00000000000c';

// The real state under the real cards, names held where the adapter keeps
// them, and the module's own listeners bound.
function bootWithNames() {
  const BeeState = loadBeeModule('js/state.ts', 'BeeState', {
    BeeUtils: { storageGet: (_key, fallback) => fallback, storageSet: () => {}, xorSessionId: () => '' },
    console: { error: () => {} }
  });
  const residents = new Map();
  const groups = new Map();
  const handlers = {};
  const updated = [];
  BeeState.on('event-updated', (msg) => updated.push(msg.id));
  const field = { addEventListener() {} };
  const BeeChat = loadBeeModule('js/ui/chat.ts', 'BeeChat', {
    document: {
      createElement: () => makeCard(),
      getElementById: (id) => (id === 'chat-form' || id === 'chat-input' ? field : null)
    },
    BeeI18n: i18n,
    BeeUtils: Object.assign({}, loadBeeModule('js/utils.ts', 'BeeUtils', {
      window: {}, document: { createElement: () => ({}) }, navigator: {}, localStorage: {}
    }), { bindAutoGrowTextarea: () => () => {} }),
    BeeSlurl: {},
    BeeState,
    BeeTransport: {
      on(name, fn) { (handlers[name] = handlers[name] || []).push(fn); },
      getCachedName: (id) => residents.get(id) || '',
      getGroupName: (id) => groups.get(id) || ''
    },
    BeeBridge: {}
  });
  BeeChat.init();
  return {
    BeeChat, BeeState, residents, groups, updated,
    heard(name) { (handlers[name] || []).forEach((fn) => fn({})); },
    card(id) {
      const msg = BeeState.get().eventMessages.find((m) => m.id === id);
      const owner = /<span class="script-dialog__owner">([^<]*)<\/span>/.exec(BeeChat.renderMessage(msg).innerHTML);
      return owner ? owner[1] : null;
    }
  };
}

const page = (id, prompt) => ({
  id, kind: 'interactive-prompt', timestamp: 0,
  prompt: Object.assign({ type: 'load-url', objectName: 'Board', message: 'Visit us', url: 'https://example.org/' }, prompt)
});

test('a card that asks to open a page names the owner it was given', () => {
  const v = bootWithNames();
  v.BeeState.addEventMessage(page('p1', { ownerId: ANN, ownerName: 'Ann Onymous', ownerIsGroup: false }));
  v.BeeState.addEventMessage(page('p2', { ownerId: GUILD, ownerName: 'The Guild', ownerIsGroup: true }));
  v.BeeState.addEventMessage(page('p3', { ownerId: '', ownerName: '' }));
  assert.equal(v.card('p1'), t('chat.ownerLine', { name: 'Ann Onymous' }));
  assert.equal(v.card('p2'), t('chat.ownerGroupLine', { name: 'The Guild' }));
  assert.equal(v.card('p3'), null, 'nobody to name, no line');

  // A name the card has is not looked up, whatever is held for that id.
  v.residents.set(ANN, 'Somebody Else');
  assert.equal(v.card('p1'), t('chat.ownerLine', { name: 'Ann Onymous' }));
});

test('a card made before its owner\'s name is known says the name once it arrives', () => {
  const v = bootWithNames();
  v.BeeState.addEventMessage(page('p1', { ownerId: ANN, ownerName: '', ownerIsGroup: false }));
  v.BeeState.addEventMessage(page('p2', { ownerId: GUILD, ownerName: '', ownerIsGroup: true }));
  // Cards of other kinds, one of them with an owner's id of its own.
  v.BeeState.addEventMessage({ id: 'd1', kind: 'script-dialog', timestamp: 0, dialog: { objectName: 'Vendor', buttons: [] } });
  v.BeeState.addEventMessage({
    id: 't1', kind: 'interactive-prompt', timestamp: 0,
    prompt: { type: 'script-teleport', ownerId: ANN, regionName: 'Here', objectName: 'Gate' }
  });
  assert.equal(v.card('p1'), t('chat.ownerResolving'));
  assert.equal(v.card('p2'), t('chat.ownerResolving'));

  // Names arrive, none of them these owners'.
  v.heard('names-updated');
  v.heard('group-names');
  assert.deepEqual(v.updated, [], 'a card still waiting is left as it is');

  // A resident's name under the group's id, a group's under the resident's:
  // neither is the owner's.
  v.residents.set(GUILD, 'Not A Group');
  v.groups.set(ANN, 'Not A Resident');
  v.heard('names-updated');
  v.heard('group-names');
  assert.deepEqual(v.updated, []);
  assert.equal(v.card('p1'), t('chat.ownerResolving'));
  assert.equal(v.card('p2'), t('chat.ownerResolving'));

  // The resident's name arrives: that card is given it, and whoever shows
  // the card hears that it changed.
  v.residents.set(ANN, 'Ann Onymous');
  v.heard('names-updated');
  assert.deepEqual(v.updated, ['p1']);
  const held = v.BeeState.get().eventMessages[0].prompt;
  assert.equal(held.ownerName, 'Ann Onymous');
  assert.equal(held.url, 'https://example.org/', 'the rest of the card is as it was');
  assert.equal(v.card('p1'), t('chat.ownerLine', { name: 'Ann Onymous' }));
  assert.equal(v.card('p2'), t('chat.ownerResolving'));

  // The group's name arrives.
  v.groups.set(GUILD, 'The Guild');
  v.heard('group-names');
  assert.deepEqual(v.updated, ['p1', 'p2']);
  assert.equal(v.card('p2'), t('chat.ownerGroupLine', { name: 'The Guild' }));

  // More names later: a card that has its owner's is not touched again.
  v.residents.set(ANN, 'Ann The Second');
  v.heard('names-updated');
  v.heard('group-names');
  assert.deepEqual(v.updated, ['p1', 'p2']);
  assert.equal(v.card('p1'), t('chat.ownerLine', { name: 'Ann Onymous' }));
});

test('a name already held when the card is drawn is shown at once', () => {
  const v = bootWithNames();
  // Held from earlier in this run; the card itself came without it.
  v.residents.set(ANN, 'Ann Onymous');
  v.groups.set(GUILD, 'The Guild');
  v.BeeState.addEventMessage(page('p1', { ownerId: ANN, ownerName: '', ownerIsGroup: false }));
  v.BeeState.addEventMessage(page('p2', { ownerId: GUILD, ownerName: '', ownerIsGroup: true }));
  assert.equal(v.card('p1'), t('chat.ownerLine', { name: 'Ann Onymous' }));
  assert.equal(v.card('p2'), t('chat.ownerGroupLine', { name: 'The Guild' }));
});
