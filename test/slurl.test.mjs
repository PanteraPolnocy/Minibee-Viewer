// Unit tests for the pure logic in src/js/protocol/sl-slurl.js.
//
// The frontend modules are browser IIFEs that assign a global (`const BeeSlurl =
// (function(){...})()`), not ES modules. We load the source in a function scope
// with stubbed browser globals and return the resulting object, so the pure
// helpers (parse, scanLinks/linkify, coordinate math) can be tested under
// `node --test`. DOM-dependent helpers (bindLinks/openExternalUrl) are not
// exercised here.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { loadBeeModule } from './load-module.mjs';

// Just enough of a document for appendLinkified: element/text nodes that record
// their tag, attributes and children. Nothing here renders - the assertions walk
// the node tree directly.
function fakeDocument() {
  const mkText = (data) => ({ nodeName: '#text', textContent: String(data) });
  const mkEl = (tag) => ({
    nodeName: tag.toUpperCase(),
    className: '',
    attrs: {},
    childNodes: [],
    set textContent(v) { this.childNodes = [mkText(v)]; },
    get textContent() { return this.childNodes.map((c) => c.textContent).join(''); },
    setAttribute(k, v) { this.attrs[k] = String(v); },
    getAttribute(k) { return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null; },
    appendChild(c) { this.childNodes.push(c); return c; },
  });
  return { createElement: mkEl, createTextNode: mkText };
}

const BeeSlurl = loadBeeModule('js/core/sl-slurl.ts', 'BeeSlurl', {
  window: {},
  document: fakeDocument(),
});

const esc = (s) => String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

test('parse: secondlife:// SLURL with coordinates', () => {
  const p = BeeSlurl.parse('secondlife://Natoma/128/64/25');
  assert.equal(p.type, 'slurl');
  assert.equal(p.regionName, 'Natoma');
  assert.equal(p.x, 128);
  assert.equal(p.y, 64);
  assert.equal(p.z, 25);
});

test('parse: maps.secondlife.com URL', () => {
  const p = BeeSlurl.parse('http://maps.secondlife.com/secondlife/Foo%20Bar/1/2/3');
  assert.equal(p.type, 'maps');
  assert.equal(p.regionName, 'Foo Bar');
  assert.equal(p.x, 1);
});

// The map host sends a plain http link on to https, so the link handed out
// for pasting elsewhere is the https one, as the core's own is.
test('buildMapsUrl: an https link that parses back to the same place', () => {
  const url = BeeSlurl.buildMapsUrl('Foo Bar', { x: 1.4, y: 2.6, z: 3 });
  assert.equal(url, 'https://maps.secondlife.com/secondlife/Foo%20Bar/1/3/3');
  const p = BeeSlurl.parse(url);
  assert.equal(p.type, 'maps');
  assert.equal(p.regionName, 'Foo Bar');
  assert.deepEqual([p.x, p.y, p.z], [1, 3, 3]);
  assert.equal(BeeSlurl.buildMapsUrl('Natoma'), 'https://maps.secondlife.com/secondlife/Natoma/128/128/25');
});

// An arrival says only where on the grid it came to. The link made of it used
// to end in "NaN/NaN/NaN".
test('buildMapsUrl: a place that leaves a coordinate out gets the middle of the region for it', () => {
  const natoma = 'https://maps.secondlife.com/secondlife/Natoma/';
  assert.equal(BeeSlurl.buildMapsUrl('Natoma', { gridX: 1000, gridY: 1000 }), natoma + '128/128/25');
  assert.equal(BeeSlurl.buildMapsUrl('Natoma', { x: 10, y: null, z: 'high' }), natoma + '10/128/25');
  // The south-west corner at sea level is a place like any other.
  assert.equal(BeeSlurl.buildMapsUrl('Natoma', { x: 0, y: 0, z: 0 }), natoma + '0/0/0');
  assert.equal(BeeSlurl.buildMapsUrl('Natoma', { x: '12', y: 34.5, z: 56 }), natoma + '12/35/56');
});

test('parse: bare region name', () => {
  const p = BeeSlurl.parse('Da Boom');
  assert.equal(p.type, 'region');
  assert.equal(p.regionName, 'Da Boom');
});

