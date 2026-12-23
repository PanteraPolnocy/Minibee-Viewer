// Tests for the sounds (src/js/ui/sounds.ts): the two notes the radar's range
// reports get, and the alarm for a region about to restart. The sounds are
// synthesised, so a stand-in audio context records what would have been
// played, when and how loud.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { loadBeeModule } from './load-module.mjs';

const SRC = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src');
// Seconds, to the millisecond: sums of binary fractions do not compare otherwise.
const secs = (seconds) => Math.round(seconds * 1000) / 1000;

function boot(options = {}) {
  const clock = { ms: 100000 };
  const settings = Object.assign(
    { radarSound: true, imSound: true, imSoundGroups: false, regionRestartSound: true }, options.settings);
  const notes = [];
  const gains = [];
  const contexts = [];
  class FakeAudioContext {
    constructor() {
      this.currentTime = 10;
      this.state = options.suspended ? 'suspended' : 'running';
      this.destination = { output: true };
      contexts.push(this);
    }
    createOscillator() {
      const osc = {
        type: '',
        to: null,
        target: null,
        stops: [],
        frequency: {
          setValueAtTime(freq) { osc.freq = freq; },
          exponentialRampToValueAtTime(freq, at) { osc.to = freq; osc.toAt = secs(at); }
        },
        connect(node) { osc.target = node; },
        disconnect() { osc.target = null; },
        start(at) { osc.at = secs(at); notes.push(osc); },
        stop(at) { osc.stops.push(secs(at)); }
      };
      return osc;
    }
    createGain() {
      // What the node was told, in order, and the most it ever lets through.
      const node = { peak: 0, target: null, told: [] };
      const level = (kind) => (value, at) => {
        node.told.push([kind, value, secs(at)]);
        node.peak = Math.max(node.peak, value);
      };
      node.gain = {
        setValueAtTime: level('set'),
        linearRampToValueAtTime: level('ramp'),
        exponentialRampToValueAtTime: level('ramp'),
        cancelScheduledValues(at) { node.told.push(['cancel', null, secs(at)]); }
      };
      node.connect = (target) => { node.target = target; };
      node.disconnect = () => { node.target = null; };
      gains.push(node);
      return node;
    }
    resume() { this.resumed = (this.resumed || 0) + 1; return Promise.resolve(); }
  }
  // How loud an oscillator reaches the output: every gain on its way, at its
  // peak. Cut off from the output it is not heard at all.
  const levelOf = (osc) => {
    let level = 1;
    let node = osc.target;
    while (node && !node.output) {
      level *= node.peak;
      node = node.target;
    }
    return node ? Math.round(level * 10000) / 10000 : 0;
  };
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
    BeeSounds, clock, settings, notes, gains, contexts, levelOf,
    chat(msg) { (handlers.chat || []).forEach((fn) => fn(msg)); },
    setting(key, value) { settings[key] = value; settingsListeners.forEach((fn) => fn(key, value)); },
    // The notes played since the last look, lowest detail that tells them apart.
    played() { return notes.splice(0).map((n) => n.freq); },
    // The same in full: wave, pitch and where it slides to, from when until
    // when, how loud at the output. The oscillator itself rides along.
    voices() {
      return notes.splice(0).map((osc) => ({
        wave: osc.type, freq: osc.freq, to: osc.to, at: osc.at,
        until: osc.stops[osc.stops.length - 1], level: levelOf(osc), osc
      }));
    }
  };
}

