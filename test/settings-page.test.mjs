// The preferences page (src/js/ui/settings.ts): which settings it carries and
// where, what a category and a search show, and the controls it builds. The
// first test is the one that matters most: the page was rearranged into
// categories, and no setting may get lost on the way.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { loadBeeModule, englishOnlyI18n } from './load-module.mjs';

const SRC = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src');

// Every setting a person can change on the page. A setting added to the page
// is added here; one taken off it has to be taken off here on purpose.
const ON_THE_PAGE = [
  'autoReconnect', 'autoSitAfterLogin', 'buddiesOnlineOnly', 'chatLogsAvatars', 'chatLogsGroups',
  'chatLogsLocal', 'chatRadarPanel', 'dataSaver', 'destFeed', 'imOfflineMessages', 'imSound',
  'imSoundGroups', 'language', 'maturity', 'objectsIncludeAttachments', 'objectsIncludePhysical',
  'objectsRange', 'parcelMusicEnabled', 'parcelMusicVolume', 'radarAlerts', 'radarRange',
  'radarSound', 'regionRestartSound', 'theme', 'voiceEnabled', 'voiceMicDevice', 'voiceMicVolume',
  'voiceOutputDevice', 'voiceReleaseMic', 'voiceVolume'
];
// What the viewer stores without a control here: the two first-login answers,
// a panel the script editor folds itself, and the diagnostics flag.
const OFF_THE_PAGE = ['chatLogsAsked', 'debugLogDiagnostics', 'maturityAsked', 'scriptDocsExpanded'];

// A small dictionary of its own for the search tests, so they do not hang on
// the English wording: everything else reads as its key.
const WORDS = {
  'settings.catAudio': 'G\u0142os i muzyka',
  'settings.catGeneral': 'General',
  'settings.sectionVoice': 'Voice',
  'settings.sectionParcelMusic': 'Parcel music',
  'settings.sectionRadar': 'Radar',
  'settings.volume': 'Volume',
  'settings.voiceMicVolume': 'Microphone volume',
  'settings.radarSound': 'D\u017awi\u0119k alert\u00f3w',
  'settings.chatRadarPanel': 'Nearby people beside the chat',
  'settings.theme': 'Theme',
  'settings.themeDark': 'Dark',
  'settings.themeLight': 'Light',
  'settings.themeSystem': 'System',
  'common.search': 'Search'
};

function fixedWords() {
  const i18n = englishOnlyI18n();
  const t = (key, params) => (key in WORDS
    ? WORDS[key]
    : key + (params && params.value !== undefined ? ' ' + params.value : ''));
  const listeners = [];
  return Object.assign(i18n, {
    t,
    onChange: (fn) => { listeners.push(fn); return () => {}; },
    switchLanguage: () => listeners.forEach((fn) => fn())
  });
}

// As much of a document as the page's code touches.
class FakeNode {
  constructor(tag, doc) {
    this.tagName = String(tag || '').toUpperCase();
    this.doc = doc;
    this.children = [];
    this.parent = null;
    this.listeners = {};
    this.dataset = {};
    this.attributes = {};
    this.className = '';
    this.own = '';
    this.id = '';
    this.type = '';
    this.value = '';
    this.checked = false;
    this.hidden = false;
    this.disabled = false;
    this.scrollTop = 0;
    const node = this;
    const names = () => node.className.split(/\s+/).filter(Boolean);
    this.classList = {
      contains: (name) => names().includes(name),
      add: (name) => { if (!names().includes(name)) node.className = names().concat(name).join(' '); },
      toggle: (name, on) => {
        const want = on === undefined ? !names().includes(name) : !!on;
        node.className = names().filter((c) => c !== name).concat(want ? [name] : []).join(' ');
      }
    };
  }
  get textContent() {
    return this.children.length ? this.children.map((c) => c.textContent).join('') : this.own;
  }
  set textContent(value) { this.clear(); this.own = String(value); }
  set innerHTML(_value) { this.clear(); this.own = ''; }
  clear() {
    this.children.forEach((c) => { c.parent = null; });
    this.children = [];
  }
  get firstChild() { return this.children[0] || null; }
  get options() { return this.children.filter((c) => c.tagName === 'OPTION'); }
  appendChild(child) { child.parent = this; this.children.push(child); return child; }
  insertBefore(child, before) {
    const at = before ? this.children.indexOf(before) : -1;
    child.parent = this;
    if (at < 0) this.children.push(child); else this.children.splice(at, 0, child);
    return child;
  }
  removeChild(child) {
    this.children = this.children.filter((c) => c !== child);
    child.parent = null;
    return child;
  }
  contains(other) {
    for (let n = other; n; n = n.parent) if (n === this) return true;
    return false;
  }
  addEventListener(type, fn) { (this.listeners[type] = this.listeners[type] || []).push(fn); }
  setAttribute(name, value) { this.attributes[name] = String(value); }
  removeAttribute(name) { delete this.attributes[name]; }
  getAttribute(name) { return name in this.attributes ? this.attributes[name] : null; }
  focus() { this.doc.activeElement = this; }
  fire(type) { (this.listeners[type] || []).forEach((fn) => fn({ target: this, preventDefault() {} })); }
  click() { this.fire('click'); }
  descendants() { return this.children.flatMap((c) => [c, ...c.descendants()]); }
}