// A malformed percent-escape in a link anyone can type into chat used to
// throw out of parse() and abort the whole transcript render.
test('parse: a bad percent-escape keeps the segment as written instead of throwing', () => {
  assert.doesNotThrow(() => BeeSlurl.parse('secondlife://%'));
  const latin1 = BeeSlurl.parse('secondlife://Caf%E9/128/128/25');
  assert.equal(latin1.type, 'slurl');
  assert.equal(latin1.regionName, 'Caf%E9');
  assert.equal(latin1.x, 128);
  const bare = BeeSlurl.parse('Caf%E9/1/2/3');
  assert.equal(bare.regionName, 'Caf%E9');
  // Valid escapes still decode.
  assert.equal(BeeSlurl.parse('secondlife://Foo%20Bar/1/2').regionName, 'Foo Bar');
});

test('scanLinks: a line with a malformed SLURL still yields segments', () => {
  const segs = BeeSlurl.scanLinks('meet at secondlife://% now');
  assert.ok(Array.isArray(segs) && segs.length >= 1);
  assert.equal(segs.map((s) => s.text || s.label).join('').length > 0, true);
});

test('parse: app agent SLURL is a profile link, not a region', () => {
  const p = BeeSlurl.parse('secondlife:///app/agent/11223344-5566-7788-99aa-bbccddeeff00/about');
  assert.equal(p.type, 'app-agent');
  assert.equal(p.id, '11223344-5566-7788-99aa-bbccddeeff00');
});

test('parse: app group SLURL', () => {
  const p = BeeSlurl.parse('secondlife:///app/group/11223344-5566-7788-99aa-bbccddeeff00/inspect');
  assert.equal(p.type, 'app-group');
  assert.equal(p.id, '11223344-5566-7788-99aa-bbccddeeff00');
});

test('parse: a profile link has two slashes or three, in any case, and a whole id', () => {
  const id = '11223344-5566-7788-99aa-bbccddeeff00';
  for (const lead of ['secondlife:///app/', 'secondlife://app/', 'SECONDLIFE:///APP/']) {
    const agent = BeeSlurl.parse(lead + 'AGENT/' + id.toUpperCase() + '/about');
    assert.deepEqual([agent.type, agent.id], ['app-agent', id], lead);
    const group = BeeSlurl.parse(lead + 'group/' + id + '/about');
    assert.deepEqual([group.type, group.id], ['app-group', id], lead);
  }
  // One letter short of an id, and the link is no profile.
  const short = BeeSlurl.parse('secondlife:///app/agent/' + id.slice(0, 31) + '/about');
  assert.ok(!short || short.type !== 'app-agent');
});

// Three commands name a place: where to go, a region, what to show on the
// map. Read as a region path, such a link was a region called "teleport".
test('parse: a command link that names a place is that place', () => {
  const place = (url) => {
    const p = BeeSlurl.parse(url);
    return p && [p.type, p.regionName, p.x, p.y, p.z];
  };
  for (const [url, read] of [
    ['secondlife:///app/teleport/Natoma/1/2/3', ['Natoma', 1, 2, 3]],
    ['secondlife:///app/region/Da%20Boom/128/128/0', ['Da Boom', 128, 128, 0]],
    ['secondlife:///app/worldmap/Natoma/10/20/30', ['Natoma', 10, 20, 30]],
    // However many slashes stand before "app", in either case.
    ['secondlife://app/teleport/Natoma/1/2/3', ['Natoma', 1, 2, 3]],
    ['secondlife:////app/teleport/Natoma/1/2/3', ['Natoma', 1, 2, 3]],
    ['secondlife:///app//teleport//Natoma/1/2/3', ['Natoma', 1, 2, 3]],
    ['SecondLife:///App/Teleport/Natoma/1/2/3', ['Natoma', 1, 2, 3]],
    ['SECONDLIFE://APP/WORLDMAP/Natoma/1/2/3', ['Natoma', 1, 2, 3]],
    // A place is told as in any other link: x and y, or the region alone.
    ['secondlife:///app/teleport/Natoma', ['Natoma', undefined, undefined, undefined]],
    ['secondlife:///app/teleport/Natoma/128', ['Natoma', undefined, undefined, undefined]],
    ['secondlife:///app/teleport/Natoma/1/2', ['Natoma', 1, 2, 25]],
    ['secondlife:///app/teleport/Ahern/50/50/50/?title=Hi', ['Ahern', 50, 50, 50]],
    // What stands behind the command is the region, whatever it is called.
    ['secondlife:///app/teleport/app/1/2/3', ['app', 1, 2, 3]],
    ['secondlife:///app/region/secondlife/1/2/3', ['secondlife', 1, 2, 3]],
    ['secondlife:///app/teleport/teleport/1/2/3', ['teleport', 1, 2, 3]]
  ]) {
    assert.deepEqual(place(url), ['slurl'].concat(read), url);
  }
  // In a line of chat it is worded as the place, and still a link in-world.
  const link = BeeSlurl.scanLinks('come to secondlife:///app/teleport/Da%20Boom/1/2/3 now').find((s) => s.type === 'link');
  assert.deepEqual([link.kind, link.trusted, link.label], ['slurl', true, 'Da Boom (1, 2, 3)']);
  assert.equal(link.agentId, undefined);
  // A word in front of a region is skipped only where no command stands.
  assert.deepEqual(place('secondlife://secondlife/app/Natoma/1/2/3'), ['slurl', 'Natoma', 1, 2, 3]);
  assert.deepEqual(place('secondlife://apple/1/2/3'), ['slurl', 'apple', 1, 2, 3]);
  // The address goes along, and a region told by where it lies on the grid
  // is that spot, as in any other link to a place.
  const spot = BeeSlurl.parse('secondlife:///app/teleport/Region%201000%2C1001/1/2/3');
  assert.equal(spot.url, 'secondlife:///app/teleport/Region%201000%2C1001/1/2/3');
  assert.deepEqual([spot.regionName, spot.gridX, spot.gridY, spot.isGlobalCoord], ['Region 1000,1001', 1000, 1001, true]);
  const plain = BeeSlurl.parse('secondlife://Region%201000%2C1001/1/2/3');
  assert.deepEqual([plain.regionName, plain.gridX, plain.gridY, plain.isGlobalCoord], ['Region 1000,1001', 1000, 1001, true]);
});

