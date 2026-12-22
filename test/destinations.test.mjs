// Tests for the Destination Guide panel in src/js/ui/destinations.ts
// (BeeDestinations): which feed's cards stand under the feed bar when the
// answers come back out of order. The module runs whole against a page of
// three plain nodes and a bridge whose answers the test gives by hand.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

function boot() {
  const nodes = new Map();
  const node = (id) => {
    if (!nodes.has(id)) {
      const listeners = {};
      nodes.set(id, {
        id, innerHTML: '', listeners,
        addEventListener(name, fn) { listeners[name] = fn; },
        querySelectorAll: () => []
      });
    }
    return nodes.get(id);
  };
  const document = { getElementById: node };
  const BeeUtils = loadBeeModule('js/utils.ts', 'BeeUtils', {
    window: {}, document: { createElement: () => ({}) }, navigator: {}, localStorage: {}
  });
  // Every question to the core, with the two ways to answer it.
  const asked = [];
  const BeeBridge = {
    destinations(feed) {
      return new Promise((resolve, reject) => { asked.push({ feed, resolve, reject }); });
    }
  };
  const BeeDestinations = loadBeeModule('js/ui/destinations.ts', 'BeeDestinations', {
    document,
    BeeUtils,
    BeeBridge,
    BeeSettings: { get: () => 'mobile', set() {}, onChange() {} },
    BeeState: { on() {}, get: () => ({ activeTab: 'destinations' }), gridOnline: () => true },
    BeeTransport: { on() {} }
  });
  BeeDestinations.init();
  return {
    BeeDestinations,
    asked,
    node,
    content: () => node('dest-content').innerHTML,
    status: () => node('dest-status').innerHTML,
    // The feed the bar marks as the one on show.
    marked: () => {
      const found = /dest-feedbar__item--active"[^>]*data-feed="([a-z]+)"/.exec(node('dest-feedbar').innerHTML);
      return found ? found[1] : '';
    }
  };
}

const place = (name) => ({ name, description: '', slurl: 'secondlife://' + name + '/128/128/22', maturity: 'G' });
const feedOf = (name) => ({ ok: true, items: [place(name)] });
// Every answer given so far has been taken.
const settled = () => new Promise((resolve) => setImmediate(resolve));

// One feed loaded and kept, and a second one asked for and not yet answered
// when the user goes back to the first.
async function backOnTheFirstFeed() {
  const v = boot();
  const first = v.BeeDestinations.loadFeed('mobile', false);
  v.asked[0].resolve(feedOf('Harbour'));
  await first;
  assert.ok(v.content().includes('Harbour'));

  const second = v.BeeDestinations.loadFeed('popular', false);
  assert.equal(v.asked.length, 2);
  assert.equal(v.asked[1].feed, 'popular');
  assert.ok(v.status().includes('dest-loading'), 'the second feed is shown as loading');

  await v.BeeDestinations.loadFeed('mobile', false);
  assert.equal(v.asked.length, 2, 'the first feed comes from what was kept');
  assert.ok(v.content().includes('Harbour'));
  assert.equal(v.marked(), 'mobile');
  return { v, second };
}

test('an answer for a feed the user has left paints nothing under the feed gone back to', async () => {
  const { v, second } = await backOnTheFirstFeed();
  v.asked[1].resolve(feedOf('Lighthouse'));
  await second;
  assert.ok(v.content().includes('Harbour'), 'the cards of the feed on show stay');
  assert.equal(v.content().includes('Lighthouse'), false);
  assert.equal(v.marked(), 'mobile');

  // The answer that came too late was not kept: the feed is asked for again.
  const again = v.BeeDestinations.loadFeed('popular', false);
  assert.equal(v.asked.length, 3);
  v.asked[2].resolve(feedOf('Lighthouse'));
  await again;
  assert.ok(v.content().includes('Lighthouse'));
  assert.equal(v.marked(), 'popular');
});

test('a failure for a feed the user has left shows no error under the feed gone back to', async () => {
  for (const fail of [(q) => q.resolve({ ok: false, error: 'the guide is away' }), (q) => q.reject(new Error('no answer'))]) {
    const { v, second } = await backOnTheFirstFeed();
    fail(v.asked[1]);
    await second;
    assert.ok(v.content().includes('Harbour'), 'the cards of the feed on show stay');
    assert.equal(v.content().includes('dest-error'), false);
    assert.equal(v.content().includes('dest-retry'), false);
  }
});

test('a feed that fails while it is on show says so, and offers to try again', async () => {
  const v = boot();
  const load = v.BeeDestinations.loadFeed('mobile', false);
  v.asked[0].resolve({ ok: false, error: 'the guide is away' });
  await load;
  assert.ok(v.content().includes('dest-error'));
  assert.ok(v.content().includes('the guide is away'));
  assert.ok(v.content().includes('dest-retry'));
  assert.equal(v.status(), '');

  v.node('dest-retry').listeners.click();
  assert.equal(v.asked.length, 2, 'the button asks again');
  assert.equal(v.asked[1].feed, 'mobile');
  v.asked[1].resolve(feedOf('Harbour'));
  await settled();
  assert.ok(v.content().includes('Harbour'));
  assert.equal(v.content().includes('dest-error'), false);
});
