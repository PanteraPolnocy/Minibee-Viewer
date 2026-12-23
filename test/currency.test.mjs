// Unit tests for src/js/ui/currency.ts (BeeCurrency): a purchase of L$ locks
// the screen until its own answer, its timeout or the end of the session,
// and an answer that comes late - after the timeout, when another purchase
// has been started since - does not take that purchase's lock away.
//
// No DOM library: the page is a handful of nodes that remember their
// listeners, the core's answers are given by the test, and the clock is
// turned by hand.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

const ME = '11111111-1111-1111-1111-111111111111';

const settle = () => new Promise((resolve) => setImmediate(resolve));

function makeNode(id) {
  const listeners = {};
  return {
    id, value: '', textContent: '', hidden: false, disabled: false, open: false,
    addEventListener(type, fn) { (listeners[type] = listeners[type] || []).push(fn); },
    removeEventListener(type, fn) { listeners[type] = (listeners[type] || []).filter((f) => f !== fn); },
    fire(type) { (listeners[type] || []).slice().forEach((fn) => fn({ preventDefault() {} })); },
    showModal() { this.open = true; },
    focus() {}
  };
}

function boot() {
  const nodes = new Map();
  const el = (id) => {
    if (!nodes.has(id)) nodes.set(id, makeNode(id));
    return nodes.get(id);
  };
  const state = {
    connected: true, sessionLost: false, agent: { id: ME }, canBuyCurrency: true,
    grid: 'somewhere', lindenBalance: 100
  };
  const stateHandlers = [];
  const alerts = [];
  const invoked = [];
  const buys = [];
  const timers = [];
  const currency = loadBeeModule('js/ui/currency.ts', 'BeeCurrency', {
    document: { getElementById: el },
    window: {},
    BeeState: {
      get: () => state,
      on(_event, fn) { stateHandlers.push(fn); }
    },
    BeeUtils: {
      formatLindenBalance: (n) => (n === null ? '-' : 'L$' + n),
      dismissDialog(d) { d.open = false; },
      alert(options) { alerts.push(options.title + ': ' + options.message); return Promise.resolve(); },
      confirm: () => Promise.resolve(true),
      errText: (err) => String((err && err.message) || err),
      debounce: (fn) => fn
    },
    BeeBridge: {
      invoke(cmd, args) {
        invoked.push([cmd, args]);
        if (cmd === 'sl_currency_quote') {
          return Promise.resolve({ ok: true, amount: args.amount, estimate: 'US$ 2.00', confirm: '' });
        }
        if (cmd === 'sl_currency_buy') {
          return new Promise((resolve, reject) => { buys.push({ args, resolve, reject }); });
        }
        return Promise.resolve({ ok: true });
      }
    },
    BeeSlurl: { openExternalUrl() {} },
    BeeProfiles: { getAvatarProfile: () => null, fetchAvatarProfile: () => Promise.resolve(null) },
    setTimeout: (fn, ms) => { const timer = { fn, ms, live: true }; timers.push(timer); return timer; },
    clearTimeout: (timer) => { if (timer) timer.live = false; }
  });
  const page = {
    currency, el, state, alerts, invoked, buys, timers,
    form: () => el('buy-currency-dialog'),
    lock: () => el('currency-progress-dialog'),
    running: () => timers.filter((timer) => timer.live),
    asked: (cmd) => invoked.filter((call) => call[0] === cmd).length,
    patch(partial) {
      Object.assign(state, partial);
      stateHandlers.slice().forEach((fn) => fn(partial));
    },
    // The whole way to a purchase on its way: the form, an amount, its
    // price, Buy, and the yes to the question.
    async buy(amount) {
      await currency.open();
      el('buy-currency-amount').value = String(amount);
      el('buy-currency-amount').fire('input');
      await settle();
      el('buy-currency-form').fire('submit');
      await settle();
    }
  };
  return page;
}

const UNABLE = 'Unable to Buy';