test('parse: any other command link is no location, and is worded by its address', () => {
  for (const url of [
    'secondlife:///app/maptrackavatar/11223344-5566-7788-99aa-bbccddeeff00',
    'secondlife:///app/objectim/11223344-5566-7788-99aa-bbccddeeff00?name=Box',
    // A command is told by its whole name.
    'secondlife:///app/teleporter/Natoma/1/2/3',
    'secondlife:///app/tele/Natoma/1/2/3',
    'secondlife:///app/myregion/Natoma/1/2/3',
    // Numbers behind "app" are no place called by the first of them.
    'secondlife://app/128/128/25',
    // A command that names a place, and no place behind it.
    'secondlife:///app/teleport',
    'secondlife:///app/worldmap/',
    'secondlife://app',
    // A profile link without a whole id is no profile, and no region either.
    'secondlife:///app/agent/1122/about',
    'secondlife:////app/agent/11223344-5566-7788-99aa-bbccddeeff00/about'
  ]) {
    assert.equal(BeeSlurl.parse(url), null, url);
    const link = BeeSlurl.scanLinks('see ' + url + ' now').find((s) => s.type === 'link');
    assert.deepEqual([link.url, link.label, link.kind, link.trusted], [url, url, 'slurl', true], url);
    assert.equal(link.agentId, undefined, url);
    assert.equal(link.groupId, undefined, url);
  }
});

// The core reads a number to the digit and the page holds it another way:
// from sixteen digits on the two would differ, so there neither reads one.
test('parse: a number in a link has fifteen digits at most', () => {
  const spot = (path) => {
    const p = BeeSlurl.parse('secondlife://Natoma/' + path);
    return [p.x, p.y, p.z];
  };
  assert.deepEqual(spot('999999999999999/1/2'), [999999999999999, 1, 2]);
  assert.deepEqual(spot('-999999999999999/-1/-2'), [-999999999999999, -1, -2]);
  assert.deepEqual(spot('+999999999999999/+1/+2'), [999999999999999, 1, 2]);
  assert.deepEqual(spot('000000000000128/64/25'), [128, 64, 25]);
  // One digit more and x or y is no number: the link is the region alone.
  const none = [undefined, undefined, undefined];
  assert.deepEqual(spot('1000000000000000/1/2'), none);
  assert.deepEqual(spot('1/1000000000000000/2'), none);
  assert.deepEqual(spot('0000000000000128/64/25'), none);
  assert.deepEqual(spot('-1234567890123456/1/2'), none);
  assert.deepEqual(spot('9007199254740993/1/2'), none);
  assert.deepEqual(spot('12345678901234567890123/5/6'), none);
  // A height that is none is the height a link without one is taken to.
  assert.deepEqual(spot('1/2/1234567890123456789'), [1, 2, 25]);
  // As far as it is a number, as before.
  assert.deepEqual(spot('128.9/12abc/25?title=Home'), [128, 12, 25]);
  assert.deepEqual(spot('0x10/-0/+5'), [0, 0, 5]);
  assert.ok(Object.is(spot('-0/-0/-0')[0], 0), 'no negative zero');
  assert.deepEqual(spot('--5/1/2'), none);
  assert.deepEqual(spot('.5/1/2'), none);
  // A blank before a number in an address typed by hand is passed over.
  assert.deepEqual(spot(' 128/ 64/ 25'), [128, 64, 25]);
});

