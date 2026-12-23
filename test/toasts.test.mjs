// Tests for where a toast is shown and how it goes, in src/js/utils.ts
// (BeeUtils.showToast and BeeUtils.dismissDialog). A modal dialog is painted
// over everything that is not inside it, so a toast shown while one is open
// has to be inside the dialog on top to be seen at all. And a toast goes when
// its time is up, or at once when it is tapped. The page here is a handful of
// plain nodes that keep track of their parents, and a top layer the test
// opens and closes dialogs on.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

function boot() {
  // The dialogs that are open as modal ones, in the order they opened.
  const topLayer = [];
  const timers = [];
  function node(tag, id) {
    const n = {
      tag, id: id || '', open: false, parentNode: null, children: [], heard: [], stopped: 0, transform: 'none',
      className: '', textContent: '', style: { display: '' }, offsetHeight: 0,
      appendChild(child) {
        child.remove();
        child.parentNode = n;
        n.children.push(child);
        return child;
      },
      remove() {
        if (!n.parentNode) return;
        n.parentNode.children.splice(n.parentNode.children.indexOf(n), 1);
        n.parentNode = null;
      },
      contains(other) {
        for (let at = other; at; at = at.parentNode) if (at === n) return true;
        return false;
      },
      closest(selector) {
        assert.equal(selector, 'dialog[open]');
        for (let at = n; at; at = at.parentNode) if (at.tag === 'dialog' && at.open) return at;
        return null;
      },
      addEventListener(name, fn, options) { n.heard.push({ name, fn, once: !!(options && options.once) }); },
      // The page tells the node of something, as a browser would. A listener
      // can keep the word from going on to whatever the node lies in.
      tell(name) {
        const due = n.heard.filter((entry) => entry.name === name);
        n.heard = n.heard.filter((entry) => !(entry.name === name && entry.once));
        due.forEach((entry) => entry.fn({ type: name, stopPropagation() { n.stopped += 1; } }));
      },
      showModal() { n.open = true; topLayer.push(n); },
      // Closing takes the dialog off the top layer at once; the word that it
      // has closed comes later, when the test gives it.
      close() {
        n.open = false;
        topLayer.splice(topLayer.indexOf(n), 1);
      }
    };
    return n;
  }
  const body = node('body');
  const page = body.appendChild(node('main', 'app'));
  const toasts = body.appendChild(node('div', 'toast-container'));
  const profile = body.appendChild(node('dialog', 'profile-dialog'));
  const question = body.appendChild(node('dialog', 'confirm-dialog'));
  // An offer, which the stylesheet moves into place with a transform.
  const offer = body.appendChild(node('dialog', 'teleport-prompt'));
  offer.transform = 'matrix(1, 0, 0, 1, -210, -80)';
  let looked = 0;
  const document = {
    body,
    activeElement: null,
    getElementById: (id) => [page, toasts, profile, question, offer].find((n) => n.id === id && n.parentNode) || null,
    createElement: (tag) => node(tag),
    // A point of the window lands on the backdrop of the dialog opened last,
    // which answers as the dialog itself, or on the page when none is open.
    elementFromPoint: () => {
      looked += 1;
      return topLayer.length ? topLayer[topLayer.length - 1] : page;
    }
  };
  const BeeUtils = loadBeeModule('js/utils.ts', 'BeeUtils', {
    window: {}, document, navigator: {}, localStorage: {},
    getComputedStyle: (n) => ({ transform: n.transform }),
    setTimeout: (fn, ms) => { timers.push({ fn, ms }); return timers.length; }
  });
  return {
    BeeUtils, body, page, toasts, profile, question, offer, timers,
    looked: () => looked,
    shown: () => toasts.children.map((toast) => toast.textContent)
  };
}

test('a toast shown with no dialog open stands in its own place on the page', () => {
  const v = boot();
  v.BeeUtils.showToast('Saved', 'success');
  assert.equal(v.toasts.parentNode, v.body);
  assert.deepEqual(v.shown(), ['Saved']);
  assert.equal(v.toasts.children[0].className, 'toast toast--success');
  v.BeeUtils.showToast('Plain');
  assert.equal(v.toasts.children[1].className, 'toast');

  // Each goes when its time is up: the usual time, or the one asked for.
  v.BeeUtils.showToast('Slow', 'warning', 9000);
  assert.deepEqual(v.timers.map((timer) => timer.ms), [3200, 3200, 9000]);
  v.timers[0].fn();
  assert.deepEqual(v.shown(), ['Plain', 'Slow']);
  v.timers[2].fn();
  v.timers[1].fn();
  assert.deepEqual(v.shown(), []);
});

test('a tap takes a toast away at once, that one alone, and goes no further', () => {
  const v = boot();
  v.BeeUtils.showToast('First');
  v.BeeUtils.showToast('Second', 'warning');
  v.BeeUtils.showToast('Third');
  const [first, second, third] = v.toasts.children.slice();
  second.tell('click');
  assert.deepEqual(v.shown(), ['First', 'Third']);
  // The tap was for the message: what lies under it hears nothing of it.
  assert.equal(second.stopped, 1);
  assert.equal(first.stopped + third.stopped, 0);

  // Its time runs out all the same, and finds nothing left to take away.
  assert.doesNotThrow(() => v.timers[1].fn());
  assert.deepEqual(v.shown(), ['First', 'Third']);
  // A second tap on one already gone changes nothing either.
  assert.doesNotThrow(() => second.tell('click'));
  assert.deepEqual(v.shown(), ['First', 'Third']);

  third.tell('click');
  first.tell('click');
  assert.deepEqual(v.shown(), []);
  assert.equal(v.toasts.parentNode, v.body, 'the place for toasts stays where it is');
});

