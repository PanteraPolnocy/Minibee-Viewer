// Tests for src/js/i18n.ts (BeeI18n): lookups through the chosen language
// and the English file, plural forms, placeholder escaping, the lines the
// core writes, and what load() does when a file is not there.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule } from './load-module.mjs';

const escapeHtml = (s) => String(s == null ? '' : s)
  .replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;').replace(/'/g, '&#39;');

const EN = {
  'chat.joined': '<strong>{name}</strong> joined',
  'common.cancel': 'Cancel',
  'friends.offered': '{name} offered a friendship card.',
  'im.members': { one: '{count} member', other: '{count} members' },
  'radar.count': { one: '{count} nearby', other: '{count} nearby' },
  'radar.empty': 'Nobody nearby',
  'err.noNotice': 'No notice'
};

const PL = {
  'chat.joined': '<strong>{name}</strong> dołącza',
  'common.cancel': 'Anuluj',
  'friends.offered': '{name} proponuje znajomość.',
  'radar.count': { one: '{count} osoba w pobliżu', few: '{count} osoby w pobliżu', many: '{count} osób w pobliżu', other: '{count} osoby w pobliżu' },
  'err.noNotice': 'Brak ogłoszenia'
};

// A BeeI18n with `fetch` answering from `files` (code -> dictionary object,
// an Error to fail the fetch, or a function giving a promise of either for
// a file that takes its time) and no DOM to speak of. The module starts on
// lang/en.json as soon as it loads.
function load(files = { en: EN }) {
  const html = { lang: 'en' };
  const fetched = [];
  const BeeI18n = loadBeeModule('js/i18n.ts', 'BeeI18n', {
    BeeUtils: { escapeHtml },
    document: { documentElement: html, querySelectorAll: () => [] },
    fetch: async (url) => {
      fetched.push(url);
      // The whole tag, hyphens included (en-x-pirate, pt-BR, zh-Hans). No
      // assert here: load() turns any error from fetch into its English
      // fallback, so one would only be swallowed. A URL this cannot read
      // answers 404 instead, and the test sees the wrong language.
      const match = /lang\/([A-Za-z0-9-]+)\.json$/.exec(url);
      let body = match ? files[match[1]] : undefined;
      if (typeof body === 'function') body = await body();
      if (body === undefined) return { ok: false, status: 404, json: async () => ({}) };
      if (body instanceof Error) throw body;
      return { ok: true, status: 200, json: async () => body };
    }
  });
  return { BeeI18n, html, fetched };
}

test('English comes from lang/en.json, fetched once, and a key nobody defined shows itself', async () => {
  const { BeeI18n, fetched } = load();
  assert.equal(await BeeI18n.load('en'), 'en');
  await BeeI18n.load('en');
  assert.deepEqual(fetched, ['lang/en.json']);
  assert.equal(BeeI18n.lang(), 'en');
  assert.equal(BeeI18n.t('common.cancel'), 'Cancel');
  assert.equal(BeeI18n.t('friends.offered', { name: 'Ruth' }), 'Ruth offered a friendship card.');
  assert.equal(BeeI18n.t('nope.missing'), 'nope.missing');
  assert.equal(BeeI18n.has('common.cancel'), true);
  assert.equal(BeeI18n.has('nope.missing'), false);
  // a value nobody passed stays visible rather than vanishing
  assert.equal(BeeI18n.t('friends.offered', {}), '{name} offered a friendship card.');
  assert.equal(BeeI18n.t('friends.offered', { name: null }), ' offered a friendship card.');
});

test('English plural forms pick one/other', async () => {
  const { BeeI18n } = load();
  await BeeI18n.load('en');
  assert.equal(BeeI18n.t('im.members', { count: 1 }), '1 member');
  assert.equal(BeeI18n.t('im.members', { count: 0 }), '0 members');
  assert.equal(BeeI18n.t('im.members', { count: 5 }), '5 members');
  assert.equal(BeeI18n.t('im.members'), '{count} members');
});