test('scanLinks: bare http is untrusted', () => {
  const segs = BeeSlurl.scanLinks('see http://www.example.org/page here');
  const link = segs.find((s) => s.type === 'link');
  assert.equal(link.kind, 'http');
  assert.equal(link.url, 'http://www.example.org/page');
  assert.equal(link.trusted, false);
});

test('scanLinks: secondlife.com is trusted', () => {
  const segs = BeeSlurl.scanLinks('https://community.secondlife.com/blog');
  const link = segs.find((s) => s.type === 'link');
  assert.equal(link.trusted, true);
});

test('scanLinks: bracket label masks the URL', () => {
  const segs = BeeSlurl.scanLinks('go [http://www.example.org/x  Click me] now');
  const link = segs.find((s) => s.type === 'link');
  assert.equal(link.url, 'http://www.example.org/x');
  assert.equal(link.label, 'Click me');
  assert.equal(link.bracketed, true);
});

test('scanLinks: a bracket label is whatever stands between the address and the bracket', () => {
  const label = (text) => {
    const link = BeeSlurl.scanLinks(text).find((s) => s.type === 'link');
    return [link.bracketed, link.url, link.label];
  };
  const url = 'http://www.example.org/x';
  assert.deepEqual(label('[' + url + ' Click me]'), [true, url, 'Click me']);
  assert.deepEqual(label('[' + url + '   Click   me   ]'), [true, url, 'Click   me']);
  assert.deepEqual(label('[' + url + '\tClick me\t]'), [true, url, 'Click me']);
  assert.deepEqual(label('[ ' + url + ' Click\nme ]'), [true, url, 'Click\nme']);
  // No label at all: the address is shown.
  assert.deepEqual(label('[' + url + ' ]'), [true, url, url]);
  assert.deepEqual(label('[' + url + '    ]'), [true, url, url]);
  // The whole bracket is the link: nothing of it is left over as text.
  assert.deepEqual(BeeSlurl.scanLinks('a [' + url + '  Click me  ] b').map((s) => s.type === 'text' ? s.text : '*'), ['a ', '*', ' b']);
  // Without a blank after the address it is no label link.
  assert.deepEqual(label('[' + url + ']'), [false, url, url]);
  assert.deepEqual(label('[' + url + '\nClick me]'), [false, url, url]);
});

test('scanLinks: a long run of blanks in an open bracket costs no time', () => {
  const lines = [
    '[http://x' + ' '.repeat(3000),
    '[http://x' + ' \t'.repeat(1500) + 'label',
    '[http://x '.repeat(300),
    '[' + ' '.repeat(3000) + 'http://x',
  ];
  for (const line of lines) {
    const began = process.hrtime.bigint();
    const segs = BeeSlurl.scanLinks(line);
    const ms = Number(process.hrtime.bigint() - began) / 1e6;
    assert.ok(ms < 500, `${ms.toFixed(0)} ms for a line of ${line.length} characters`);
    assert.ok(segs.some((s) => s.type === 'link' && s.url === 'http://x' && !s.bracketed));
  }
});

test('scanLinks: unterminated bracket keeps [ as text but still links URL', () => {
  const segs = BeeSlurl.scanLinks('[http://www.example.org/x');
  assert.equal(segs[0].type, 'text');
  assert.equal(segs[0].text, '[');
  assert.equal(segs[1].type, 'link');
  assert.equal(segs[1].url, 'http://www.example.org/x');
});

test('scanLinks: SLURL gets a friendly label and is trusted', () => {
  const segs = BeeSlurl.scanLinks('tp to secondlife://Natoma/128/64/25 ok');
  const link = segs.find((s) => s.type === 'link');
  assert.equal(link.kind, 'slurl');
  assert.equal(link.trusted, true);
  assert.equal(link.label, 'Natoma (128, 64, 25)');
});