test('a purchase locks the screen until its answer, and Buy L$ shows the lock meanwhile', async () => {
  const page = boot();
  await page.buy(500);
  assert.deepEqual(page.buys.map((buy) => buy.args), [
    { amount: 500, confirm: '', usdCents: null, localCost: null, password: null }
  ]);
  assert.equal(page.form().open, false, 'the form has made way');
  assert.equal(page.lock().open, true);
  assert.equal(page.running().length, 1, 'one clock runs for it');

  // Buy L$ again while it runs: the lock, never a second form.
  page.lock().open = false;
  await page.currency.open();
  assert.equal(page.form().open, false);
  assert.equal(page.lock().open, true);

  const balanceAsked = page.asked('sl_request_balance');
  page.buys[0].resolve({ ok: true });
  await settle();
  assert.equal(page.lock().open, false, 'its answer ends the lock');
  assert.deepEqual(page.running(), [], 'and stops its clock');
  assert.equal(page.asked('sl_request_balance'), balanceAsked + 1, 'the balance is asked for again');
  assert.equal(page.alerts.length, 1);
  assert.ok(!page.alerts[0].startsWith(UNABLE), 'a purchase that went through is not called a failure');

  // Free again: the form opens.
  await page.currency.open();
  assert.equal(page.form().open, true);
});

test('a purchase the grid refuses is said so, once', async () => {
  const page = boot();
  await page.buy(500);
  page.buys[0].resolve({ ok: false, error: 'Card declined.' });
  await settle();
  assert.equal(page.lock().open, false);
  assert.deepEqual(page.alerts, [UNABLE + ': Card declined.']);

  // One the core could not even ask.
  await page.buy(500);
  page.buys[1].reject(new Error('No connection.'));
  await settle();
  assert.equal(page.lock().open, false);
  assert.deepEqual(page.alerts, [UNABLE + ': Card declined.', UNABLE + ': No connection.']);
});

test('a purchase that gets no answer in time unlocks the screen, and its late answer does not unlock a later purchase', async () => {
  const page = boot();
  await page.buy(500);
  const first = page.running()[0];
  assert.equal(first.ms, 120000);

  // No answer in all that time: the screen is free again and the failure is said.
  first.live = false;
  first.fn();
  assert.equal(page.lock().open, false);
  assert.equal(page.alerts.length, 1);
  assert.ok(page.alerts[0].startsWith(UNABLE));

  // Another purchase is made, and is on its way.
  await page.buy(300);
  assert.equal(page.buys.length, 2);
  assert.equal(page.lock().open, true);
  const second = page.running();
  assert.equal(second.length, 1);

  // Now the first one's answer arrives: a refusal nobody needs to hear twice.
  page.buys[0].resolve({ ok: false, error: 'Too late.' });
  await settle();
  assert.equal(page.lock().open, true, 'the purchase on its way keeps its lock');
  assert.deepEqual(page.running(), second, 'and its clock');
  assert.equal(page.alerts.length, 1, 'the failure was already said at the timeout');
  await page.currency.open();
  assert.equal(page.form().open, false, 'no second form while a purchase is on its way');

  // The second one's own answer ends its lock.
  page.buys[1].resolve({ ok: true });
  await settle();
  assert.equal(page.lock().open, false);
  assert.deepEqual(page.running(), []);
  assert.equal(page.alerts.length, 2);
});

test('a purchase that went through after its timeout is still said to have, since money moved', async () => {
  const page = boot();
  await page.buy(500);
  const clock = page.running()[0];
  clock.live = false;
  clock.fn();
  assert.equal(page.alerts.length, 1);

  await page.buy(300);
  const balanceAsked = page.asked('sl_request_balance');
  page.buys[0].resolve({ ok: true });
  await settle();
  assert.equal(page.alerts.length, 2);
  assert.ok(!page.alerts[1].startsWith(UNABLE));
  assert.equal(page.asked('sl_request_balance'), balanceAsked + 1, 'and the balance is asked for again');
  assert.equal(page.lock().open, true, 'the later purchase is still on its way');
});

test('the end of the session unlocks the screen, and the answer of a purchase asked in it does not unlock a later one', async () => {
  const page = boot();
  await page.buy(500);
  page.patch({ sessionLost: true });
  assert.equal(page.lock().open, false);
  assert.deepEqual(page.running(), []);

  // Back on the grid, another purchase.
  page.patch({ sessionLost: false });
  await page.buy(300);
  assert.equal(page.lock().open, true);
  page.buys[0].resolve({ ok: false, error: 'The session ended.' });
  await settle();
  assert.equal(page.lock().open, true);
  assert.equal(page.running().length, 1);
});