test('a toast tapped inside a dialog leaves the others in it', () => {
  const v = boot();
  v.profile.showModal();
  v.BeeUtils.showToast('Copied name');
  v.BeeUtils.showToast('Copied UUID');
  v.toasts.children[0].tell('click');
  assert.deepEqual(v.shown(), ['Copied UUID']);
  assert.equal(v.toasts.parentNode, v.profile);
  assert.equal(v.profile.open, true, 'the dialog is not closed by it');
});

test('a toast shown while a dialog is open is put inside the dialog on top', () => {
  const v = boot();
  v.BeeUtils.showToast('Before');
  v.profile.showModal();
  v.BeeUtils.showToast('Copied');
  assert.equal(v.toasts.parentNode, v.profile, 'inside the dialog, where it is painted');
  assert.deepEqual(v.shown(), ['Before', 'Copied'], 'the toasts already on show come along');

  v.question.showModal();
  v.BeeUtils.showToast('Not now');
  assert.equal(v.toasts.parentNode, v.question, 'the dialog opened last is the one on top');
  assert.deepEqual(v.shown(), ['Before', 'Copied', 'Not now']);
});

test('the toasts come back out when the dialog they are in closes', () => {
  const v = boot();
  v.profile.showModal();
  v.question.showModal();
  v.BeeUtils.showToast('Not now');
  assert.equal(v.toasts.parentNode, v.question);

  // Closed by the user, with the Escape key: the dialog says so afterwards.
  v.question.close();
  v.question.tell('close');
  assert.equal(v.toasts.parentNode, v.profile, 'on to the dialog that is on top now');
  v.profile.close();
  v.profile.tell('close');
  assert.equal(v.toasts.parentNode, v.body, 'and back to the page');
  assert.deepEqual(v.shown(), ['Not now']);
});

test('a dialog the app closes hands its toasts on at once', () => {
  const v = boot();
  v.profile.showModal();
  v.BeeUtils.showToast('Friendship offered');
  assert.equal(v.toasts.parentNode, v.profile);
  v.BeeUtils.dismissDialog(v.profile);
  assert.equal(v.profile.open, false);
  assert.equal(v.toasts.parentNode, v.body, 'before the dialog has said that it closed');
  v.profile.tell('close');
  assert.equal(v.toasts.parentNode, v.body);
  assert.deepEqual(v.shown(), ['Friendship offered']);
});

test('a dialog that went without a word does not keep the next toast', () => {
  const v = boot();
  v.profile.showModal();
  v.BeeUtils.showToast('First');
  assert.equal(v.toasts.parentNode, v.profile);
  v.profile.close();
  v.BeeUtils.showToast('Second');
  assert.equal(v.toasts.parentNode, v.body);
  assert.deepEqual(v.shown(), ['First', 'Second']);
});

test('under a dialog that would hold the toasts to its own box they stay on the page', () => {
  const v = boot();
  v.offer.showModal();
  v.BeeUtils.showToast('Somebody came online');
  assert.equal(v.toasts.parentNode, v.body, 'not laid over the buttons of the offer');
  assert.equal(v.offer.heard.length, 0);

  // The same offer over a profile that holds toasts: they leave the profile
  // for the page, and go back into it when the offer is answered.
  v.offer.close();
  v.profile.showModal();
  v.BeeUtils.showToast('Copied');
  assert.equal(v.toasts.parentNode, v.profile);
  v.offer.showModal();
  v.BeeUtils.showToast('Another');
  assert.equal(v.toasts.parentNode, v.body);
  v.BeeUtils.dismissDialog(v.offer);
  assert.equal(v.toasts.parentNode, v.profile);
  assert.deepEqual(v.shown(), ['Somebody came online', 'Copied', 'Another']);
});

test('a dialog opened many times is listened to once at a time', () => {
  const v = boot();
  for (let round = 0; round < 3; round += 1) {
    v.profile.showModal();
    v.BeeUtils.showToast('Round ' + round);
    v.BeeUtils.showToast('And again');
    assert.equal(v.profile.heard.filter((entry) => entry.name === 'close').length, 1);
    v.profile.close();
    v.profile.tell('close');
    assert.equal(v.profile.heard.length, 0);
    assert.equal(v.toasts.parentNode, v.body);
  }
  // The page never says that it closed: nothing is left waiting on it.
  assert.equal(v.body.heard.length, 0);
});

test('a page with no place for toasts shows none and closes its dialogs all the same', () => {
  const v = boot();
  v.toasts.remove();
  assert.doesNotThrow(() => v.BeeUtils.showToast('Nowhere to go'));
  assert.equal(v.timers.length, 0);
  v.profile.showModal();
  assert.doesNotThrow(() => v.BeeUtils.dismissDialog(v.profile));
  assert.equal(v.profile.open, false);
  assert.equal(v.looked(), 0, 'nothing was looked for');
});