test('a chosen language wins, Polish plurals use one/few/many, and a missing key reads in English', async () => {
  const { BeeI18n, html, fetched } = load({ en: EN, pl: PL });
  assert.equal(await BeeI18n.load('pl'), 'pl');
  assert.deepEqual(fetched, ['lang/en.json', 'lang/pl.json']);
  assert.equal(html.lang, 'pl');
  assert.equal(BeeI18n.t('common.cancel'), 'Anuluj');
  assert.equal(BeeI18n.t('radar.count', { count: 1 }), '1 osoba w pobliżu');
  assert.equal(BeeI18n.t('radar.count', { count: 3 }), '3 osoby w pobliżu');
  assert.equal(BeeI18n.t('radar.count', { count: 5 }), '5 osób w pobliżu');
  assert.equal(BeeI18n.t('radar.count', { count: 22 }), '22 osoby w pobliżu');
  assert.equal(BeeI18n.t('radar.empty'), 'Nobody nearby');
  assert.equal(BeeI18n.t('im.members', { count: 2 }), '2 members');
  assert.equal(BeeI18n.has('radar.empty'), true);
  // back to English without a reload
  assert.equal(await BeeI18n.load('en'), 'en');
  assert.equal(BeeI18n.t('common.cancel'), 'Cancel');
  assert.equal(html.lang, 'en');
});

test('html() escapes the values but not the template', async () => {
  const { BeeI18n } = load({ en: EN, pl: PL });
  await BeeI18n.load('en');
  assert.equal(BeeI18n.html('chat.joined', { name: '<b>Ruth & Co</b>' }),
    '<strong>&lt;b&gt;Ruth &amp; Co&lt;/b&gt;</strong> joined');
  await BeeI18n.load('pl');
  assert.equal(BeeI18n.html('chat.joined', { name: 'A"B' }), '<strong>A&quot;B</strong> dołącza');
  // t() leaves the value alone
  assert.equal(BeeI18n.t('chat.joined', { name: '<b>' }), '<strong><b></strong> dołącza');
});

test('lines from the core: field(), textOf() and fromCore() in both languages', async () => {
  const { BeeI18n } = load({ en: EN, pl: PL });
  await BeeI18n.load('en');
  const line = { text: 'Bob offered a friendship card.', textKey: 'friends.offered', textArgs: { name: 'Bob' } };
  const plain = { text: 'hello there' };
  const standalone = { key: 'err.noNotice', text: 'No notice', args: {} };
  const encoded = JSON.stringify(standalone);
  const unknownKey = { key: 'err.other', text: 'Something else', args: {} };

  assert.equal(BeeI18n.textOf(line), 'Bob offered a friendship card.');
  assert.equal(BeeI18n.textOf(plain), 'hello there');
  assert.equal(BeeI18n.field({ reason: 'gone' }, 'reason'), 'gone');
  assert.equal(BeeI18n.fromCore(standalone), 'No notice');
  assert.equal(BeeI18n.fromCore(encoded), 'No notice');
  assert.equal(BeeI18n.fromCore('{ not json'), '{ not json');
  assert.equal(BeeI18n.fromCore('plain words'), 'plain words');
  assert.equal(BeeI18n.fromCore(null), '');
  assert.equal(BeeI18n.fromCore({ text: 'only text' }), 'only text');
  // a key no file has: the core's own English text
  assert.equal(BeeI18n.fromCore(unknownKey), 'Something else');

  await BeeI18n.load('pl');
  assert.equal(BeeI18n.textOf(line), 'Bob proponuje znajomość.');
  assert.equal(BeeI18n.textOf(plain), 'hello there');
  assert.equal(BeeI18n.fromCore(standalone), 'Brak ogłoszenia');
  assert.equal(BeeI18n.fromCore(encoded), 'Brak ogłoszenia');
  assert.equal(BeeI18n.fromCore(unknownKey), 'Something else');
});