// The page as the markup gives it, the real BeeSettings behind it, and the
// module under test built on both.
function boot(stored = {}, i18n = fixedWords()) {
  const doc = { activeElement: null };
  const fixed = {};
  const byId = (id) => {
    for (const root of Object.values(fixed)) {
      if (root.id === id) return root;
      const inside = root.descendants().find((n) => n.id === id);
      if (inside) return inside;
    }
    fixed[id] = new FakeNode(id === 'settings-cat-select' ? 'select' : 'div', doc);
    fixed[id].id = id;
    return fixed[id];
  };
  Object.assign(doc, {
    getElementById: byId,
    createElement: (tag) => new FakeNode(tag, doc),
    querySelectorAll: (selector) => {
      const name = selector.replace(/^\./, '');
      return Object.values(fixed).flatMap((root) => [root, ...root.descendants()])
        .filter((n) => n.classList.contains(name));
    },
    querySelector: () => null,
    documentElement: { setAttribute: () => {} }
  });
  const saved = { value: null };
  const BeeSettings = loadBeeModule('js/settings.ts', 'BeeSettings', {
    window: { matchMedia: () => ({ matches: true, addEventListener: () => {} }) },
    document: doc,
    BeeUtils: { storageGet: () => stored, storageSet: (_key, value) => { saved.value = Object.assign({}, value); } },
    BeeState: { patch: () => {} },
    BeeI18n: i18n
  });
  BeeSettings.init();
  const ui = loadBeeModule('js/ui/settings.ts', 'BeeSettingsUI', {
    window: { setInterval: () => 0, clearInterval: () => {} },
    document: doc,
    BeeSettings,
    BeeI18n: i18n,
    BeeLogReader: { onDeleted: () => {} }
  });
  ui.init();
  const control = (key) => byId('set-' + key);
  const rowOf = (key) => control(key).parent.tagName === 'LABEL' ? control(key).parent : (function up(n) {
    return n.classList.contains('settings-control') ? n : up(n.parent);
  })(control(key));
  const sectionOf = (key) => (function up(n) {
    return n.classList.contains('settings-group') ? n : up(n.parent);
  })(control(key));
  const onPage = () => ON_THE_PAGE.filter((key) => !rowOf(key).hidden && !sectionOf(key).hidden);
  return { ui, doc, byId, BeeSettings, saved, control, rowOf, sectionOf, onPage, i18n };
}

const pageKeys = (ui) => ui.layout().flatMap((cat) => cat.sections.flatMap((s) => s.keys));

test('no setting was lost: the page carries each of them exactly once', () => {
  const { ui } = boot();
  const keys = pageKeys(ui);
  assert.equal(new Set(keys).size, keys.length, 'no setting is on the page twice');
  assert.deepEqual(keys.slice().sort(), ON_THE_PAGE.slice().sort());
  assert.equal(keys.length, 30);
});

test('each control is a setting the viewer keeps, and what it keeps without one is a short known list', () => {
  const { ui, BeeSettings } = boot();
  const keys = pageKeys(ui);
  keys.forEach((key) => assert.ok(BeeSettings.SCHEMA[key], key + ' is in the schema'));
  const without = Object.keys(BeeSettings.SCHEMA).filter((key) => !keys.includes(key)).sort();
  assert.deepEqual(without, OFF_THE_PAGE);
});

