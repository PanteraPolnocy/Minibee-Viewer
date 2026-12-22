/**
 * Viewer preferences, persisted through BeeUtils' storage (the settings file
 * in the app data directory) between sessions.
 */
const BeeSettings = (function () {
  'use strict';

  const STORAGE_KEY = 'minibee-settings';

  const SCHEMA = {
    radarRange: { type: 'number', default: 96, min: 16, max: 256, step: 8 },
    radarAlerts: { type: 'boolean', default: true },
    // Two notes when the radar reports someone entering or leaving its range
    // (the reports themselves are radarAlerts). Off by default: in a busy
    // place people cross the range all the time.
    radarSound: { type: 'boolean', default: false },
    buddiesOnlineOnly: { type: 'boolean', default: false },
    destFeed: { type: 'string', default: 'mobile' },
    // Reconnect on an unexpected disconnect (on by default). The Rust core
    // keeps the credentials (obfuscated) and replays the login when asked.
    autoReconnect: { type: 'boolean', default: true },
    // Sit on the ground a couple of seconds after logging in (off by default).
    autoSitAfterLogin: { type: 'boolean', default: false },
    // When off (the default), info/warn diagnostics aren't kept in the in-memory
    // log - hard errors still are. (File logging lives separately, in Rust.)
    debugLogDiagnostics: { type: 'boolean', default: false },
    // Spatial voice (experimental). On by default: login joins nearby voice
    // listen-only (no microphone until the first unmute). Turning this off
    // hides the top-bar mic button entirely.
    voiceEnabled: { type: 'boolean', default: true },
    voiceVolume: { type: 'number', default: 80, min: 0, max: 100, step: 1 },
    // Microphone gain: 100 = as captured, up to 200% boost.
    voiceMicVolume: { type: 'number', default: 100, min: 0, max: 200, step: 5 },
    // Let the microphone itself go a moment after muting (the system's
    // recording indicator goes out, a Bluetooth headset leaves its call
    // mode) and open it again on unmute. On by default; off keeps it open
    // for the whole voice session, as before.
    voiceReleaseMic: { type: 'boolean', default: true },
    // Device ids; empty = system default. Labels resolve after the first
    // microphone grant (browser rule).
    voiceMicDevice: { type: 'string', default: '' },
    voiceOutputDevice: { type: 'string', default: '' },
    // Parcel music streaming. Off by default because of autoplay policy; volume 0-100.
    parcelMusicEnabled: { type: 'boolean', default: false },
    parcelMusicVolume: { type: 'number', default: 50, min: 0, max: 100, step: 1 },
    // IM transcripts as text files on disk, split by source. Off by default;
    // the first login asks once (chatLogsAsked remembers it was answered).
    chatLogsAvatars: { type: 'boolean', default: false },
    chatLogsGroups: { type: 'boolean', default: false },
    chatLogsLocal: { type: 'boolean', default: false },
    chatLogsAsked: { type: 'boolean', default: false },
    objectsRange: { type: 'number', default: 32 },
    objectsIncludeAttachments: { type: 'boolean', default: false },
    objectsIncludePhysical: { type: 'boolean', default: true },
    // The script editor's description panel under the signature line: the
    // chevron there toggles it, and the choice is kept between sessions.
    scriptDocsExpanded: { type: 'boolean', default: true },
    // Nearby chat: a slim list of the people on the radar beside the
    // transcript, on screens wide enough to fit it. Off by default.
    chatRadarPanel: { type: 'boolean', default: false },
    // A short sound for an incoming IM, unless that conversation is on
    // screen in a focused window. Group chats have their own switch, off by
    // default: a busy group would ding all day.
    imSound: { type: 'boolean', default: true },
    imSoundGroups: { type: 'boolean', default: false },
    // The alarm for a region about to restart: long and loud, with every
    // warning the region sends. On by default - staying means being logged
    // out, and the warning on screen helps nobody who is looking elsewhere.
    regionRestartSound: { type: 'boolean', default: true },
    // Ask the grid at login for the messages it kept while the account was
    // offline (on by default). The Rust core does the asking; it is told at
    // startup and on change, and a switch-on in mid-session fetches at once.
    imOfflineMessages: { type: 'boolean', default: true },
    // Data saver: the Rust core asks the sim for objects within 48 m instead
    // of 128 m and caps the object stream, which is what eats mobile data in
    // a busy region. Off by default; the core is told on startup and on change.
    dataSaver: { type: 'boolean', default: false },
    // The maturity bands search results (places, groups) and the Destination
    // Guide show: General only, General and Moderate (the default), or all
    // three. The Rust core applies it (query flags, feed filtering); it is
    // told at startup and on change. The first login asks once
    // (maturityAsked remembers it was answered).
    maturity: { type: 'string', default: 'moderate', choices: ['general', 'moderate', 'adult'] },
    maturityAsked: { type: 'boolean', default: false },
    // 'system' follows the device's light/dark preference (and tracks changes
    // to it); the other two are fixed.
    theme: { type: 'string', default: 'dark', choices: ['dark', 'light', 'system'] },
    // UI language: a code BeeI18n.languages() lists (one dictionary file per
    // language under lang/). English needs no file and is the default on
    // every device; a switch takes effect without a restart.
    language: { type: 'string', default: 'en', choices: ['en', 'ar', 'bg', 'bn', 'ca', 'cs', 'da', 'de', 'el', 'es', 'fi', 'fr', 'he', 'hi', 'hr', 'hu', 'id', 'it', 'ja', 'ko', 'nl', 'no', 'pl', 'pt', 'ro', 'ru', 'sl', 'sr', 'sv', 'th', 'tr', 'uk', 'vi', 'zh', 'en-x-pirate'] }
  };

  const OBJECTS_RANGE_CHOICES = [16, 32, 48, 64, 96, 128, 256, 384];

  const STATE_MAP = {
    radarRange: 'radarRange',
    radarAlerts: 'radarAlerts'
  };

  /** Current values, keyed by SCHEMA key. */
  let values: Record<string, any> = {};
  const listeners = new Set<(key: string, value: any) => void>();

  function coerce(key, raw) {
    const spec = SCHEMA[key];
    if (!spec) return undefined;
    if (key === 'objectsRange') {
      const n = parseInt(raw, 10);
      if (OBJECTS_RANGE_CHOICES.indexOf(n) !== -1) return n;
      return spec.default;
    }
    if (spec.type === 'boolean') return !!raw;
    if (spec.type === 'number') {
      const n = parseInt(raw, 10);
      if (!Number.isFinite(n)) return spec.default;
      let v = n;
      if (spec.min !== undefined) v = Math.max(spec.min, v);
      if (spec.max !== undefined) v = Math.min(spec.max, v);
      if (spec.step) v = Math.round(v / spec.step) * spec.step;
      return v;
    }
    const s = String(raw == null ? '' : raw).trim();
    if (spec.choices && spec.choices.indexOf(s) < 0) return spec.default;
    return s || spec.default;
  }

  function defaults() {
    const out = {};
    Object.keys(SCHEMA).forEach(function (key) {
      out[key] = SCHEMA[key].default;
    });
    return out;
  }

  function loadRaw() {
    const raw = BeeUtils.storageGet(STORAGE_KEY, null);
    return raw && typeof raw === 'object' ? raw : {};
  }

  function save() {
    BeeUtils.storageSet(STORAGE_KEY, values);
  }

  function applyStatePatch() {
    const patch = {};
    Object.keys(STATE_MAP).forEach(function (key) {
      patch[STATE_MAP[key]] = values[key];
    });
    if (Object.keys(patch).length) BeeState.patch(patch);
  }

  // The device's own preference, as the 'system' theme reads it. Absent
  // matchMedia (or a query that throws) counts as dark, the viewer's default.
  function systemMediaQuery() {
    try {
      return (typeof window !== 'undefined' && typeof window.matchMedia === 'function')
        ? window.matchMedia('(prefers-color-scheme: dark)')
        : null;
    } catch (_e) { return null; }
  }

  function systemPrefersDark() {
    const mq = systemMediaQuery();
    return mq ? !!mq.matches : true;
  }

  /** The theme actually painted: 'dark' or 'light', with 'system' resolved. */
  function effectiveTheme(theme) {
    if (theme === 'light') return 'light';
    if (theme === 'system') return systemPrefersDark() ? 'dark' : 'light';
    return 'dark';
  }

  // While the theme is 'system', a flip of the device preference repaints at
  // once; the listener is attached the first time it is needed and stays.
  let systemWatchArmed = false;
  function watchSystemTheme() {
    if (systemWatchArmed) return;
    const mq = systemMediaQuery();
    if (!mq) return;
    const onFlip = function () {
      if (values.theme === 'system') applyTheme('system');
    };
    if (typeof mq.addEventListener === 'function') mq.addEventListener('change', onFlip);
    else if (typeof mq.addListener === 'function') mq.addListener(onFlip);
    else return;
    systemWatchArmed = true;
  }

  function applyTheme(theme) {
    if (theme === 'system') watchSystemTheme();
    const value = effectiveTheme(theme);
    document.documentElement.setAttribute('data-theme', value);
    const meta = document.querySelector('meta[name="theme-color"]');
    if (meta) meta.setAttribute('content', value === 'light' ? '#faf7f2' : '#16120c');
    const sun = document.getElementById('theme-icon-sun');
    const moon = document.getElementById('theme-icon-moon');
    const btn = document.getElementById('btn-theme');
    if (sun) sun.hidden = value !== 'light';
    if (moon) moon.hidden = value === 'light';
    if (btn) {
      btn.title = value === 'light'
        ? BeeI18n.t('topbar.switchToDark')
        : BeeI18n.t('topbar.switchToLight');
      btn.setAttribute('aria-label', btn.title);
    }
  }

  function init() {
    const stored = loadRaw();
    values = defaults();
    Object.keys(SCHEMA).forEach(function (key) {
      if (stored[key] !== undefined) values[key] = coerce(key, stored[key]);
    });
    save();
    applyStatePatch();
    applyTheme(values.theme);
  }

  function get(key) {
    if (values[key] === undefined) return SCHEMA[key] ? SCHEMA[key].default : undefined;
    return values[key];
  }

  function set(key, value) {
    if (!SCHEMA[key]) return;
    values[key] = coerce(key, value);
    save();
    if (key === 'theme') applyTheme(values[key]);
    if (STATE_MAP[key]) {
      BeeState.patch({ [STATE_MAP[key]]: values[key] });
    }
    listeners.forEach(function (fn) {
      try {
        fn(key, values[key]);
      } catch (err) {
        if (typeof console !== 'undefined') console.error('settings listener error (' + key + '):', err);
      }
    });
  }

  function onChange(fn) {
    listeners.add(fn);
    return function () { listeners.delete(fn); };
  }

  return {
    init: init,
    get: get,
    set: set,
    onChange: onChange,
    applyTheme: applyTheme,
    effectiveTheme: function () { return effectiveTheme(get('theme')); },
    // The top-bar button flips whatever is on screen, so from 'system' it
    // lands on the explicit opposite of the device's current preference.
    toggleTheme: function () {
      set('theme', effectiveTheme(get('theme')) === 'light' ? 'dark' : 'light');
    },
    SCHEMA: SCHEMA
  };
})();