// An alarm as heard: its tones in order (the lower voice of each), from its
// first sound to its last, and its loudest moment.
function heard(voices) {
  const tones = voices.filter((v) => v.wave === 'triangle').sort((a, b) => a.at - b.at);
  const start = Math.min(...voices.map((v) => v.at));
  const end = Math.max(...voices.map((v) => v.until));
  const loudest = Math.max(...voices.map((v) => voices
    .filter((w) => w.at <= v.at && w.until > v.at)
    .reduce((sum, w) => sum + w.level, 0)));
  return { tones, start, end, length: secs(end - start), loudest: Math.round(loudest * 10000) / 10000 };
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

// --- the alarm for a region about to restart ---

test('the restart alarm is long and loud, and no buzzer', () => {
  const page = boot();
  page.BeeSounds.playImDing();
  const dingVoices = page.voices();
  const ding = heard(dingVoices);
  const dingLevel = Math.max(...dingVoices.map((v) => v.level));
  page.BeeSounds.playRestartAlarm();
  const voices = page.voices();
  const alarm = heard(voices);

  assert.ok(alarm.start >= 10 && alarm.start <= 10.1, 'it starts with the warning');
  assert.ok(alarm.length >= 4.5 && alarm.length <= 7, 'about five seconds; it lasts ' + alarm.length);
  assert.ok(alarm.length >= ding.length * 15, 'where a ding is a quarter of a second');
  assert.equal(dingLevel, 0.12);
  assert.ok(alarm.loudest >= dingLevel * 4, 'several times a ding: ' + alarm.loudest);
  assert.ok(alarm.loudest + dingLevel * 2 < 1, 'and with both small sounds on top the output does not clip');
  assert.deepEqual(Array.from(new Set(voices.map((v) => v.wave))).sort(), ['sine', 'triangle'],
    'soft waves only: no square, no sawtooth');
});

test('the alarm calls four times, high then low, and ends in one long slide down', () => {
  const page = boot();
  page.BeeSounds.playRestartAlarm();
  const voices = page.voices();
  const alarm = heard(voices);
  const calls = alarm.tones.slice(0, -1);
  const slide = alarm.tones[alarm.tones.length - 1];

  assert.equal(calls.length, 8, 'four calls of two tones');
  for (let i = 0; i < calls.length; i += 2) {
    assert.equal(calls[i].to, null, 'a call is held, not slid');
    assert.equal(calls[i + 1].to, null);
    assert.ok(calls[i].freq > calls[i + 1].freq, 'each call falls');
    assert.equal(calls[i].freq, calls[0].freq, 'the same call every time');
    assert.equal(calls[i + 1].freq, calls[1].freq);
  }
  // One tone at a time, and never a hole a listener would take for the end.
  alarm.tones.forEach((tone, i) => {
    if (!i) return;
    const gap = secs(tone.at - alarm.tones[i - 1].until);
    assert.ok(gap >= 0 && gap <= 0.15, 'tone ' + i + ' follows the one before by ' + gap);
  });
  assert.equal(slide.freq, calls[0].freq, 'the slide starts at the height of the calls');
  assert.ok(slide.to > 0 && slide.to <= slide.freq / 2, 'and falls an octave or more');
  assert.ok(slide.until - slide.at >= 1.5, 'taking its time');
  assert.equal(slide.until, alarm.end, 'it is the last thing heard');

  // Every tone carries its octave above it, quieter, for its whole length.
  alarm.tones.forEach((tone) => {
    const above = voices.filter((v) => v.wave === 'sine' && v.at === tone.at);
    assert.equal(above.length, 1);
    assert.equal(above[0].freq, tone.freq * 2);
    assert.equal(above[0].to, tone.to === null ? null : tone.to * 2);
    assert.equal(above[0].until, tone.until);
    assert.ok(above[0].level > 0 && above[0].level < tone.level / 2);
  });
});

test('a tone of the alarm is held and let go quickly, the slide fades over its second half', () => {
  const page = boot();
  page.BeeSounds.playRestartAlarm();
  const alarm = heard(page.voices());
  alarm.tones.forEach((tone, i) => {
    const told = tone.osc.target.told;
    assert.deepEqual(told.map((e) => e[0]), ['set', 'ramp', 'set', 'ramp']);
    const [silent, up, held, down] = told;
    const end = down[2];
    assert.ok(silent[1] < 0.001 && down[1] < 0.001, 'from nothing to nothing: no click');
    assert.equal(silent[2], tone.at);
    assert.ok(up[2] - tone.at <= 0.03, 'a quick attack');
    assert.equal(up[1], held[1], 'held at the level it reached');
    assert.ok(end <= tone.until && tone.until - end <= 0.05, 'silent by the time the tone stops');
    const share = (held[2] - tone.at) / (end - tone.at);
    if (i < alarm.tones.length - 1) {
      assert.ok(end - held[2] > 0 && end - held[2] <= 0.1, 'let go in the last tenth of a second');
    } else {
      assert.ok(share >= 0.4 && share <= 0.6, 'the slide starts to fade at its middle: ' + share);
      assert.equal(tone.osc.toAt, end, 'and reaches its lowest pitch as it falls silent');
    }
  });
});

test('the alarm sounds only while its switch is on', () => {
  const page = boot({ settings: { regionRestartSound: false } });
  page.BeeSounds.playRestartAlarm();
  assert.deepEqual(page.voices(), []);
  assert.equal(page.contexts.length, 0, 'no audio is even set up');
  // Read live, both ways.
  page.settings.regionRestartSound = true;
  page.BeeSounds.playRestartAlarm();
  assert.ok(page.voices().length > 0);
  page.clock.ms += 60000;
  page.settings.regionRestartSound = false;
  page.BeeSounds.playRestartAlarm();
  assert.deepEqual(page.voices(), []);
});

test('a warning repeated while the alarm sounds does not start it over', () => {
  const page = boot();
  page.BeeSounds.playRestartAlarm();
  const first = heard(page.voices());
  const lengthMs = Math.round(first.length * 1000);
  page.clock.ms += 1000;
  page.BeeSounds.playRestartAlarm();
  assert.deepEqual(page.voices(), [], 'in the middle of it');
  page.clock.ms += lengthMs - 1000 + 500;
  page.BeeSounds.playRestartAlarm();
  assert.deepEqual(page.voices(), [], 'nor on its heels: a breath first');
  page.clock.ms += 1000;
  page.BeeSounds.playRestartAlarm();
  assert.equal(heard(page.voices()).length, first.length, 'the warning after that has its alarm');
});

test('answering the warning cuts the alarm short, and the next warning sounds at once', () => {
  const page = boot();
  assert.doesNotThrow(() => page.BeeSounds.stopRestartAlarm(), 'nothing to stop yet');
  assert.equal(page.contexts.length, 0);
  page.BeeSounds.playRestartAlarm();
  const voices = page.voices();
  const out = page.gains.find((g) => g.target && g.target.output);
  page.contexts[0].currentTime = 11.5;
  page.clock.ms += 1500;
  page.BeeSounds.stopRestartAlarm();
  voices.forEach((v) => {
    const last = v.osc.stops[v.osc.stops.length - 1];
    assert.ok(last > 11.5 && last <= 11.6, 'no tone outlives the answer by more than a tenth of a second');
  });
  // The output is faded from where it stood, not chopped.
  const after = out.told.slice(out.told.findIndex((e) => e[0] === 'cancel'));
  assert.deepEqual(after.map((e) => e[0]), ['cancel', 'set', 'ramp']);
  assert.equal(after[0][2], 11.5);
  assert.deepEqual(after[1].slice(1), [out.peak, 11.5]);
  assert.ok(after[2][1] < 0.001 && after[2][2] > 11.5 && after[2][2] <= 11.6);
  assert.ok(out.target && out.target.output, 'the output stays connected for the fade');
  // Answered is answered: a second answer finds nothing to do.
  const told = out.told.length;
  const stops = voices.map((v) => v.osc.stops.length);
  page.BeeSounds.stopRestartAlarm();
  assert.equal(out.told.length, told);
  assert.deepEqual(voices.map((v) => v.osc.stops.length), stops);

  page.BeeSounds.playRestartAlarm();
  assert.equal(page.voices().length, voices.length, 'no hold is left behind');
});

test('an alarm answered before the audio woke up is not heard late', () => {
  const page = boot({ suspended: true });
  page.BeeSounds.playRestartAlarm();
  const voices = page.voices();
  assert.ok(voices.length > 0 && voices.every((v) => v.level > 0), 'it waits for the first gesture');
  assert.ok(page.contexts[0].resumed >= 1, 'having asked the audio to wake');
  page.BeeSounds.stopRestartAlarm();
  assert.ok(voices.every((v) => page.levelOf(v.osc) === 0), 'cut off from the output at once');
});

test('an alarm that has run out lets go of its audio nodes', () => {
  const page = boot();
  page.BeeSounds.playRestartAlarm();
  const voices = page.voices();
  const out = page.gains.find((g) => g.target && g.target.output);
  voices.slice(0, -1).forEach((v) => v.osc.onended());
  assert.ok(out.target, 'the output stays while a tone is still to come');
  voices[voices.length - 1].osc.onended();
  assert.ok(page.gains.every((g) => g.target === null), 'every gain is disconnected');
  assert.ok(voices.every((v) => v.osc.target === null), 'and every oscillator');
  // Over and forgotten: an answer now has nothing to stop.
  const stops = voices.map((v) => v.osc.stops.length);
  page.BeeSounds.stopRestartAlarm();
  assert.deepEqual(voices.map((v) => v.osc.stops.length), stops);
  assert.ok(out.told.every((e) => e[0] !== 'cancel'));
});

test('switching the alarm on plays it once, switching it off silences it', () => {
  const page = boot({ settings: { regionRestartSound: false } });
  page.setting('regionRestartSound', true);
  const voices = page.voices();
  assert.ok(heard(voices).length >= 4.5, 'this is what it sounds like');
  page.setting('imSound', true);
  page.setting('radarAlerts', true);
  assert.deepEqual(page.voices(), [], 'no other switch sets it off');
  page.setting('regionRestartSound', false);
  assert.ok(voices.every((v) => v.osc.stops[v.osc.stops.length - 1] <= 10.1), 'off means quiet now');
  assert.deepEqual(page.voices(), []);
});

test('the alarm and the small sounds do not hold each other back', () => {
  const page = boot();
  page.BeeSounds.playImDing();
  page.chat(crossing('enter'));
  assert.equal(page.voices().length, 4);
  page.BeeSounds.playRestartAlarm();
  assert.ok(page.voices().length > 4, 'a ding just before does not swallow the alarm');
  page.clock.ms += 2000;
  page.BeeSounds.playImDing();
  page.chat(crossing('leave'));
  assert.equal(page.played().length, 4, 'and a message or a crossing during the alarm is still heard');
});

test('a device without audio just shows the restart warning', () => {
  const page = boot({ noAudio: true });
  assert.doesNotThrow(() => page.BeeSounds.playRestartAlarm());
  assert.doesNotThrow(() => page.BeeSounds.stopRestartAlarm());
  assert.doesNotThrow(() => page.setting('regionRestartSound', true));
  assert.doesNotThrow(() => page.setting('regionRestartSound', false));
  assert.deepEqual(page.voices(), []);
});

// The warning itself is the page's business (src/js/app.ts): the alarm starts
// with each one and is put away with it, however that happens.
test('the page sounds the alarm with every restart warning and quiets it when the warning goes', () => {
  const app = fs.readFileSync(path.join(SRC, 'js', 'app.ts'), 'utf8');
  const quiet = app.indexOf('function quietRestartAlarm()');
  const shown = app.indexOf("BeeTransport.on('region-restart'");
  const cleared = app.indexOf('function clearRestartWarning()');
  const after = app.indexOf("BeeTransport.on('teleport-finish', clearRestartWarning)");
  assert.ok(quiet > 0 && shown > quiet && cleared > shown && after > cleared);
  assert.match(app.slice(quiet, shown), /BeeSounds\.stopRestartAlarm\(\)/);
  const warning = app.slice(shown, cleared);
  // The last thing the handler does, on its own: a warning that finds the
  // dialog still open from the one before is heard like the first.
  assert.match(warning, /\n {6}if \(typeof BeeSounds !== 'undefined'\) BeeSounds\.playRestartAlarm\(\);\n {4}\}\);\n/,
    'the alarm comes with the warning, each time');
  assert.equal(warning.split('quietRestartAlarm').length - 1, 3, 'Understood, Open map and a dialog closed any other way');
  assert.match(warning, /dlg\.addEventListener\('close', function \(\) \{ if \(!dlg\.open\) quietRestartAlarm\(\); \}\);/);
  assert.match(app.slice(cleared, after), /quietRestartAlarm\(\);/, 'and a warning that no longer applies');
  // It no longer applies once the region is left or the session is over: by
  // a logout, or lost - which is how a restart that came true ends it.
  for (const over of ['teleport-finish', 'disconnected', 'session-lost']) {
    assert.equal(app.split("BeeTransport.on('" + over + "', clearRestartWarning);").length - 1, 1, over);
  }
});