test('scanLinks: maps link classified as slurl, not bare http', () => {
  const segs = BeeSlurl.scanLinks('http://maps.secondlife.com/secondlife/Natoma/1/2/3');
  const links = segs.filter((s) => s.type === 'link');
  assert.equal(links.length, 1);
  assert.equal(links[0].kind, 'slurl');
});

test('scanLinks: a bracketed link is a slurl only by how it begins', () => {
  const map = BeeSlurl.scanLinks('[https://maps.secondlife.com/secondlife/Natoma/1/2/3 Meet here]')
    .find((s) => s.type === 'link');
  assert.equal(map.kind, 'slurl');
  assert.equal(map.trusted, true);
  assert.equal(map.label, 'Meet here');
  const inWorld = BeeSlurl.scanLinks('[secondlife://Natoma/128/64/25 Meet here]').find((s) => s.type === 'link');
  assert.equal(inWorld.kind, 'slurl');

  // The map hosts' words inside another site's URL are that site's: an
  // ordinary web link, which asks before it opens.
  for (const url of [
    'http://www.example.org/slurl.com/secondlife/Natoma/1/2/3',
    'http://www.example.org/?next=maps.secondlife.com/secondlife/Natoma/1/2/3',
    'http://maps.secondlife.com.example.org/secondlife/Natoma/1/2/3'
  ]) {
    const link = BeeSlurl.scanLinks('[' + url + ' Meet here]').find((s) => s.type === 'link');
    assert.equal(link.kind, 'http', url);
    assert.equal(link.trusted, false, url);
    assert.equal(link.url, url);
  }
});

test('scanLinks: trailing punctuation trimmed, balanced paren kept', () => {
  const a = BeeSlurl.scanLinks('go http://example.com/p, ok').find((s) => s.type === 'link');
  assert.equal(a.url, 'http://example.com/p');
  const b = BeeSlurl.scanLinks('wiki http://en.wikipedia.org/wiki/Foo_(bar) end').find((s) => s.type === 'link');
  assert.equal(b.url, 'http://en.wikipedia.org/wiki/Foo_(bar)');
});

// A closing parenthesis belongs to the address only when an opening one in
// the address waits for it. They are counted: one opening parenthesis
// anywhere used to keep every closing one at the end, the sentence's too.
test('scanLinks: a closing parenthesis stays only with an opening one of its own', () => {
  const address = (text) => BeeSlurl.scanLinks(text).find((s) => s.type === 'link').url;
  for (const [text, url] of [
    ['wiki (http://en.wikipedia.org/wiki/Foo_(bar)) done', 'http://en.wikipedia.org/wiki/Foo_(bar)'],
    ['(http://example.com/a(b)c)', 'http://example.com/a(b)c'],
    ['http://example.com/((a))', 'http://example.com/((a))'],
    ['http://example.com/((a)))', 'http://example.com/((a))'],
    // One that closes nothing further in is no reason to drop the last.
    ['http://example.com/a)b(c)', 'http://example.com/a)b(c)'],
    ['http://example.com/x_(y))).', 'http://example.com/x_(y)'],
    ['http://example.com/a(b).)', 'http://example.com/a(b)'],
    ['http://example.com/a))', 'http://example.com/a'],
    // An opening one left open stays where it is.
    ['http://example.com/a(b', 'http://example.com/a(b'],
    ['http://example.com/a(', 'http://example.com/a('],
    ['(secondlife://Burning%20Life%20(Hyper)/27/210/30)', 'secondlife://Burning%20Life%20(Hyper)/27/210/30'],
    // In brackets too, where the label hides the address.
    ['[http://example.com/Foo_(bar)) Label]', 'http://example.com/Foo_(bar)'],
    // Letters outside the plain ones are no tail.
    ['http://example.com/caf\u00e9).,', 'http://example.com/caf\u00e9'],
    ['http://example.com/(\ud83d\ude00)', 'http://example.com/(\ud83d\ude00)']
  ]) {
    assert.equal(address(text), url, text);
  }
  // What is cut off stays in the line, as text.
  assert.deepEqual(BeeSlurl.scanLinks('(http://example.com/a(b)).').map((s) => s.text || s.url),
    ['(', 'http://example.com/a(b)', ').']);
});

