/**
 * The viewer's sounds: a short ding for a new IM the user is not looking at,
 * two notes for somebody crossing the radar's alert range, and a long, loud
 * alarm for a region that is about to restart.
 *
 * Synthesised through Web Audio (no asset to ship, same in every shell).
 * Which messages deserve a sound at all is one rule, wantsSound(), that the
 * Android bridge shares: it counts those for the shell's message notification,
 * the one alert that still reaches a phone with the screen off, where a
 * WebView sound may not. The ding itself stays quiet while that conversation
 * is on screen in a focused window, and - under the Android shell - while the
 * page is hidden, since the notification takes over there (both at once would
 * alert twice).
 *
 * Settings: imSound (private threads), imSoundGroups (group and conference
 * chats), radarSound (the radar's range reports), regionRestartSound (the
 * restart alarm), all read live so a change in the Settings tab applies at
 * once.
 */
const BeeSounds = (function () {
  'use strict';

  // A burst of messages (a group waking up) is one ding, not a carillon.
  const DING_INTERVAL_MS = 1500;
  // The same for the radar: a party teleporting in together is one sound.
  const RADAR_INTERVAL_MS = 1500;
  // The restart alarm at the output. The dings peak at 0.12; this is the one
  // sound that has to carry across a room.
  const ALARM_LEVEL = 0.6;
  // One alarm at a time, however often the region repeats its warning: the
  // next may begin once this one has run its length and this rest on top.
  const ALARM_REST_MS = 1000;

  let ctx = null;
  let armed = false;
  let lastDing = 0;
  let lastRadar = 0;
  // The alarm in progress ({ out, oscs }), kept so that it can be cut short,
  // and the moment before which another would sound over it.
  let alarm = null;
  let alarmUntil = 0;

  function context() {
    if (ctx) return ctx;
    const Ctx = window.AudioContext || (window as any).webkitAudioContext;
    if (!Ctx) return null;
    ctx = new Ctx();
    return ctx;
  }

  // Autoplay policy can hold a context in 'suspended' until a gesture lands
  // somewhere on the page (see voice.ts): ask now, and again on the first
  // pointer or key. Re-armed after each gesture in case the engine suspends
  // the context again later.
  function unlock(c) {
    if (c.state !== 'suspended') return;
    try { c.resume().catch(function () {}); } catch (_e) { /* no promise on this engine */ }
    if (armed) return;
    armed = true;
    const resume = function () {
      document.removeEventListener('pointerdown', resume);
      document.removeEventListener('keydown', resume);
      armed = false;
      if (ctx && ctx.state === 'suspended') {
        try { ctx.resume().catch(function () {}); } catch (_e) { /* as above */ }
      }
    };
    document.addEventListener('pointerdown', resume, { once: true });
    document.addEventListener('keydown', resume, { once: true });
  }

  // One note: a sine at `freq` from `at` for `dur` seconds, with a quick
  // attack and an exponential tail so it rings instead of clicking.
  function note(c, freq, at, dur) {
    const osc = c.createOscillator();
    const gain = c.createGain();
    osc.type = 'sine';
    osc.frequency.setValueAtTime(freq, at);
    gain.gain.setValueAtTime(0.0001, at);
    gain.gain.linearRampToValueAtTime(0.12, at + 0.01);
    gain.gain.exponentialRampToValueAtTime(0.0001, at + dur);
    osc.connect(gain);
    gain.connect(c.destination);
    osc.start(at);
    osc.stop(at + dur + 0.02);
    osc.onended = function () {
      try { osc.disconnect(); gain.disconnect(); } catch (_e) { /* already gone */ }
    };
  }

  // The ding: B5 then E6, about a quarter of a second in all. Everything is
  // best-effort - no audio device, a blocked context, a missing API - the
  // message still shows.
  function playImDing() {
    try {
      const now = Date.now();
      if (now - lastDing < DING_INTERVAL_MS) return;
      lastDing = now;
      const c = context();
      if (!c) return;
      unlock(c);
      const t0 = c.currentTime;
      note(c, 988, t0, 0.09);
      note(c, 1319, t0 + 0.09, 0.14);
    } catch (_e) { /* silent */ }
  }

  // Somebody crossed the radar's alert range: C5 up to G5 for an arrival, the
  // same two notes coming down for a departure. Lower than the IM ding and a
  // wider step, so the two are not mistaken for each other. Which crossings
  // are reported at all is the core's business (its "radar" chat lines); this
  // only gives a reported one a sound.
  function playRadarAlert(event) {
    try {
      const now = Date.now();
      if (now - lastRadar < RADAR_INTERVAL_MS) return;
      lastRadar = now;
      const c = context();
      if (!c) return;
      unlock(c);
      const t0 = c.currentTime;
      const leaving = event === 'leave';
      note(c, leaving ? 784 : 523, t0, 0.09);
      note(c, leaving ? 523 : 784, t0 + 0.09, 0.14);
    } catch (_e) { /* silent */ }
  }

  // The restart alarm as a score: tones of { from, to, at, dur } - a pitch in
  // hertz, held or slid to another, a start and a length in seconds. Four
  // falling calls, A5 to D5, then one long slide down two octaves: something
  // winding down. A little over five seconds in all.
  function restartScore() {
    const tones = [];
    for (let i = 0; i < 4; i++) {
      const at = i * 0.8;
      tones.push({ from: 880, to: 880, at: at, dur: 0.28 });
      tones.push({ from: 587.33, to: 587.33, at: at + 0.3, dur: 0.42 });
    }
    tones.push({ from: 880, to: 220, at: 3.2, dur: 1.9 });
    return tones;
  }

  // One voice of an alarm tone: held at its level and let go quickly, where a
  // ding rings off; a slide fades over its second half instead.
  function alarmVoice(c, out, wave, level, from, to, at, dur) {
    const osc = c.createOscillator();
    const gain = c.createGain();
    const end = at + dur;
    osc.type = wave;
    osc.frequency.setValueAtTime(from, at);
    if (to !== from) osc.frequency.exponentialRampToValueAtTime(to, end);
    gain.gain.setValueAtTime(0.0001, at);
    gain.gain.linearRampToValueAtTime(level, at + 0.02);
    gain.gain.setValueAtTime(level, to !== from ? at + dur / 2 : end - 0.06);
    gain.gain.linearRampToValueAtTime(0.0001, end);
    osc.connect(gain);
    gain.connect(out);
    osc.start(at);
    osc.stop(end + 0.02);
    return { osc: osc, gain: gain };
  }

  // The region is about to restart: the alarm, once per warning the region
  // sends, unless one is still sounding. Each tone is a triangle with a
  // quieter sine an octave above - full and clear, without a buzzer's rasp.
  // It plays whatever is on screen and however the page is shown: nothing
  // else brings this news to somebody who is not looking.
  function playRestartAlarm() {
    try {
      if (!BeeSettings.get('regionRestartSound')) return;
      const now = Date.now();
      if (now < alarmUntil) return;
      const c = context();
      if (!c) return;
      unlock(c);
      const t0 = c.currentTime + 0.03;
      const out = c.createGain();
      out.gain.setValueAtTime(ALARM_LEVEL, c.currentTime);
      out.connect(c.destination);
      const voices = [];
      let length = 0;
      restartScore().forEach(function (tone) {
        voices.push(alarmVoice(c, out, 'triangle', 0.8, tone.from, tone.to, t0 + tone.at, tone.dur));
        voices.push(alarmVoice(c, out, 'sine', 0.25, tone.from * 2, tone.to * 2, t0 + tone.at, tone.dur));
        length = Math.max(length, tone.at + tone.dur);
      });
      const mine = { out: out, oscs: voices.map(function (v) { return v.osc; }) };
      let sounding = voices.length;
      voices.forEach(function (v) {
        v.osc.onended = function () {
          try { v.osc.disconnect(); v.gain.disconnect(); } catch (_e) { /* already gone */ }
          sounding -= 1;
          if (sounding > 0) return;
          try { out.disconnect(); } catch (_e) { /* already gone */ }
          if (alarm === mine) alarm = null;
        };
      });
      alarm = mine;
      alarmUntil = now + Math.round(length * 1000) + ALARM_REST_MS;
    } catch (_e) { /* silent */ }
  }

  // The warning was answered, or no longer applies: the alarm fades out in a
  // blink instead of ringing on, and the next warning may sound at once.
  function stopRestartAlarm() {
    const a = alarm;
    alarm = null;
    alarmUntil = 0;
    if (!a || !ctx) return;
    try {
      const now = ctx.currentTime;
      a.out.gain.cancelScheduledValues(now);
      a.out.gain.setValueAtTime(ALARM_LEVEL, now);
      a.out.gain.linearRampToValueAtTime(0.0001, now + 0.08);
      a.oscs.forEach(function (osc) {
        try { osc.stop(now + 0.1); } catch (_e) { /* ended already */ }
      });
      // A context still waiting for a gesture would play that fade-out late.
      if (ctx.state !== 'running') a.out.disconnect();
    } catch (_e) { /* silent */ }
  }

  // Whether a message deserves a sound at all, regardless of what is on
  // screen: incoming, live (not a history line), non-empty, in an unmuted
  // conversation whose kind the settings allow. A group or conference chat
  // follows imSoundGroups, a private thread imSound.
  function wantsSound(sessionId, msg) {
    try {
      if (!msg || msg.outgoing || msg.history) return false;
      if (!String(msg.text || '').trim()) return false;
      const session = ((BeeState.get() || {}).imSessions || {})[sessionId];
      if (!session || session.muted) return false;
      const isGroup = session.type === 'group' || session.type === 'conference';
      return !!BeeSettings.get(isGroup ? 'imSoundGroups' : 'imSound');
    } catch (_e) {
      return false;
    }
  }

  // The conversation is in front of the user right now: the IM tab, that
  // thread, the page visible, the window focused.
  function onScreen(sessionId) {
    const s = BeeState.get();
    return s.activeTab === 'im' && s.activeImSession === sessionId &&
      document.visibilityState === 'visible' && document.hasFocus();
  }

  function init() {
    BeeState.on('im', function (data) {
      if (!data || !wantsSound(data.sessionId, data.message)) return;
      if (onScreen(data.sessionId)) return;
      // Hidden page under the Android shell: ConnectionService alerts through
      // its message notification instead (android-bridge.ts counts the alert).
      if (window.MinibeeAndroid && document.visibilityState !== 'visible') return;
      playImDing();
    });
    // The radar's range reports arrive as nearby chat lines of their own kind.
    BeeState.on('chat', function (msg) {
      if (!msg || msg.kind !== 'radar' || !msg.radar) return;
      if (msg.radar.event !== 'enter' && msg.radar.event !== 'leave') return;
      if (!BeeSettings.get('radarSound')) return;
      playRadarAlert(msg.radar.event);
    });
    // Switching the radar sound on plays it once: this is what it sounds
    // like, and the switch being a gesture, the audio is awake for the first
    // report.
    BeeSettings.onChange(function (key, value) {
      if (key === 'radarSound' && value) playRadarAlert('enter');
      // The alarm the same way, and switching it off silences one that sounds.
      if (key === 'regionRestartSound') {
        if (value) playRestartAlarm();
        else stopRestartAlarm();
      }
    });
  }

  return {
    init: init,
    playImDing: playImDing,
    playRadarAlert: playRadarAlert,
    playRestartAlarm: playRestartAlarm,
    stopRestartAlarm: stopRestartAlarm,
    wantsSound: wantsSound
  };
})();

window.BeeSounds = BeeSounds;