test('the categories and sections all have a name in the dictionary, and none is empty', () => {
  const ui = loadBeeModule('js/ui/settings.ts', 'BeeSettingsUI', {});
  const plan = ui.layout();
  assert.deepEqual(plan.map((cat) => cat.id), ['general', 'chat', 'people', 'world', 'audio']);
  plan.forEach((cat) => {
    assert.doesNotMatch(cat.label, /^settings\./, cat.id + ' has its wording');
    assert.ok(cat.sections.length > 0, cat.id + ' holds sections');
    cat.sections.forEach((section) => {
      assert.doesNotMatch(section.title, /^settings\./, 'a section of ' + cat.id + ' has its wording');
      assert.ok(section.keys.length > 0, section.title + ' holds settings');
    });
  });
  assert.equal(plan.reduce((n, cat) => n + cat.sections.length, 0), 14, 'the fourteen sections of before');
});

test('a category shows its own settings and no other', () => {
  const { ui } = boot();
  assert.deepEqual(ui.visibleKeys('', 'people'), ['radarRange', 'radarAlerts', 'radarSound', 'buddiesOnlineOnly']);
  assert.deepEqual(ui.visibleKeys('   ', 'general'),
    ['language', 'theme', 'autoReconnect', 'dataSaver', 'regionRestartSound', 'autoSitAfterLogin'],
    'blanks are no search');
  const all = ui.layout().flatMap((cat) => ui.visibleKeys('', cat.id));
  assert.deepEqual(all, pageKeys(ui), 'the categories together are the whole page, in page order');
  assert.deepEqual(ui.visibleKeys('', 'nowhere'), []);
});

test('a search looks through every category: labels, sections, categories and fixed choices', () => {
  const { ui } = boot();
  // By label, whatever category is in view.
  assert.deepEqual(ui.visibleKeys('volume', 'general'), ['voiceVolume', 'voiceMicVolume', 'parcelMusicVolume']);
  assert.deepEqual(ui.visibleKeys('VOLUME', 'chat'), ['voiceVolume', 'voiceMicVolume', 'parcelMusicVolume']);
  // Every word has to be there, in any order.
  assert.deepEqual(ui.visibleKeys('microphone volume', 'general'), ['voiceMicVolume']);
  assert.deepEqual(ui.visibleKeys('  volume   microphone ', 'general'), ['voiceMicVolume']);
  assert.deepEqual(ui.visibleKeys('volume parcel', 'general'), ['parcelMusicVolume'], 'label and section together');
  // By section and by category.
  assert.deepEqual(ui.visibleKeys('radar', 'general'), ['radarRange', 'radarAlerts', 'radarSound']);
  assert.deepEqual(ui.visibleKeys('muzyka', 'general'), ui.visibleKeys('', 'audio'));
  // By one of the choices of a fixed list.
  assert.deepEqual(ui.visibleKeys('dark', 'audio'), ['theme']);
  // Nothing fits.
  assert.deepEqual(ui.visibleKeys('zzzz', 'general'), []);
  assert.deepEqual(ui.visibleKeys('volume zzzz', 'general'), []);
});

test('accents and letter case do not stand in the way of a search', () => {
  const { ui } = boot();
  assert.equal(ui.fold('D\u0179WI\u0118K'), 'dzwiek');
  assert.equal(ui.fold('G\u0142os'), 'glos');
  assert.equal(ui.fold('Stra\u00dfe'), 'strasse');
  assert.equal(ui.fold('\u00c6r\u00f8'), 'aero');
  assert.equal(ui.fold('\u0152uvre'), 'oeuvre');
  assert.equal(ui.fold('\u0110or\u0111e'), 'dorde');
  assert.equal(ui.fold('\u0130stanbul \u0131s\u0131'), 'istanbul isi');
  assert.equal(ui.fold(null), '');
  assert.equal(ui.fold(undefined), '');
  // Typed plain, written with accents - and the other way round.
  assert.deepEqual(ui.visibleKeys('dzwiek alertow', 'general'), ['radarSound']);
  assert.deepEqual(ui.visibleKeys('D\u0179WI\u0118K', 'general'), ['radarSound']);
  assert.deepEqual(ui.visibleKeys('glos', 'general'), ui.visibleKeys('', 'audio'));
  assert.deepEqual(ui.visibleKeys('m\u00edcrophone', 'general'), ['voiceMicVolume']);
});

test('the page is built once with every control, and shows the first category', () => {
  const { byId, control, onPage, ui } = boot();
  ON_THE_PAGE.forEach((key) => assert.equal(control(key).id, 'set-' + key));
  assert.equal(byId('settings-controls').children.length, 14, 'a section for each of the fourteen');
  assert.deepEqual(onPage(), ui.visibleKeys('', 'general').slice().sort());
  const rail = byId('settings-cats').children;
  assert.deepEqual(rail.map((b) => b.dataset.settingsCat), ['general', 'chat', 'people', 'world', 'audio']);
  assert.deepEqual(rail.map((b) => b.attributes['aria-current'] || ''), ['true', '', '', '', '']);
  const select = byId('settings-cat-select');
  assert.deepEqual(select.options.map((o) => o.value), ['general', 'chat', 'people', 'world', 'audio']);
  assert.equal(select.value, 'general');
  assert.equal(byId('settings-search-none').hidden, true);
});