test('scanLinks: a long tail behind an address costs no time', () => {
  // With no opening one anywhere, each closing one is looked at once.
  const line = 'http://example.com/a' + ')'.repeat(200000);
  const began = process.hrtime.bigint();
  const segs = BeeSlurl.scanLinks(line);
  const ms = Number(process.hrtime.bigint() - began) / 1e6;
  assert.ok(ms < 500, `${ms.toFixed(0)} ms for a line of ${line.length} characters`);
  assert.equal(segs[0].url, 'http://example.com/a');
  assert.equal(segs[1].text.length, 200000);
});

test('scanLinks: email becomes mailto', () => {
  const link = BeeSlurl.scanLinks('mail bob@example.com please').find((s) => s.type === 'link');
  assert.equal(link.kind, 'email');
  assert.equal(link.url, 'mailto:bob@example.com');
});

// One list of lines for the two link grammars: this one, and the core's in
// src-tauri/src/urlmatch.rs, whose tests read the same file. What either of
// them makes of a line has to be what the list says, so a change to one
// grammar that the other does not make is caught on whichever side made it.
const LINK_SAMPLES = JSON.parse(readFileSync(new URL('./link-samples.json', import.meta.url), 'utf8'));

test('scanLinks: every line of the shared list is read as the list says', () => {
  const samples = LINK_SAMPLES.samples;
  assert.ok(Array.isArray(samples) && samples.length >= 90, 'the list is there, whole');
  assert.equal(new Set(samples.map((s) => s.line)).size, samples.length, 'no line twice');
  for (const sample of samples) {
    const got = BeeSlurl.scanLinks(sample.line).map((seg, i) => {
      if (seg.type === 'text') return { text: seg.text };
      const link = { url: seg.url, kind: seg.kind, trusted: seg.trusted, bracketed: seg.bracketed };
      // A link the list gives no label is worded by the page from what it
      // knows (a name for a profile), so its words are not the grammar's.
      const want = sample.segments[i];
      if (want && Object.prototype.hasOwnProperty.call(want, 'label')) link.label = seg.label;
      return link;
    });
    assert.deepEqual(got, sample.segments, JSON.stringify(sample.line));
  }
});

test('scanLinks: the shared list leaves a label out only where the page words the link', () => {
  for (const sample of LINK_SAMPLES.samples) {
    for (const seg of sample.segments) {
      if (Object.prototype.hasOwnProperty.call(seg, 'text')) {
        assert.deepEqual(Object.keys(seg), ['text'], JSON.stringify(sample.line));
        continue;
      }
      // Only a profile link is worded from what the page knows.
      const own = !seg.bracketed && /^secondlife:\/\/\/?app\/(?:agent|group)\/[0-9a-f-]{32,36}/i.test(seg.url);
      assert.deepEqual(Object.keys(seg), own
        ? ['url', 'kind', 'trusted', 'bracketed']
        : ['url', 'kind', 'trusted', 'bracketed', 'label'], JSON.stringify(sample.line));
    }
  }
});

test('linkify: escapes text and emits anchors', () => {
  const html = BeeSlurl.linkify('a <b> http://x.com/y', esc);
  assert.ok(html.includes('a &lt;b&gt; '), 'text escaped');
  assert.ok(html.includes('class="chat-link chat-link--external"'));
  assert.ok(html.includes('data-url="http://x.com/y"'));
  assert.ok(html.includes('data-trusted="0"'));
});

test('linkify: SLURL renders slurl-link', () => {
  const html = BeeSlurl.linkify('secondlife://Natoma/1/2/3', esc);
  assert.ok(html.includes('class="slurl-link"'));
  assert.ok(html.includes('data-slurl="secondlife://Natoma/1/2/3"'));
});

test('coordinate: gridToRegionHandle <-> fromRegionHandle round-trip', () => {
  const handle = BeeSlurl.gridToRegionHandle(1000, 1001);
  const back = BeeSlurl.fromRegionHandle(handle);
  assert.equal(back.gridX, 1000);
  assert.equal(back.gridY, 1001);
});

test('coordinate: capCoordsToGrid treats small values as grid indices', () => {
  const g = BeeSlurl.capCoordsToGrid(1000, 1001);
  assert.equal(g.gridX, 1000);
  assert.equal(g.gridY, 1001);
  assert.equal(g.globalX, 1000 * BeeSlurl.REGION_WIDTH);
});

test('coordinate: globalToGrid snaps to region origin', () => {
  const g = BeeSlurl.globalToGrid(256300, 256010);
  assert.equal(g.gridX, 1001);
  assert.equal(g.gridY, 1000);
  assert.equal(g.globalX, 1001 * 256);
});

