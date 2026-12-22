// Tests for the sounds (src/js/ui/sounds.ts): the two notes the radar's range
// reports get. The notes are synthesised, so a stand-in audio context records
// what would have been played and when.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

function boot(options = {}) {
  const clock = { ms: 100000 };
  const settings = Object.assign({ radarSound: true, imSound: true, imSoundGroups: false }, options.settings);
  const notes = [];
  const contexts = [];
  class FakeAudioContext {
    constructor() {
      this.currentTime = 10;
      this.state = 'running';
      this.destination = {};
      contexts.push(this);
    }
    createOscillator() {
      const osc = {
        type: '',
        frequency: { setValueAtTime(freq) { osc.freq = freq; } },
        connect() {},
        disconnect() {},
        start(at) { notes.push({ freq: osc.freq, at: Math.round(at * 1000) / 1000 }); },
        stop() {}
      };
      return osc;
    }
    createGain() {
      return {
        gain: { setValueAtTime() {}, linearRampToValueAtTime() {}, exponentialRampToValueAtTime() {} },
        connect() {},
        disconnect() {}
      };
    }
    resume() { return Promise.resolve(); }
  }
  const handlers = {};
  const settingsListeners = [];
  const BeeState = {
    on(name, fn) { (handlers[name] = handlers[name] || []).push(fn); },
    get() { return { imSessions: {}, activeTab: 'chat', activeImSession: null }; }
  };
  const BeeSettings = {
    get(key) { return settings[key]; },
    onChange(fn) { settingsListeners.push(fn); }
  };
  const window = options.noAudio ? {} : { AudioContext: FakeAudioContext };
  const document = {
    visibilityState: 'visible',
    hasFocus() { return true; },
    addEventListener() {},
    removeEventListener() {}
  };
  const BeeSounds = loadBeeModule('js/ui/sounds.ts', 'BeeSounds', {
    window, document, BeeState, BeeSettings, Date: { now() { return clock.ms; } }
  });
  BeeSounds.init();
  return {
    BeeSounds, clock, settings, notes, contexts,
    chat(msg) { (handlers.chat || []).forEach((fn) => fn(msg)); },
    setting(key, value) { settings[key] = value; settingsListeners.forEach((fn) => fn(key, value)); },
    // The notes played since the last look, lowest detail that tells them apart.
    played() { return notes.splice(0).map((n) => n.freq); }
  };
}

const crossing = (event, range) => ({
  kind: 'radar', source: 'system', fromId: 'a', fromName: 'Ruth',
  radar: { event, range: range === undefined ? 12 : range }
});

test('someone entering radar range is two notes going up, someone leaving the same two coming down', () => {
  const page = boot();
  page.chat(crossing('enter'));
  const arrival = page.notes.splice(0);
  assert.deepEqual(arrival.map((n) => n.freq), [523, 784]);
  assert.deepEqual(arrival.map((n) => n.at), [10, 10.09], 'one after the other');

  page.clock.ms += 5000;
  page.chat(crossing('leave'));
  assert.deepEqual(page.played(), [784, 523]);
  // Gone from the region altogether: no distance, the same goodbye.
  page.clock.ms += 5000;
  page.chat(crossing('leave', null));
  assert.deepEqual(page.played(), [784, 523]);
});

test('the radar sound keeps quiet unless it is switched on', () => {
  const page = boot({ settings: { radarSound: false } });
  page.chat(crossing('enter'));
  page.chat(crossing('leave'));
  assert.deepEqual(page.played(), []);
  assert.equal(page.contexts.length, 0, 'no audio is even set up');

  // Read live: the switch takes effect at once, both ways.
  page.settings.radarSound = true;
  page.clock.ms += 5000;
  page.chat(crossing('enter'));
  assert.deepEqual(page.played(), [523, 784]);
  page.settings.radarSound = false;
  page.clock.ms += 5000;
  page.chat(crossing('enter'));
  assert.deepEqual(page.played(), []);
});

test('only the radar reports get the radar sound', () => {
  const page = boot();
  page.chat({ kind: 'region-message', source: 'system', text: 'restart in 5 minutes' });
  page.chat({ source: 'agent', fromName: 'Ruth', text: 'entered radar range (12 m).' });
  page.chat({ kind: 'radar', source: 'system', fromName: 'Ruth' });
  page.chat({ kind: 'radar', source: 'system', radar: { event: 'hover', range: 3 } });
  page.chat({ kind: 'payment', radar: { event: 'enter' } });
  page.chat(null);
  assert.deepEqual(page.played(), []);
});

test('a crowd crossing the range together is one sound', () => {
  const page = boot();
  page.chat(crossing('enter'));
  page.chat(crossing('enter'));
  page.chat(crossing('leave'));
  assert.deepEqual(page.played(), [523, 784], 'the first crossing speaks for the burst');
  page.clock.ms += 1499;
  page.chat(crossing('leave'));
  assert.deepEqual(page.played(), []);
  page.clock.ms += 1;
  page.chat(crossing('leave'));
  assert.deepEqual(page.played(), [784, 523]);
});

test('switching the radar sound on plays it once', () => {
  const page = boot({ settings: { radarSound: false } });
  page.setting('radarSound', true);
  assert.deepEqual(page.played(), [523, 784], 'this is what it sounds like');
  page.clock.ms += 5000;
  page.setting('radarSound', false);
  page.setting('imSound', true);
  page.setting('radarAlerts', true);
  assert.deepEqual(page.played(), []);
});

test('the radar sound and the IM ding are told apart and do not hold each other back', () => {
  const page = boot();
  page.BeeSounds.playImDing();
  const ding = page.played();
  page.chat(crossing('enter'));
  const arrival = page.played();
  assert.equal(ding.length, 2);
  assert.equal(arrival.length, 2, 'a ding just before does not swallow the radar');
  assert.ok(Math.max(...arrival) < Math.min(...ding), 'the radar sits below the ding');
  page.BeeSounds.playImDing();
  assert.deepEqual(page.played(), [], 'the ding still keeps its own pace');
});

test('a device without audio just shows the line', () => {
  const page = boot({ noAudio: true });
  assert.doesNotThrow(() => page.chat(crossing('enter')));
  assert.doesNotThrow(() => page.setting('radarSound', true));
  assert.deepEqual(page.played(), []);
});