test('the restart alarm has its switch with the connection settings, on from the start', () => {
  const { control, rowOf, sectionOf, BeeSettings, saved } = boot();
  const sw = control('regionRestartSound');
  assert.equal(sw.attributes.role, 'switch');
  assert.equal(sw.checked, true);
  assert.equal(sw.disabled, false);
  assert.equal(sectionOf('regionRestartSound'), sectionOf('autoReconnect'));
  // The stand-in dictionary reads a label back as its key.
  assert.equal(rowOf('regionRestartSound').textContent, 'settings.regionRestartSound');
  sw.checked = false;
  sw.fire('change');
  assert.equal(BeeSettings.get('regionRestartSound'), false);
  assert.equal(saved.value.regionRestartSound, false);
});

test('a switch, a list and a slider each write through to the settings', () => {
  const { control, BeeSettings, saved, rowOf } = boot();
  const sw = control('dataSaver');
  assert.equal(sw.type, 'checkbox');
  assert.equal(sw.attributes.role, 'switch');
  assert.equal(rowOf('dataSaver').tagName, 'LABEL', 'the whole row is the label of its switch');
  assert.equal(rowOf('dataSaver').attributes.for, 'set-dataSaver');
  assert.equal(sw.checked, false);
  sw.checked = true;
  sw.fire('change');
  assert.equal(BeeSettings.get('dataSaver'), true);
  assert.equal(saved.value.dataSaver, true);

  const list = control('theme');
  assert.deepEqual(list.options.map((o) => [o.value, o.textContent]),
    [['dark', 'Dark'], ['light', 'Light'], ['system', 'System']]);
  assert.equal(list.value, 'dark');
  list.value = 'light';
  list.fire('change');
  assert.equal(BeeSettings.get('theme'), 'light');

  const slider = control('radarRange');
  assert.equal(slider.type, 'range');
  assert.deepEqual([slider.min, slider.max, slider.step, slider.value], ['16', '256', '8', '96']);
  slider.value = '128';
  slider.fire('input');
  assert.equal(BeeSettings.get('radarRange'), 128);
  assert.equal(rowOf('radarRange').descendants().find((n) => n.classList.contains('settings-control__value')).textContent,
    'units.metres 128');
});

test('a change made elsewhere shows in the control here', () => {
  const { control, BeeSettings } = boot();
  BeeSettings.set('imSound', false);
  assert.equal(control('imSound').checked, false);
  BeeSettings.set('voiceVolume', 35);
  assert.equal(control('voiceVolume').value, '35');
  BeeSettings.set('theme', 'system');
  assert.equal(control('theme').value, 'system');
});

test('the radar sound waits for the alerts, and keeps its own value meanwhile', () => {
  const { control, rowOf, BeeSettings } = boot({ radarAlerts: true, radarSound: true });
  assert.equal(control('radarSound').disabled, false);
  assert.equal(rowOf('radarSound').classList.contains('settings-control--off'), false);
  BeeSettings.set('radarAlerts', false);
  assert.equal(control('radarSound').disabled, true);
  assert.equal(rowOf('radarSound').classList.contains('settings-control--off'), true);
  assert.equal(control('radarSound').checked, true);
  assert.equal(BeeSettings.get('radarSound'), true);
  BeeSettings.set('radarAlerts', true);
  assert.equal(control('radarSound').disabled, false);
  // Nothing else on the page is greyed out by another setting.
  const off = boot({ radarAlerts: false, imSound: false, voiceEnabled: false, parcelMusicEnabled: false });
  assert.deepEqual(ON_THE_PAGE.filter((key) => off.control(key).disabled), ['radarSound']);
});