// --- appendLinkified -------------------------------------------------------
//
// This is the DOM path every chat body renders through. It replaced innerHTML +
// linkify(), and a rewrite that dropped the link scan left the message of the
// day with unclickable URLs - so the link nodes are pinned here explicitly.

const linkNodes = (parent) => parent.childNodes.filter((n) => n.nodeName === 'A');

test('appendLinkified: turns a plain http URL into an anchor', () => {
  const p = BeeSlurl.appendLinkified(fakeDocument().createElement('p'), 'see https://example.com/x now');
  const links = linkNodes(p);
  assert.equal(links.length, 1);
  assert.equal(links[0].getAttribute('data-url'), 'https://example.com/x');
  assert.equal(links[0].textContent, 'https://example.com/x');
  // the URL must never land in href - that is what keeps javascript: inert
  assert.equal(links[0].getAttribute('href'), '#');
  assert.equal(p.textContent, 'see https://example.com/x now');
});

test('appendLinkified: marks a secondlife:// SLURL with data-slurl', () => {
  const p = BeeSlurl.appendLinkified(fakeDocument().createElement('p'), 'at secondlife://Natoma/128/64/25 today');
  const links = linkNodes(p);
  assert.equal(links.length, 1);
  assert.equal(links[0].className, 'slurl-link');
  assert.equal(links[0].getAttribute('data-slurl'), 'secondlife://Natoma/128/64/25');
  assert.equal(links[0].getAttribute('data-url'), null);
});

test('appendLinkified: untrusted hosts are flagged, trusted ones are not', () => {
  const bad = BeeSlurl.appendLinkified(fakeDocument().createElement('p'), 'https://evil.example/x');
  assert.equal(linkNodes(bad)[0].getAttribute('data-trusted'), '0');
  assert.match(linkNodes(bad)[0].className, /chat-link--external/);

  // a maps.secondlife.com URL would be classified 'slurl' and carry no
  // data-trusted at all, so use a trusted host that stays a plain http link
  const good = BeeSlurl.appendLinkified(fakeDocument().createElement('p'), 'https://community.secondlife.com/blog');
  assert.equal(linkNodes(good)[0].getAttribute('data-trusted'), '1');
  assert.match(linkNodes(good)[0].className, /chat-link--trusted/);
});

test('appendLinkified: markup in the text stays text, never nodes', () => {
  const p = BeeSlurl.appendLinkified(fakeDocument().createElement('p'), '<img src=x onerror=alert(1)>');
  assert.equal(linkNodes(p).length, 0);
  assert.equal(p.childNodes.every((n) => n.nodeName === '#text'), true);
  assert.equal(p.textContent, '<img src=x onerror=alert(1)>');
});

test('appendLinkified: breaks option maps newlines to <br>, default does not', () => {
  const withBreaks = BeeSlurl.appendLinkified(fakeDocument().createElement('p'), 'one\ntwo', { breaks: true });
  assert.equal(withBreaks.childNodes.filter((n) => n.nodeName === 'BR').length, 1);

  const without = BeeSlurl.appendLinkified(fakeDocument().createElement('p'), 'one\ntwo');
  assert.equal(without.childNodes.filter((n) => n.nodeName === 'BR').length, 0);
  assert.equal(without.textContent, 'one\ntwo');
});

test('appendLinkified: a multi-line body keeps both links and breaks', () => {
  const p = BeeSlurl.appendLinkified(
    fakeDocument().createElement('p'),
    'Grid status:\nhttps://status.secondlifegrid.net/\nsecondlife://Natoma/128/64/25',
    { breaks: true }
  );
  assert.equal(linkNodes(p).length, 2);
  assert.equal(p.childNodes.filter((n) => n.nodeName === 'BR').length, 2);
});

test('appendLinkified: empty and nullish text add nothing', () => {
  assert.equal(BeeSlurl.appendLinkified(fakeDocument().createElement('p'), '').childNodes.length, 0);
  assert.equal(BeeSlurl.appendLinkified(fakeDocument().createElement('p'), null).childNodes.length, 0);
  assert.equal(BeeSlurl.appendLinkified(fakeDocument().createElement('p'), undefined).childNodes.length, 0);
});

// --- profile links (chat mentions) ------------------------------------------
//
// A mention arrives as secondlife:///app/agent/<id>/about. Without a name cache
// it reads "Resident profile"; with one, the person's name - and either way the
// anchor remembers whose it is, so the name can be filled in later.