test('localize() renders a whole core payload in place: fields beside their keys, nested, and keyed objects in lists', async () => {
  const { BeeI18n } = load({ en: EN, pl: PL });
  await BeeI18n.load('pl');
  const payload = {
    kind: 'interactive-prompt',
    text: 'Bob offered a friendship card.', textKey: 'friends.offered', textArgs: { name: 'Bob' },
    fromName: 'Bob',
    prompt: { reason: 'No notice', reasonKey: 'err.noNotice', reasonArgs: {} },
    permission: { lines: [{ key: 'err.noNotice', text: 'No notice', args: {} }, 'plain'] },
    other: { text: 'from the grid' }
  };
  const same = BeeI18n.localize(payload);
  assert.equal(same, payload);
  assert.equal(payload.text, 'Bob proponuje znajomość.');
  assert.equal(payload.textKey, 'friends.offered'); // kept for a later re-render
  assert.equal(payload.fromName, 'Bob');
  assert.equal(payload.prompt.reason, 'Brak ogłoszenia');
  assert.equal(payload.permission.lines[0].text, 'Brak ogłoszenia');
  assert.equal(payload.permission.lines[1], 'plain');
  assert.equal(payload.other.text, 'from the grid');
  // anything that is not an object passes through
  assert.equal(BeeI18n.localize(null), null);
  assert.equal(BeeI18n.localize('x'), 'x');
  // a key no file has keeps the core's English
  const unknown = BeeI18n.localize({ note: 'English note', noteKey: 'search.nope', noteArgs: {} });
  assert.equal(unknown.note, 'English note');
});

test('en() is the English line whatever the language', async () => {
  const { BeeI18n } = load({ en: EN, pl: PL });
  await BeeI18n.load('pl');
  assert.equal(BeeI18n.t('common.cancel'), 'Anuluj');
  assert.equal(BeeI18n.en('common.cancel'), 'Cancel');
  assert.equal(BeeI18n.en('im.members', { count: 2 }), '2 members');
  assert.equal(BeeI18n.en('nope.missing'), 'nope.missing');
});

test('a language whose file is missing or broken falls back to English, and listeners hear every load', async () => {
  const { BeeI18n, html } = load({ en: EN, pl: new Error('offline') });
  const heard = [];
  const off = BeeI18n.onChange((code) => heard.push(code));
  assert.equal(await BeeI18n.load('pl'), 'en');
  assert.equal(await BeeI18n.load('xx'), 'en');
  assert.equal(html.lang, 'en');
  assert.equal(BeeI18n.t('common.cancel'), 'Cancel');
  assert.deepEqual(heard, ['en', 'en']);
  off();
  await BeeI18n.load('en');
  assert.deepEqual(heard, ['en', 'en']);
});

test('of two switches under way the one asked for last stands, whichever file is read first', async () => {
  const slow = () => { let release; const body = new Promise((resolve) => { release = resolve; }); return { body, release }; };
  const polish = slow();
  const files = { en: EN, pl: () => polish.body, de: { 'common.cancel': 'Abbrechen' } };
  const { BeeI18n, html } = load(files);
  const heard = [];
  BeeI18n.onChange((code) => heard.push(code));

  const first = BeeI18n.load('pl'); // its file takes its time
  const second = BeeI18n.load('de');
  assert.equal(await second, 'de');
  polish.release(PL);
  assert.equal(await first, 'de', 'the late one changes nothing, and says what is in effect');
  assert.equal(BeeI18n.lang(), 'de');
  assert.equal(html.lang, 'de');
  assert.equal(BeeI18n.t('common.cancel'), 'Abbrechen');
  assert.deepEqual(heard, ['de'], 'listeners hear of the one switch that happened');

  // The same with English asked for last, which has no file to wait for.
  const again = slow();
  files.pl = () => again.body;
  const third = BeeI18n.load('pl');
  assert.equal(await BeeI18n.load('en'), 'en');
  again.release(PL);
  await third;
  assert.equal(BeeI18n.lang(), 'en');
  assert.equal(BeeI18n.t('common.cancel'), 'Cancel');
  assert.deepEqual(heard, ['de', 'en']);

  // A switch on its own is not held back by the ones before it.
  files.pl = PL;
  assert.equal(await BeeI18n.load('pl'), 'pl');
  assert.equal(BeeI18n.t('common.cancel'), 'Anuluj');
});