test('choosing a category shows it, from the top, on the rail and in the select alike', () => {
  const { byId, onPage, ui } = boot();
  const pane = byId('settings-pane-prefs');
  pane.scrollTop = 300;
  byId('settings-cats').children[4].click();
  assert.deepEqual(onPage(), ui.visibleKeys('', 'audio').slice().sort());
  assert.equal(pane.scrollTop, 0);
  assert.deepEqual(byId('settings-cats').children.map((b) => b.classList.contains('settings-cat--active')),
    [false, false, false, false, true]);
  assert.equal(byId('settings-cat-select').value, 'audio');
  // The select of the narrow layout does the same.
  const select = byId('settings-cat-select');
  select.value = 'chat';
  select.fire('change');
  assert.deepEqual(onPage(), ui.visibleKeys('', 'chat').slice().sort());
  assert.deepEqual(byId('settings-cats').children.map((b) => b.attributes['aria-current'] || ''),
    ['', 'true', '', '', '']);
  // A value that names no category leaves the page where it is.
  select.value = 'nowhere';
  select.fire('change');
  assert.deepEqual(onPage(), ui.visibleKeys('', 'chat').slice().sort());
});

test('typing in the search field shows the matches of every category, and a category ends the search', () => {
  const { byId, onPage, sectionOf } = boot();
  const search = byId('settings-search');
  const select = byId('settings-cat-select');
  search.value = 'Volume';
  search.fire('input');
  assert.deepEqual(onPage(), ['parcelMusicVolume', 'voiceMicVolume', 'voiceVolume']);
  assert.equal(sectionOf('theme').hidden, true, 'a section with no match is not shown');
  assert.equal(sectionOf('voiceVolume').hidden, false);
  // No category is in view while a search is on.
  assert.deepEqual(byId('settings-cats').children.map((b) => b.classList.contains('settings-cat--active')),
    [false, false, false, false, false]);
  assert.deepEqual(select.options.map((o) => [o.value, o.textContent])[0], ['', 'Search']);
  assert.equal(select.value, '');
  assert.equal(byId('settings-search-none').hidden, true);

  search.value = 'zzzz';
  search.fire('input');
  assert.deepEqual(onPage(), []);
  assert.equal(byId('settings-search-none').hidden, false, 'and says so when nothing fits');

  byId('settings-cats').children[0].click();
  assert.equal(search.value, '', 'the field is emptied');
  assert.equal(byId('settings-search-none').hidden, true);
  assert.equal(select.options.length, 5, 'the search entry of the select is gone again');
  assert.equal(select.value, 'general');
  assert.equal(onPage().length, 6);

  // Emptying the field by hand goes back to the category that was in view.
  search.value = 'radar';
  search.fire('input');
  search.value = '';
  search.fire('input');
  assert.equal(select.value, 'general');
  assert.equal(onPage().length, 6);
});

test('a rebuild keeps the category, the search and the focus', () => {
  const { ui, byId, doc, control, onPage, i18n } = boot();
  byId('settings-cats').children[2].click();
  control('radarAlerts').focus();
  ui.activate();
  assert.equal(doc.activeElement, control('radarAlerts'), 'the same control has the focus, built anew');
  assert.deepEqual(onPage(), ['buddiesOnlineOnly', 'radarAlerts', 'radarRange', 'radarSound']);
  // Another language rebuilds too; a search stays as it was.
  const search = byId('settings-search');
  search.value = 'volume';
  search.fire('input');
  control('voiceVolume').focus();
  i18n.switchLanguage();
  assert.equal(doc.activeElement, control('voiceVolume'));
  assert.deepEqual(onPage(), ['parcelMusicVolume', 'voiceMicVolume', 'voiceVolume']);
  // And the focus on a category button survives its rail being rebuilt.
  byId('settings-cats').children[3].click();
  byId('settings-cats').children[3].focus();
  i18n.switchLanguage();
  assert.equal(doc.activeElement, byId('settings-cats').children[3]);
  assert.equal(doc.activeElement.dataset.settingsCat, 'world');
});

test('the markup has the places the page code fills', () => {
  const html = fs.readFileSync(path.join(SRC, 'index.html'), 'utf8');
  const pane = html.slice(html.indexOf('id="settings-pane-prefs"'), html.indexOf('id="settings-pane-about"'));
  ['settings-search', 'settings-cat-select', 'settings-cats', 'settings-controls', 'settings-search-none']
    .forEach((id) => assert.ok(pane.includes('id="' + id + '"'), id + ' is in the preferences pane'));
  assert.match(pane, /<input type="search" id="settings-search"[^>]*data-i18n-placeholder="settings\.search"/);
  assert.match(pane, /<select id="settings-cat-select"[^>]*data-i18n-aria-label="settings\.category"/);
  assert.match(pane, /id="settings-search-none"[^>]*data-i18n="settings\.searchNone"[^>]*hidden/);
  assert.match(pane, /data-i18n="settings\.note"/, 'the note about changes applying at once stays');
});