const KNOWN = '11223344-5566-7788-99aa-bbccddeeff00';
const UNKNOWN = 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee';
const MENTION = 'secondlife:///app/agent/' + KNOWN + '/about';
const UNKNOWN_MENTION = 'secondlife:///app/agent/' + UNKNOWN + '/mention';

function namedSlurl() {
  const queued = [];
  const names = new Map([[KNOWN, { displayName: 'Pantera', label: 'pantera.polnocy', userName: 'pantera.polnocy' }]]);
  const BeeTransport = {
    getCachedNameInfo: (id) => names.get(String(id).toLowerCase()) || null,
    queueNameResolve: (ids) => { queued.push(...ids); },
  };
  const mod = loadBeeModule('js/core/sl-slurl.ts', 'BeeSlurl', { window: {}, document: fakeDocument(), BeeTransport });
  return { mod, queued, names };
}

test('scanLinks: an agent link without a name cache keeps the placeholder', () => {
  const link = BeeSlurl.scanLinks('hey ' + MENTION + ' hi').find((s) => s.type === 'link');
  assert.equal(link.label, 'Resident profile');
  assert.equal(link.agentId, KNOWN);
  assert.equal(link.kind, 'slurl');
});

test('scanLinks: a cached name labels the mention with the person', () => {
  const { mod, queued } = namedSlurl();
  const link = mod.scanLinks('(L+ 81669 f*) ' + MENTION + ' I am getting that popup, yes.').find((s) => s.type === 'link');
  assert.equal(link.label, 'Pantera');
  assert.equal(link.agentId, KNOWN);
  assert.deepEqual(queued, [], 'a known name needs no lookup');
});

test('scanLinks: an unknown agent queues one lookup and keeps the placeholder', () => {
  const { mod, queued } = namedSlurl();
  const first = mod.scanLinks(UNKNOWN_MENTION).find((s) => s.type === 'link');
  assert.equal(first.label, 'Resident profile');
  assert.equal(first.agentId, UNKNOWN);
  mod.scanLinks(UNKNOWN_MENTION); // a repaint must not ask again right away
  assert.deepEqual(queued, [UNKNOWN]);
});

test('scanLinks: a bracketed label wins over the resolved name', () => {
  const { mod } = namedSlurl();
  const link = mod.scanLinks('[' + MENTION + ' Boss]').find((s) => s.type === 'link');
  assert.equal(link.label, 'Boss');
  assert.equal(link.agentId, KNOWN);
});

test('scanLinks: group links carry the group id', () => {
  const link = BeeSlurl.scanLinks('secondlife:///app/group/' + KNOWN + '/about').find((s) => s.type === 'link');
  assert.equal(link.label, 'Group profile');
  assert.equal(link.groupId, KNOWN);
  assert.equal(link.agentId, undefined);
});

test('appendLinkified and linkify: the anchor carries data-agent-link', () => {
  const p = BeeSlurl.appendLinkified(fakeDocument().createElement('p'), MENTION);
  const a = linkNodes(p)[0];
  assert.equal(a.getAttribute('data-agent-link'), KNOWN);
  assert.equal(a.getAttribute('data-slurl'), MENTION);
  const html = BeeSlurl.linkify(MENTION, esc);
  assert.ok(html.includes('data-agent-link="' + KNOWN + '"'));
});

test('refreshAppLinks: fills a placeholder once the name is cached, leaves labels alone', () => {
  const { mod, names } = namedSlurl();
  const p = mod.appendLinkified(fakeDocument().createElement('p'),
    UNKNOWN_MENTION + ' and [' + UNKNOWN_MENTION + ' Boss]');
  const anchors = linkNodes(p);
  assert.equal(anchors[0].textContent, 'Resident profile');
  assert.equal(anchors[1].textContent, 'Boss');
  // Nothing known yet: the placeholder stays.
  const root = { querySelectorAll: (sel) => (sel.includes('agent') ? anchors : []) };
  mod.refreshAppLinks(root);
  assert.equal(anchors[0].textContent, 'Resident profile');
  // The name arrives (names-updated): only the placeholder changes.
  names.set(UNKNOWN, { displayName: '', label: 'ruth.resident', userName: 'ruth.resident' });
  mod.refreshAppLinks(root);
  assert.equal(anchors[0].textContent, 'ruth.resident');
  assert.equal(anchors[1].textContent, 'Boss');
});