test('without lang/en.json the keys stand in for the words, and the next load tries again', async () => {
  const files = { en: new Error('gone') };
  const { BeeI18n, fetched } = load(files);
  assert.equal(await BeeI18n.load('en'), 'en');
  assert.equal(BeeI18n.t('common.cancel'), 'common.cancel');
  files.en = EN;
  await BeeI18n.load('en');
  assert.equal(BeeI18n.t('common.cancel'), 'Cancel');
  assert.ok(fetched.filter((u) => u === 'lang/en.json').length >= 2);
});

test('numbers follow the UI language; dates follow the device in English only', async () => {
  const { BeeI18n } = load({ en: EN, pl: PL });
  await BeeI18n.load('en');
  assert.equal(BeeI18n.formatNumber(1234567), '1,234,567');
  assert.equal(BeeI18n.dateLocale(), undefined);
  await BeeI18n.load('pl');
  assert.equal(BeeI18n.formatNumber(1234567).replace(/ /g, ' '), '1 234 567');
  assert.equal(BeeI18n.dateLocale(), 'pl-PL');
  assert.equal(BeeI18n.formatNumber('nope'), 'nope');
});

// Pirate is the one tag with hyphens. Its file is asked for by the whole tag,
// and its counted lines follow English plural rules (the tag is en-x-pirate,
// so Intl reads it as English).
test('a language with a hyphenated tag loads by its whole tag', async () => {
  const PIRATE = {
    'common.cancel': 'Belay that',
    'im.members': { one: '{count} hand aboard', other: '{count} hands aboard' }
  };
  const { BeeI18n, html, fetched } = load({ en: EN, 'en-x-pirate': PIRATE });
  assert.equal(await BeeI18n.load('en-x-pirate'), 'en-x-pirate');
  assert.deepEqual(fetched, ['lang/en.json', 'lang/en-x-pirate.json']);
  assert.equal(html.lang, 'en-x-pirate');
  assert.equal(BeeI18n.t('common.cancel'), 'Belay that');
  assert.equal(BeeI18n.t('im.members', { count: 1 }), '1 hand aboard');
  assert.equal(BeeI18n.t('im.members', { count: 3 }), '3 hands aboard');
  assert.equal(BeeI18n.formatNumber(1234567), '1,234,567');
});

test('Arabic and Hebrew lay the document out right to left; every other language stays left to right', async () => {
  const { BeeI18n, html } = load({ en: EN, ar: { 'common.cancel': 'إلغاء' }, he: { 'common.cancel': 'ביטול' }, pl: PL });
  assert.equal(await BeeI18n.load('ar'), 'ar');
  assert.equal(html.lang, 'ar');
  assert.equal(html.dir, 'rtl');
  assert.equal(BeeI18n.t('common.cancel'), 'إلغاء');
  assert.equal(await BeeI18n.load('he'), 'he');
  assert.equal(html.lang, 'he');
  assert.equal(html.dir, 'rtl');
  assert.equal(BeeI18n.t('common.cancel'), 'ביטול');
  assert.equal(await BeeI18n.load('pl'), 'pl');
  assert.equal(html.dir, 'ltr');
  assert.equal(await BeeI18n.load('en'), 'en');
  assert.equal(html.dir, 'ltr');
});

test('the language menu starts with English and names each language in itself', () => {
  const { BeeI18n } = load();
  const langs = BeeI18n.languages();
  assert.equal(langs[0][0], 'en');
  assert.equal(langs[0][1], 'English');
  assert.ok(langs.some(([code, name]) => code === 'pl' && name === 'Polski'));
  // a copy, not the module's own table
  langs.push(['xx', 'Nope']);
  assert.equal(BeeI18n.languages().length, langs.length - 1);
});
