// Tests for saving the private notes about a resident, in
// src/js/ui/profile.ts: what the status line under the field says and when
// Save can be pressed. The pane those two stand in is built again on every
// reply about the resident, and the reply a save itself causes is one of
// them; the field alone is carried over. The function is private to the
// module, so it is taken from the source with the three lines of state it
// keeps, and run against a pane the test can build again.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import * as esbuild from 'esbuild';
import { loadBeeModule, englishOnlyI18n } from './load-module.mjs';

const SOURCE = fs.readFileSync(
  path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src', 'js', 'ui', 'profile.ts'), 'utf8');

const part = (pattern, what) => {
  const found = pattern.exec(SOURCE);
  assert.ok(found, 'profile.ts has ' + what);
  return found[0];
};
const TIMES = part(/\n  const NOTES_FEEDBACK_MS = (\d+);\n  const NOTES_SAVE_TIMEOUT_MS = (\d+);\n/, 'the two times');
const STATE = part(/\n  let notesSaveToken = 0;\n  let notesFeedbackTimer = null;\n  let notesTimeoutTimer = null;\n/, 'the state of a save');
const BIND = part(/\n  function bindNotesSave\(profile, root\) \{\n[\s\S]*?\n  \}\n/, 'the function');
const [FEEDBACK_MS, TIMEOUT_MS] = /(\d+);[\s\S]*?(\d+);/.exec(TIMES).slice(1).map(Number);
const CODE = esbuild.transformSync(TIMES + STATE + BIND, { loader: 'ts', target: 'es2024' }).code;

const i18n = englishOnlyI18n();
const t = i18n.t;
const BeeUtils = loadBeeModule('js/utils.ts', 'BeeUtils', {
  window: {}, document: { createElement: () => ({}) }, navigator: {}, localStorage: {}
});

const ALDER = 'aaaaaaaa-1111-4111-8111-aaaaaaaaaaaa';
const BIRCH = 'bbbbbbbb-2222-4222-8222-bbbbbbbbbbbb';
const PLAIN = 'profile-notes-status';

// Every answer given so far has been taken.
const settled = () => new Promise((resolve) => setImmediate(resolve));

function boot() {
  const timers = [];
  const saves = [];
  const merged = [];
  const v = { saves, merged, onMerge() {} };
  // eslint-disable-next-line no-new-func
  const bindNotesSave = new Function(
    't', 'BeeTransport', 'BeeProfiles', 'BeeUtils', 'setTimeout', 'clearTimeout', CODE + '\nreturn bindNotesSave;'
  )(
    t,
    { saveAvatarNotes: (id, text) => new Promise((resolve, reject) => { saves.push({ id, text, resolve, reject }); }) },
    { mergeAvatarProfile(id, patch) { merged.push([id, patch]); v.onMerge(id); } },
    BeeUtils,
    (fn, ms) => { timers.push({ fn, ms, live: true }); return timers.length; },
    (id) => { if (id) timers[id - 1].live = false; }
  );
  // How many timers of a length are still running, and letting them run out.
  v.running = (ms) => timers.filter((timer) => timer.live && timer.ms === ms).length;
  v.runOut = (ms) => timers.filter((timer) => timer.live && timer.ms === ms).forEach((timer) => {
    timer.live = false;
    timer.fn();
  });

  // The pane: one container, used for whichever profile is open.
  const nodes = {};
  const root = { querySelector: (selector) => nodes[selector] || null };
  let shown = '';
  v.save = () => nodes['#profile-notes-save'];
  v.status = () => nodes['#profile-notes-status'];
  v.input = () => nodes['#profile-notes-input'];
  // The pane built again for the resident it shows: a new button and a new
  // status line, the field carried over, and the handlers bound once more.
  v.rebuild = () => {
    const listeners = {};
    nodes['#profile-notes-save'] = {
      disabled: v.input().readOnly,
      addEventListener(name, fn) { listeners[name] = fn; },
      click() { listeners.click(); }
    };
    nodes['#profile-notes-status'] = { textContent: '', className: PLAIN };
    bindNotesSave({ avatarId: shown }, root);
  };
  // Another profile opens in the same container: nothing is carried over.
  v.open = (avatarId) => {
    shown = avatarId;
    nodes['#profile-notes-input'] = { dataset: { avatarId }, value: '', readOnly: false, addEventListener() {} };
    v.rebuild();
  };
  // A profile with no notes about it (a group) takes the container.
  v.openGroup = () => {
    shown = '';
    Object.keys(nodes).forEach((selector) => { delete nodes[selector]; });
  };
  return v;
}

// A pane open on Alder, where the profile cache tells the pane of a change
// and the pane builds itself again, as the app has it.
function onAlder() {
  const v = boot();
  v.open(ALDER);
  v.onMerge = () => v.rebuild();
  v.input().value = 'likes trains';
  v.input().dataset.dirty = '1';
  return v;
}

test('a save that went through says so on the pane as the save itself built it again', async () => {
  const v = onAlder();
  const pressed = v.save();
  pressed.click();
  assert.equal(pressed.disabled, true);
  assert.equal(v.status().textContent, t('profile.saving'));
  assert.equal(v.status().className, PLAIN + ' ' + PLAIN + '--pending');
  assert.deepEqual(v.saves.map((save) => [save.id, save.text]), [[ALDER, 'likes trains']]);
  assert.equal(v.running(TIMEOUT_MS), 1);

  v.saves[0].resolve({ sent: true });
  await settled();
  // Only the notes are filed: the rest of what is known of the resident,
  // where it came from included, is left as it was.
  assert.deepEqual(v.merged, [[ALDER, { notes: 'likes trains' }]]);
  assert.notEqual(v.save(), pressed, 'the pane was built again');
  assert.equal(v.status().textContent, t('profile.notesSaved'));
  assert.equal(v.status().className, PLAIN + ' ' + PLAIN + '--success');
  assert.equal(v.save().disabled, true, 'not to be pressed again at once');
  assert.equal(v.input().dataset.dirty, undefined, 'the text is no longer a draft');
  assert.equal(v.running(TIMEOUT_MS), 0, 'the wait for an answer is over');

  v.runOut(FEEDBACK_MS);
  assert.equal(v.status().textContent, '');
  assert.equal(v.status().className, PLAIN);
  assert.equal(v.save().disabled, false);
});

test('a save that is turned down, or fails, says so and keeps the draft', async () => {
  const ways = [
    [(save) => save.resolve({ sent: false }), t('profile.notesSaveFailed')],
    [(save) => save.resolve(null), t('profile.notesSaveFailed')],
    [(save) => save.reject(new Error('the region is away')), 'the region is away'],
    [(save) => save.reject(new Error('')), t('profile.notesSaveFailed')]
  ];
  for (const [answer, words] of ways) {
    const v = onAlder();
    v.save().click();
    answer(v.saves[0]);
    await settled();
    assert.deepEqual(v.merged, []);
    assert.equal(v.status().textContent, words);
    assert.equal(v.status().className, PLAIN + ' ' + PLAIN + '--error');
    assert.equal(v.input().dataset.dirty, '1');
    assert.equal(v.save().disabled, true);
    assert.equal(v.running(TIMEOUT_MS), 0, 'the wait for an answer is over');
    v.runOut(FEEDBACK_MS);
    assert.equal(v.status().textContent, '');
    assert.equal(v.save().disabled, false);
  }
});

test('a save with no answer says so, and an answer that comes late still counts', async () => {
  const v = onAlder();
  v.save().click();
  v.runOut(TIMEOUT_MS);
  assert.equal(v.status().textContent, t('profile.notesTimedOut'));
  assert.equal(v.status().className, PLAIN + ' ' + PLAIN + '--error');
  assert.equal(v.running(FEEDBACK_MS), 1);

  v.saves[0].resolve({ sent: true });
  await settled();
  assert.deepEqual(v.merged, [[ALDER, { notes: 'likes trains' }]]);
  assert.equal(v.status().textContent, t('profile.notesSaved'));
  // The words about the wait do not take these down with them when their
  // time is up: one timer runs, the one of the words on show.
  assert.equal(v.running(FEEDBACK_MS), 1);
  v.runOut(FEEDBACK_MS);
  assert.equal(v.status().textContent, '');
  assert.equal(v.save().disabled, false);
});

test('a reply that builds the pane again while a save is on its way does not lose the answer', async () => {
  const v = onAlder();
  v.save().click();
  v.rebuild();
  assert.equal(v.status().textContent, '');
  v.saves[0].resolve({ sent: true });
  await settled();
  assert.equal(v.status().textContent, t('profile.notesSaved'));
  assert.equal(v.save().disabled, true);
});

test('a save pressed on the pane built again ends what the save before left running', async () => {
  const v = onAlder();
  v.save().click();
  v.saves[0].resolve({ sent: true });
  await settled();
  assert.equal(v.running(FEEDBACK_MS), 1);

  // A reply builds the pane again, with a button that can be pressed.
  v.rebuild();
  v.input().value = 'likes trains and boats';
  v.save().click();
  assert.equal(v.running(FEEDBACK_MS), 0, 'the words of the first save will not clear those of the second');
  assert.equal(v.running(TIMEOUT_MS), 1);
  assert.equal(v.status().textContent, t('profile.saving'));
  assert.equal(v.save().disabled, true);
  v.saves[1].resolve({ sent: true });
  await settled();
  assert.deepEqual(v.merged[1], [ALDER, { notes: 'likes trains and boats' }]);
  assert.equal(v.status().textContent, t('profile.notesSaved'));
});

test('the answer to a save that another save has overtaken says nothing', async () => {
  for (const answer of [(save) => save.resolve({ sent: true }), (save) => save.reject(new Error('too late'))]) {
    const v = onAlder();
    v.save().click();
    v.rebuild();
    v.save().click();
    assert.equal(v.saves.length, 2);
    answer(v.saves[0]);
    await settled();
    assert.deepEqual(v.merged, []);
    assert.equal(v.status().textContent, t('profile.saving'));
    assert.equal(v.running(TIMEOUT_MS), 1, 'the second save is still waited for');
    assert.equal(v.running(FEEDBACK_MS), 0);
  }
});

test('the answer to a save says nothing on the pane of another resident', async () => {
  const v = onAlder();
  v.save().click();
  v.open(BIRCH);
  v.saves[0].resolve({ sent: true });
  await settled();
  assert.deepEqual(v.merged, [[ALDER, { notes: 'likes trains' }]], 'the notes are filed all the same');
  assert.equal(v.status().textContent, '');
  assert.equal(v.status().className, PLAIN);
  assert.equal(v.save().disabled, false);
  v.runOut(FEEDBACK_MS);
  assert.equal(v.status().textContent, '');
  assert.equal(v.save().disabled, false);
});

test('the answer to a save is taken when the pane has gone to a profile with no notes', async () => {
  const v = onAlder();
  v.save().click();
  v.openGroup();
  v.saves[0].resolve({ sent: true });
  await settled();
  assert.deepEqual(v.merged, [[ALDER, { notes: 'likes trains' }]], 'the notes are filed all the same');
  assert.equal(v.running(TIMEOUT_MS), 0);
  assert.doesNotThrow(() => v.runOut(FEEDBACK_MS));
});

test('notes that are not read stay closed to a save when the words of the last one go', async () => {
  const v = onAlder();
  v.save().click();
  v.saves[0].resolve({ sent: true });
  await settled();
  // The notes are no longer known: the pane is built again with the field
  // closed and the button with it.
  v.input().readOnly = true;
  v.rebuild();
  assert.equal(v.save().disabled, true);
  v.runOut(FEEDBACK_MS);
  assert.equal(v.status().textContent, '');
  assert.equal(v.save().disabled, true);
});

test('a field that is not the one of the resident saved for is not saved', () => {
  const v = onAlder();
  v.input().dataset.avatarId = BIRCH;
  v.save().click();
  assert.deepEqual(v.saves, []);
  assert.equal(v.status().textContent, t('profile.notesWrongResident'));
  assert.equal(v.status().className, PLAIN + ' ' + PLAIN + '--error');
});
