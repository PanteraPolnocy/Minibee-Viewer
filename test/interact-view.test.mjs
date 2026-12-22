// The Interactions panel's view of where its objects are
// (src/js/ui/interact-view.ts): the arithmetic that puts a point on the
// picture and finds it again under a finger, the order the buttons walk in,
// and what a press, a drag, a wheel and each button do.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { loadBeeModule, englishOnlyI18n } from './load-module.mjs';

const i18n = englishOnlyI18n();
const DEG = Math.PI / 180;
const near = (a, b, slack = 1e-6) => assert.ok(Math.abs(a - b) <= slack, `${a} is not ${b}`);

// The canvas the module draws on: any drawing call is taken and forgotten,
// but for the words, which are kept with where and how they were written.
function fakeContext(texts) {
  const kept = {
    measureText: (text) => ({ width: String(text).length * 6 }),
    clearRect: () => { texts.length = 0; }
  };
  kept.fillText = (text, x, y) => texts.push({ text, x, y, align: kept.textAlign });
  return new Proxy(kept, {
    get: (target, name) => (name in target ? target[name] : () => {}),
    set: (target, name, value) => { target[name] = value; return true; }
  });
}

class FakeNode {
  constructor(tag) {
    this.tagName = String(tag || '').toUpperCase();
    this.children = [];
    this.listeners = {};
    this.className = '';
    this.own = '';
    this.html = '';
    this.disabled = false;
    this.style = {};
    const node = this;
    const names = () => node.className.split(/\s+/).filter(Boolean);
    this.classList = {
      contains: (name) => names().includes(name),
      add: (name) => { if (!names().includes(name)) node.className = names().concat(name).join(' '); }
    };
  }
  get textContent() {
    return this.children.length ? this.children.map((c) => c.textContent).join('') : this.own;
  }
  set textContent(value) { this.children = []; this.html = ''; this.own = String(value); }
  get innerHTML() { return this.html; }
  set innerHTML(value) { this.children = []; this.own = ''; this.html = String(value); }
  appendChild(child) { this.children.push(child); return child; }
  addEventListener(type, fn) { (this.listeners[type] = this.listeners[type] || []).push(fn); }
  fire(type, extra) {
    const event = Object.assign({
      target: this,
      prevented: false,
      stopped: false,
      preventDefault() { this.prevented = true; },
      stopPropagation() { this.stopped = true; }
    }, extra || {});
    (this.listeners[type] || []).forEach((fn) => fn(event));
    return event;
  }
  click() { return this.fire('click'); }
}

// Where the canvas sits in the window, and how big it is.
const BOX = { left: 100, top: 50, width: 600, height: 400 };

function boot(options = {}) {
  const fixed = {};
  const texts = [];
  const canvas = new FakeNode('canvas');
  Object.assign(canvas, {
    clientWidth: BOX.width,
    clientHeight: BOX.height,
    getContext: () => fakeContext(texts),
    getBoundingClientRect: () => BOX,
    setPointerCapture() {},
    releasePointerCapture() {}
  });
  fixed['objects-view-canvas'] = canvas;
  const root = new FakeNode('html');
  if (options.remote) root.classList.add('remote-nav');
  const document = {
    documentElement: root,
    getElementById: (id) => {
      if (!fixed[id]) fixed[id] = new FakeNode('div');
      return fixed[id];
    },
    createElement: (tag) => new FakeNode(tag)
  };
  const frames = [];
  const window = {
    devicePixelRatio: 1,
    requestAnimationFrame: (fn) => frames.push(fn),
    getComputedStyle: () => ({ getPropertyValue: () => '', fontFamily: 'sans-serif' }),
    addEventListener() {}
  };
  const view = loadBeeModule('js/ui/interact-view.ts', 'BeeInteractView', { document, window });
  const menus = [];
  view.init({
    menu: (obj, x, y) => menus.push({ id: obj.id, x, y }),
    owner: (id) => (id ? 'Owner of ' + id : '')
  });
  const draw = () => { while (frames.length) frames.shift()(); };
  return {
    view,
    canvas,
    menus,
    draw,
    // The words of the last drawing.
    texts,
    el: document.getElementById,
    caption: () => document.getElementById('objects-view-caption'),
    facts: () => document.getElementById('objects-view-caption').children.map((c) => c.textContent),
    // A mark as the window sees it.
    at: (id) => {
      draw();
      const mark = view.marks().find((m) => m.id === id);
      return { clientX: BOX.left + mark.x, clientY: BOX.top + mark.y };
    },
    show: (scene) => {
      view.update(scene);
      view.setShown(true);
      draw();
    }
  };
}

const ORIGIN = { x: 100, y: 100, z: 20 };

function scene() {
  return {
    origin: ORIGIN,
    range: 32,
    note: '',
    roots: [
      { id: 'c', name: 'Cloud', distance: 13, ownerId: '', position: { x: 100, y: 105, z: 32 }, children: [] },
      { id: 'b', name: 'Bridge', distance: 10, ownerId: 'o2', position: { x: 100, y: 90, z: 20 }, children: [] },
      {
        id: 'a', name: 'Lamp', distance: 5, ownerId: 'o1', position: { x: 103, y: 104, z: 20 },
        children: [
          { id: 'a1', name: 'Shade', distance: 5.2, ownerId: 'o1', position: { x: 103, y: 104, z: 21.5 } },
          { id: 'a2', name: 'Base', distance: 5.1, ownerId: 'o1', position: { x: 103.5, y: 104, z: 20.2 } }
        ]
      },
      { id: 'd', name: '', distance: 6, ownerId: '', position: { x: 100, y: 100, z: 14 }, children: [] }
    ]
  };
}

const V = boot().view;
// The view a picture of the size of BOX starts from.
const HOME = V.home(BOX.width, BOX.height);

test('north is up the picture, east to the right, and height lifts a point', () => {
  const cam = V.home();
  const north = V.project(0, 10, 0, cam, 2);
  near(north.x, 0);
  near(north.y, -20 * Math.sin(36 * DEG));
  assert.ok(north.depth > 0, 'north is further from the eye');

  const east = V.project(10, 0, 0, cam, 2);
  near(east.x, 20);
  near(east.y, 0);
  near(east.depth, 0);

  const up = V.project(0, 0, 5, cam, 2);
  near(up.x, 0);
  near(up.y, -10 * Math.cos(36 * DEG));
  assert.ok(up.depth < 0, 'what is higher is nearer an eye that looks down');

  const south = V.project(0, -10, 0, cam, 2);
  assert.ok(south.y > 0 && south.depth < 0, 'south is down the picture and in front');
});

test('from straight above the picture is a map, and height shows nowhere', () => {
  const above = Object.assign(V.home(), { tilt: 90 * DEG });
  const north = V.project(0, 10, 0, above, 3);
  near(north.x, 0);
  near(north.y, -30);
  const up = V.project(0, 0, 8, above, 3);
  near(up.x, 0);
  near(up.y, 0);
});

test('a turn to the left carries east round to where north was', () => {
  const quarter = V.turned(V.home(), 90 * DEG, 0);
  const east = V.project(10, 0, 0, quarter, 1);
  const northBefore = V.project(0, 10, 0, V.home(), 1);
  near(east.x, northBefore.x);
  near(east.y, northBefore.y);
  // What was in front goes to the right, as a turntable taken by its near edge.
  assert.ok(V.project(0, -10, 0, V.turned(V.home(), 20 * DEG, 0), 1).x > 0);
});

test('a step across the picture and its way back agree', () => {
  for (const cam of [
    V.home(),
    V.turned(V.home(), 50 * DEG, 20 * DEG),
    V.turned(V.home(), 200 * DEG, -25 * DEG),
    Object.assign(V.home(), { tilt: 90 * DEG, yaw: 1 })
  ]) {
    for (const [px, py] of [[40, 0], [0, -25], [-13, 31]]) {
      const step = V.planeStep(px, py, cam, 4);
      const back = V.project(step.x, step.y, step.z, cam, 4);
      near(back.x, px);
      near(back.y, py);
      near(back.depth, 0);
    }
  }
});

test('everything within the range is on the picture until it is closed in on', () => {
  const [width, height, range] = [360, 300, 96];
  const scale = V.fitScale(width, height, range);
  const reach = Math.min(width, height) / 2;
  for (const cam of [V.home(), V.turned(V.home(), 77 * DEG, 54 * DEG), V.turned(V.home(), 300 * DEG, -30 * DEG)]) {
    for (const [dx, dy, dz] of [[96, 0, 0], [0, -96, 0], [0, 0, 96], [55, 55, 55], [-60, 70, -25]]) {
      const p = V.project(dx, dy, dz, cam, scale);
      assert.ok(Math.hypot(p.x, p.y) < reach, `${dx},${dy},${dz} is off the picture`);
    }
  }
  // A small picture still gets a usable scale.
  assert.ok(V.fitScale(60, 60, 32) > 1);
});

test('the rings stand a quarter of the range apart', () => {
  assert.deepEqual(V.rings(32), [8, 16, 24, 32]);
  assert.deepEqual(V.rings(384), [96, 192, 288, 384]);
});

test('each root gets a mark, far ones first, and you stand in the middle', () => {
  const marks = V.place(scene(), V.home(), 600, 400, '');
  assert.deepEqual(marks.map((m) => m.id).sort(), ['', 'a', 'b', 'c', 'd']);
  const depths = marks.map((m) => m.depth);
  assert.deepEqual(depths, depths.slice().sort((x, y) => y - x), 'drawn far to near');
  const self = marks.find((m) => m.kind === 'self');
  near(self.x, 300);
  near(self.y, 200);

  const a = marks.find((m) => m.id === 'a');
  const scale = V.fitScale(600, 400, 32);
  near(a.x, 300 + 3 * scale);
  near(a.y, 200 - 4 * Math.sin(36 * DEG) * scale);
  assert.equal(a.kind, 'root');
});

test('the line of a root starts on the ground you stand on, under or over it', () => {
  const marks = V.place(scene(), V.home(), 600, 400, '');
  const by = (id) => marks.find((m) => m.id === id);
  // Level with you: the mark sits on its own foot.
  near(by('a').fromX, by('a').x);
  near(by('a').fromY, by('a').y);
  // Twelve metres up: the mark stands over its foot.
  near(by('c').fromX, by('c').x);
  assert.ok(by('c').y < by('c').fromY);
  assert.equal(by('c').rise, 12);
  // Six metres down, straight under you: the foot is where you are.
  assert.ok(by('d').y > by('d').fromY);
  near(by('d').fromX, 300);
  near(by('d').fromY, 200);
  assert.equal(by('d').rise, -6);

  // All of which holds when the view is closed in on a point off the ground:
  // how far over you a thing is does not depend on where the eye looks.
  const off = V.place(scene(), Object.assign(V.home(), { zoom: 2, tx: 4, ty: -3, tz: 5 }), 600, 400, '');
  const there = (id) => off.find((m) => m.id === id);
  const self = off.find((m) => m.kind === 'self');
  assert.equal(there('c').rise, 12);
  assert.equal(there('d').rise, -6);
  near(there('d').fromX, self.x);
  near(there('d').fromY, self.y);
  near(there('a').fromX, there('a').x);
  near(there('a').fromY, there('a').y);
});

test('the parts of a root are drawn once it, or one of them, is chosen', () => {
  const ids = (chosen) => V.place(scene(), V.home(), 600, 400, chosen).map((m) => m.id).sort();
  assert.deepEqual(ids(''), ['', 'a', 'b', 'c', 'd']);
  assert.deepEqual(ids('b'), ['', 'a', 'b', 'c', 'd']);
  assert.deepEqual(ids('a'), ['', 'a', 'a1', 'a2', 'b', 'c', 'd']);
  assert.deepEqual(ids('a2'), ['', 'a', 'a1', 'a2', 'b', 'c', 'd']);

  const marks = V.place(scene(), V.home(), 600, 400, 'a');
  const root = marks.find((m) => m.id === 'a');
  for (const id of ['a1', 'a2']) {
    const part = marks.find((m) => m.id === id);
    assert.equal(part.kind, 'part');
    // Its line starts at the root, wherever beside or over it the part is.
    near(part.fromX, root.x);
    near(part.fromY, root.y);
    assert.ok(Math.hypot(part.x - root.x, part.y - root.y) > 1);
    assert.ok(part.r < root.r, 'a part is the smaller mark');
  }
});

test('only you are placed without the point it was measured from, and nothing without a position', () => {
  for (const origin of [null, { x: 1, y: 2 }]) {
    const marks = V.place(Object.assign(scene(), { origin }), V.home(), 600, 400, '');
    assert.deepEqual(marks.map((m) => m.kind), ['self']);
    near(marks[0].x, 300);
    near(marks[0].y, 200);
  }
  const holed = scene();
  holed.roots[0].position = null;
  holed.roots[1].position = { x: 'here', y: 0, z: 0 };
  assert.deepEqual(V.place(holed, V.home(), 600, 400, '').map((m) => m.id).sort(), ['', 'a', 'd']);
  // Nor is a part without one, while the rest of its root is.
  holed.roots[2].children[0].position = null;
  assert.deepEqual(V.place(holed, V.home(), 600, 400, 'a').map((m) => m.id).sort(), ['', 'a', 'a2', 'd']);
});

test('a press finds the nearest mark within reach, and never you', () => {
  const marks = [
    { id: '', kind: 'self', x: 100, y: 100, r: 5, depth: 0 },
    { id: 'one', kind: 'root', x: 110, y: 100, r: 4.5, depth: 1 },
    { id: 'two', kind: 'root', x: 140, y: 100, r: 4.5, depth: 2 }
  ];
  assert.equal(V.pick(marks, 100, 100, 5), null, 'you are not there to be picked');
  assert.equal(V.pick(marks, 104, 100, 10).id, 'one');
  assert.equal(V.pick(marks, 131, 101, 10).id, 'two');
  assert.equal(V.pick(marks, 125, 100, 10), null, 'out of reach of both');
  assert.equal(V.pick(marks, 125, 100, 16).id, 'one', 'a finger reaches further');
  assert.equal(V.pick(marks, 143, 100, 1).id, 'two', 'the mark itself is always within reach');
});

test('of two marks as near, a press takes the one in front', () => {
  const behind = { id: 'behind', kind: 'root', x: 50, y: 50, r: 4.5, depth: 9 };
  const front = { id: 'front', kind: 'root', x: 50, y: 50, r: 4.5, depth: -3 };
  assert.equal(V.pick([behind, front], 52, 50, 10).id, 'front');
  assert.equal(V.pick([front, behind], 52, 50, 10).id, 'front');
});

test('the buttons walk from the nearest outward, through the parts of the root that is open', () => {
  const roots = scene().roots;
  assert.deepEqual(V.walk(roots, '').map((o) => o.id), ['a', 'd', 'b', 'c']);
  assert.deepEqual(V.walk(roots, 'a').map((o) => o.id), ['a', 'a2', 'a1', 'd', 'b', 'c']);
  assert.deepEqual(V.walk(roots, 'a1').map((o) => o.id), ['a', 'a2', 'a1', 'd', 'b', 'c']);
  assert.deepEqual(V.walk(roots, 'gone').map((o) => o.id), ['a', 'd', 'b', 'c']);

  assert.equal(V.stepFrom(roots, '', 1), 'a', 'from nothing, the nearest');
  assert.equal(V.stepFrom(roots, '', -1), 'c', 'and going back, the furthest');
  assert.equal(V.stepFrom(roots, 'a', 1), 'a2', 'into the parts');
  assert.equal(V.stepFrom(roots, 'a2', 1), 'a1');
  assert.equal(V.stepFrom(roots, 'a1', 1), 'd', 'and out of them');
  assert.equal(V.stepFrom(roots, 'd', -1), 'a');
  assert.equal(V.stepFrom(roots, 'c', 1), 'a', 'the ends meet');
  assert.equal(V.stepFrom(roots, 'a', -1), 'c');
  assert.equal(V.stepFrom(roots, 'gone', 1), 'a');
  assert.equal(V.stepFrom([], '', 1), '');

  assert.equal(V.rootOf(roots, 'a1').id, 'a');
  assert.equal(V.rootOf(roots, 'b').id, 'b');
  assert.equal(V.rootOf(roots, 'gone'), null);
  assert.equal(V.rootOf(roots, ''), null);
});

test('closing in keeps what is under the pointer where it is', () => {
  const fit = V.fitScale(600, 400, 32);
  const cam = V.turned(V.home(), 40 * DEG, 10 * DEG);
  // The point of the world that shows 120 right and 60 up of the middle.
  const under = V.planeStep(120, -60, cam, fit);
  const closer = V.zoomed(cam, 2, 120, -60, fit, 32);
  assert.equal(closer.zoom, 2);
  const again = V.project(under.x - closer.tx, under.y - closer.ty, under.z - closer.tz, closer, fit * 2);
  near(again.x, 120);
  near(again.y, -60);
});

test('backing off brings the view home, and neither way goes past its end', () => {
  const fit = V.fitScale(600, 400, 32);
  let cam = V.zoomed(V.home(), 3, 100, 40, fit, 32);
  assert.ok(Math.hypot(cam.tx, cam.ty, cam.tz) > 1, 'closed in on a point away from you');
  cam = V.zoomed(cam, 1 / 3, 0, 0, fit, 32);
  near(cam.zoom, 1);
  near(Math.hypot(cam.tx, cam.ty, cam.tz), 0);

  let far = V.home();
  for (let i = 0; i < 20; i++) far = V.zoomed(far, 0.5, 0, 0, fit, 32);
  assert.equal(far.zoom, 0.6);
  let close = V.home();
  for (let i = 0; i < 20; i++) close = V.zoomed(close, 2, 0, 0, fit, 32);
  near(close.zoom * fit, 90);
  assert.equal(V.zoomed(close, 2, 0, 0, fit, 32), close, 'at the end nothing changes');

  // Closing in far from the middle never looks past the range.
  let edge = V.home();
  for (let i = 0; i < 12; i++) edge = V.zoomed(edge, 2, 290, 190, fit, 32);
  assert.ok(Math.hypot(edge.tx, edge.ty, edge.tz) <= 32 + 1e-6);
});

test('a turn goes round and round, and the tilt stops at the ground and at straight down', () => {
  let cam = V.home();
  for (let i = 0; i < 30; i++) cam = V.turned(cam, 15 * DEG, 0);
  near(cam.yaw, 90 * DEG, 1e-9);
  cam = V.turned(V.home(), -15 * DEG, 0);
  near(cam.yaw, 345 * DEG, 1e-9);
  assert.equal(V.turned(V.home(), 0, 5).tilt, 90 * DEG);
  assert.equal(V.turned(V.home(), 0, -5).tilt, 6 * DEG);
  assert.equal(V.home().tilt, 36 * DEG);
});

test('the view starts closed in as far as the ground within the range still fits', () => {
  const sin = Math.sin(36 * DEG);
  // A wide picture: the ring of the range fills its height from this angle.
  const wide = V.home(900, 400);
  near(wide.zoom * V.fitScale(900, 400, 32) * 32 * sin, 200 - 30);
  assert.ok(wide.zoom > 1.6);
  // One that is nearly square: the ring fills its width.
  const square = V.home(600, 400);
  near(square.zoom * V.fitScale(600, 400, 32) * 32, 300 - 30);
  // A tall one has no room to close in at all.
  assert.equal(V.home(300, 600).zoom, 1);
  assert.equal(V.home(40, 40).zoom, 1, 'nor has one too small to count');
  // Nothing else of it depends on the size, and without one it is the plain view.
  assert.deepEqual(Object.assign({}, wide, { zoom: 1 }), V.home());
  // One step back from the widest start shows everything over and under you too.
  assert.ok(wide.zoom / 1.4 < 1.25 && V.home().zoom === 1);
});

test('pushing the picture moves every mark by as much, once it is closed in', () => {
  const closer = Object.assign(V.home(), { zoom: 2 });
  const scale = V.fitScale(600, 400, 32) * 2;
  const before = V.place(scene(), closer, 600, 400, '');
  const pushed = V.panned(closer, 25, -10, scale, 32);
  const after = V.place(scene(), pushed, 600, 400, '');
  for (const mark of before) {
    const moved = after.find((m) => m.id === mark.id);
    near(moved.x, mark.x + 25);
    near(moved.y, mark.y - 10);
  }
  // With everything in sight there is nowhere to push it to.
  assert.deepEqual(V.panned(V.home(), 25, -10, scale / 2, 32), V.home());
  // And closed in, the middle of the picture stays within the range.
  let far = closer;
  for (let i = 0; i < 50; i++) far = V.panned(far, -40, 0, scale, 32);
  near(Math.hypot(far.tx, far.ty, far.tz), 16);
});

test('how far over or under you something is, in words', () => {
  assert.equal(V.riseText(0.4), '');
  assert.equal(V.riseText(-0.49), '');
  assert.equal(V.riseText(NaN), '');
  assert.equal(V.riseText(12), i18n.t('interact.viewAbove', { distance: i18n.t('units.metres', { value: '12.0' }) }));
  assert.equal(V.riseText(-6.04), i18n.t('interact.viewBelow', { distance: i18n.t('units.metres', { value: '6.0' }) }));
});

test('the words on the picture: north, how far each ring is, you, and what is chosen', () => {
  const page = boot();
  page.show(scene());
  const metres = (value) => i18n.t('units.metres', { value });
  const words = () => page.texts.map((w) => w.text);
  const self = page.view.marks().find((m) => m.kind === 'self');

  assert.deepEqual(words(), [metres(32), metres(24), metres(16), metres(8), i18n.t('interact.viewNorth'), i18n.t('common.you')]);
  // Each distance stands inside its ring, on the right of you.
  const scale = V.fitScale(600, 400, 32) * HOME.zoom;
  page.texts.slice(0, 4).forEach((w, i) => {
    assert.equal(w.align, 'right');
    near(w.x, self.x + (32 - 8 * i) * scale - 4);
  });
  // North is over the far end of the ground, and your own word to your left.
  const north = page.texts[4];
  near(north.x, self.x);
  assert.ok(north.y < self.y - 32 * scale * Math.sin(36 * DEG));
  assert.ok(page.texts[5].x < self.x, 'clear of the distances');

  // Turned half round, north is at the near end; the distances stay put.
  for (let i = 0; i < 12; i++) page.el('objects-view-left').click();
  page.draw();
  assert.ok(page.texts[4].y > self.y);
  near(page.texts[0].x, self.x + 32 * scale - 4);

  // Backed off as far as it goes, only the rings with room keep their words.
  page.el('objects-view-reset').click();
  for (let i = 0; i < 6; i++) page.el('objects-view-out').click();
  page.draw();
  assert.deepEqual(words().slice(0, 3), [metres(32), metres(16), i18n.t('interact.viewNorth')]);

  // What is chosen is named beside its mark; an unnamed thing in the list's word.
  page.el('objects-view-reset').click();
  page.canvas.fire('click', page.at('b'));
  page.draw();
  assert.equal(words()[words().length - 1], 'Bridge');
  assert.ok(page.texts[page.texts.length - 1].x > page.view.marks().find((m) => m.id === 'b').x);
  page.canvas.fire('click', page.at('d'));
  page.draw();
  assert.equal(words()[words().length - 1], i18n.t('interact.unnamed'));
});

test('with nothing chosen the line under the picture says how the view is worked', () => {
  const page = boot();
  page.show(scene());
  assert.deepEqual(page.facts(), [i18n.t('interact.viewHint'), i18n.t('interact.viewHintPointer')]);
  assert.equal(page.el('objects-view-actions').disabled, true);
  assert.equal(page.el('objects-view-prev').disabled, false);
  assert.equal(page.el('objects-view-next').disabled, false);

  // A remote has nothing to drag with.
  const tv = boot({ remote: true });
  tv.show(scene());
  assert.deepEqual(tv.facts(), [i18n.t('interact.viewHint')]);
});

test('an empty view says why in the words of the list', () => {
  const page = boot();
  page.show({ origin: ORIGIN, range: 32, roots: [], note: 'Press <strong>Load</strong>.' });
  assert.equal(page.caption().children.length, 1);
  assert.equal(page.caption().children[0].innerHTML, 'Press <strong>Load</strong>.');
  assert.equal(page.el('objects-view-prev').disabled, true);
  assert.equal(page.el('objects-view-next').disabled, true);
  assert.equal(page.el('objects-view-actions').disabled, true);
});

test('Next and Previous choose, and the line names what is chosen', () => {
  const page = boot();
  page.show(scene());
  const next = page.el('objects-view-next');
  const metres = (value) => i18n.t('units.metres', { value });

  next.click();
  assert.equal(page.view.chosen(), 'a');
  assert.deepEqual(page.facts(), ['Lamp', metres('5.0'), 'Owner of o1']);
  assert.equal(page.el('objects-view-actions').disabled, false);

  next.click();
  assert.equal(page.view.chosen(), 'a2');
  assert.deepEqual(page.facts(), ['Base', metres('5.1'), 'Owner of o1']);
  next.click();
  assert.deepEqual(page.facts(), ['Shade', metres('5.2'), i18n.t('interact.viewAbove', { distance: metres('1.5') }), 'Owner of o1']);

  next.click();
  assert.equal(page.view.chosen(), 'd');
  assert.deepEqual(page.facts(), [i18n.t('interact.unnamed'), metres('6.0'), i18n.t('interact.viewBelow', { distance: metres('6.0') })]);

  page.el('objects-view-prev').click();
  assert.equal(page.view.chosen(), 'a');
  page.el('objects-view-prev').click();
  assert.equal(page.view.chosen(), 'c');
  assert.deepEqual(page.facts(), ['Cloud', metres('13.0'), i18n.t('interact.viewAbove', { distance: metres('12.0') })]);
});

test('Actions opens the menu of what is chosen, where its mark is', () => {
  const page = boot();
  page.show(scene());
  page.el('objects-view-next').click();
  const mark = page.at('a');
  const press = page.el('objects-view-actions').click();
  assert.deepEqual(page.menus, [{ id: 'a', x: mark.clientX, y: mark.clientY }]);
  assert.equal(press.stopped, true, 'the page closes a menu on a click that reaches it');
});

test('a tap chooses a mark, a second opens its menu, and one on nothing lets go', () => {
  const page = boot();
  page.show(scene());
  const b = page.at('b');
  page.canvas.fire('click', b);
  assert.equal(page.view.chosen(), 'b');
  assert.deepEqual(page.menus, []);

  const second = page.canvas.fire('click', b);
  assert.deepEqual(page.menus, [{ id: 'b', x: b.clientX, y: b.clientY }]);
  assert.equal(second.stopped, true);

  page.canvas.fire('click', { clientX: BOX.left + 5, clientY: BOX.top + 5 });
  assert.equal(page.view.chosen(), '');
});

test('a part can be tapped once its root is open', () => {
  const page = boot();
  page.show(scene());
  page.canvas.fire('click', page.at('a'));
  page.canvas.fire('click', page.at('a1'));
  assert.equal(page.view.chosen(), 'a1');
  // The root stays open while one of its parts is chosen.
  page.draw();
  assert.ok(page.view.marks().some((m) => m.id === 'a2'));
});

test('the other button on a mark opens its menu at once', () => {
  const page = boot();
  page.show(scene());
  const c = page.at('c');
  const event = page.canvas.fire('contextmenu', c);
  assert.equal(page.view.chosen(), 'c');
  assert.deepEqual(page.menus, [{ id: 'c', x: c.clientX, y: c.clientY }]);
  assert.equal(event.prevented, true);
  assert.equal(event.stopped, true);

  // On nothing, the page's own menu is left to come up.
  const empty = page.canvas.fire('contextmenu', { clientX: BOX.left + 5, clientY: BOX.top + 5 });
  assert.equal(empty.prevented, false);
});

test('a drag turns and tilts the view and chooses nothing', () => {
  const page = boot();
  page.show(scene());
  const b = page.at('b');
  const mouse = { pointerId: 1, pointerType: 'mouse', button: 0 };
  page.canvas.fire('pointerdown', Object.assign({}, mouse, b));
  // A few pixels are still a tap.
  page.canvas.fire('pointermove', Object.assign({}, mouse, { clientX: b.clientX + 3, clientY: b.clientY }));
  assert.equal(page.view.camera().yaw, 0);
  page.canvas.fire('pointermove', Object.assign({}, mouse, { clientX: b.clientX + 40, clientY: b.clientY + 20 }));
  near(page.view.camera().yaw, 0.4, 1e-9);
  near(page.view.camera().tilt, 36 * DEG + 0.16, 1e-9);
  page.canvas.fire('pointerup', Object.assign({}, mouse, { clientX: b.clientX + 40, clientY: b.clientY + 20 }));
  page.canvas.fire('click', b);
  assert.equal(page.view.chosen(), '', 'the click that ends a drag is not a tap');

  // The next press is a tap again.
  page.canvas.fire('pointerdown', Object.assign({}, mouse, page.at('b')));
  page.canvas.fire('pointerup', Object.assign({}, mouse, page.at('b')));
  page.canvas.fire('click', page.at('b'));
  assert.equal(page.view.chosen(), 'b');
});

test('the other mouse buttons do not take hold of the view', () => {
  const page = boot();
  page.show(scene());
  const right = { pointerId: 1, pointerType: 'mouse', button: 2 };
  page.canvas.fire('pointerdown', Object.assign({}, right, { clientX: 300, clientY: 200 }));
  page.canvas.fire('pointermove', Object.assign({}, right, { clientX: 380, clientY: 200 }));
  assert.equal(page.view.camera().yaw, 0);
});

test('a finger reaches a mark from further off than a mouse does', () => {
  const off = (mark) => ({ clientX: mark.clientX + 15, clientY: mark.clientY });
  const mouse = boot();
  mouse.show(scene());
  const pointer = { pointerId: 1, pointerType: 'mouse', button: 0 };
  mouse.canvas.fire('pointerdown', Object.assign({}, pointer, off(mouse.at('b'))));
  mouse.canvas.fire('pointerup', Object.assign({}, pointer, off(mouse.at('b'))));
  mouse.canvas.fire('click', off(mouse.at('b')));
  assert.equal(mouse.view.chosen(), '');

  const finger = boot();
  finger.show(scene());
  const touch = { pointerId: 7, pointerType: 'touch', button: 0 };
  finger.canvas.fire('pointerdown', Object.assign({}, touch, off(finger.at('b'))));
  finger.canvas.fire('pointerup', Object.assign({}, touch, off(finger.at('b'))));
  finger.canvas.fire('click', off(finger.at('b')));
  assert.equal(finger.view.chosen(), 'b');
});

test('the wheel closes in and backs off without scrolling the page', () => {
  const page = boot();
  page.show(scene());
  const turn = page.canvas.fire('wheel', { deltaY: -100, deltaMode: 0, clientX: 400, clientY: 250 });
  assert.equal(turn.prevented, true);
  near(page.view.camera().zoom, HOME.zoom * Math.exp(0.22), 1e-9);
  page.canvas.fire('wheel', { deltaY: 100, deltaMode: 0, clientX: 400, clientY: 250 });
  near(page.view.camera().zoom, HOME.zoom, 1e-9);
  // A wheel that counts in lines turns as far as one that counts in pixels.
  page.canvas.fire('wheel', { deltaY: -3, deltaMode: 1, clientX: 400, clientY: 250 });
  near(page.view.camera().zoom, HOME.zoom * Math.exp(0.99 * 0.22), 1e-9);

  // It closes in on what is under the pointer, not on the middle.
  page.el('objects-view-reset').click();
  const b = page.at('b');
  page.canvas.fire('wheel', Object.assign({ deltaY: -200, deltaMode: 0 }, b));
  const after = page.at('b');
  near(after.clientX, b.clientX);
  near(after.clientY, b.clientY);
  assert.ok(page.view.camera().zoom > HOME.zoom * 1.5);
});

test('two fingers apart close in, and along together push the picture', () => {
  const page = boot();
  page.show(scene());
  const finger = (id, x, y) => ({ pointerId: id, pointerType: 'touch', button: 0, clientX: BOX.left + x, clientY: BOX.top + y });
  page.canvas.fire('pointerdown', finger(1, 250, 200));
  page.canvas.fire('pointerdown', finger(2, 350, 200));
  page.canvas.fire('pointermove', finger(2, 450, 200));
  near(page.view.camera().zoom, HOME.zoom * 2, 1e-9);
  assert.equal(page.view.camera().yaw, 0, 'two fingers do not turn the view');

  // The two never move in the same instant, so the gap between them
  // flickers on the way: the push comes out within half a pixel.
  const before = page.at('b');
  page.canvas.fire('pointermove', finger(1, 250, 230));
  page.canvas.fire('pointermove', finger(2, 450, 230));
  const after = page.at('b');
  near(after.clientY - before.clientY, 30, 0.5);
  near(after.clientX - before.clientX, 0, 0.5);
  near(page.view.camera().zoom, HOME.zoom * 2, 1e-9);

  // Two fingers put down and lifted where they were are no tap either.
  const still = boot();
  still.show(scene());
  const b = still.at('b');
  const on = (id) => ({ pointerId: id, pointerType: 'touch', button: 0, clientX: b.clientX, clientY: b.clientY });
  still.canvas.fire('pointerdown', on(1));
  still.canvas.fire('pointerdown', on(2));
  still.canvas.fire('pointerup', on(2));
  still.canvas.fire('pointerup', on(1));
  still.canvas.fire('click', b);
  assert.equal(still.view.chosen(), '');

  // One finger left down goes on turning, and its lifting is no tap.
  page.canvas.fire('pointerup', finger(2, 450, 230));
  page.canvas.fire('pointermove', finger(1, 270, 230));
  near(page.view.camera().yaw, 0.2, 1e-9);
  page.canvas.fire('pointerup', finger(1, 270, 230));
  page.canvas.fire('click', page.at('b'));
  assert.equal(page.view.chosen(), '');
});

test('each button of the view does what it says', () => {
  const page = boot();
  page.show(scene());
  const cam = () => page.view.camera();
  page.el('objects-view-left').click();
  near(cam().yaw, 15 * DEG, 1e-9);
  page.el('objects-view-right').click();
  page.el('objects-view-right').click();
  near(cam().yaw, 345 * DEG, 1e-9);
  page.el('objects-view-raise').click();
  near(cam().tilt, 48 * DEG, 1e-9);
  page.el('objects-view-lower').click();
  page.el('objects-view-lower').click();
  near(cam().tilt, 24 * DEG, 1e-9);
  page.el('objects-view-in').click();
  near(cam().zoom, HOME.zoom * 1.4, 1e-9);
  page.el('objects-view-out').click();
  page.el('objects-view-out').click();
  near(cam().zoom, HOME.zoom / 1.4, 1e-9);
  page.el('objects-view-reset').click();
  assert.deepEqual(cam(), HOME);
});

test('from the buttons the view closes in on what is chosen', () => {
  const page = boot();
  page.show(scene());
  page.canvas.fire('click', page.at('c'));
  const before = page.at('c');
  page.el('objects-view-in').click();
  page.el('objects-view-in').click();
  const after = page.at('c');
  near(after.clientX, before.clientX, 1e-6);
  near(after.clientY, before.clientY, 1e-6);
  near(page.view.camera().zoom, HOME.zoom * 1.96, 1e-9);
});

test('a mark chosen from the buttons while it is off the picture is looked at', () => {
  const page = boot();
  page.show(scene());
  // Closed in on the far corner, so that nothing of the scene is in sight.
  for (let i = 0; i < 6; i++) {
    page.canvas.fire('wheel', { deltaY: -300, deltaMode: 0, clientX: BOX.left + 590, clientY: BOX.top + 10 });
  }
  page.draw();
  const inSight = (m) => m.x >= 0 && m.x <= BOX.width && m.y >= 0 && m.y <= BOX.height;
  assert.equal(page.view.marks().some((m) => m.id && inSight(m)), false);

  page.el('objects-view-next').click();
  assert.equal(page.view.chosen(), 'a');
  page.draw();
  assert.equal(inSight(page.view.marks().find((m) => m.id === 'a')), true);
  // One that is in sight already is chosen without the view moving.
  const held = page.view.camera();
  page.el('objects-view-next').click();
  assert.equal(page.view.chosen(), 'a2');
  assert.deepEqual(page.view.camera(), held);
});

test('a picture of another shape is filled as well as the one before', () => {
  const page = boot();
  page.show(scene());
  assert.deepEqual(page.view.camera(), HOME, 'the first picture gets its home view');
  const redraw = () => { page.view.update(scene()); page.draw(); };

  // The window is made narrower: there is no room left to be closed in.
  page.canvas.clientWidth = 300;
  redraw();
  near(page.view.camera().zoom, V.home(300, 400).zoom, 1e-12);
  assert.equal(V.home(300, 400).zoom, 1);

  // Turned and closed in by hand, it keeps the turn, and how much closer
  // than home it is, through the next change of shape.
  page.el('objects-view-left').click();
  page.el('objects-view-in').click();
  page.canvas.clientWidth = 600;
  redraw();
  near(page.view.camera().zoom, HOME.zoom * 1.4, 1e-12);
  near(page.view.camera().yaw, 15 * DEG, 1e-12);

  // Reset is the home of the picture as it is now, drawn again or not.
  page.canvas.clientWidth = 300;
  page.el('objects-view-reset').click();
  assert.deepEqual(page.view.camera(), V.home(300, 400));
  page.draw();
  assert.deepEqual(page.view.camera(), V.home(300, 400));
  page.canvas.clientWidth = 600;
  redraw();
  assert.deepEqual(page.view.camera(), HOME);
});

test('a view that is closed in from the start steps to what is off the picture', () => {
  const page = boot();
  // High over you, on a picture wide enough to start closed in: off its top.
  const high = scene();
  high.roots.push({ id: 'h', name: 'Kite', distance: 31, ownerId: '', position: { x: 100, y: 100, z: 51 }, children: [] });
  page.canvas.clientWidth = 900;
  page.show(high);
  const inSight = (m) => m.y >= 0 && m.y <= BOX.height;
  assert.equal(inSight(page.view.marks().find((m) => m.id === 'h')), false);

  page.el('objects-view-prev').click();
  assert.equal(page.view.chosen(), 'h');
  page.draw();
  assert.equal(inSight(page.view.marks().find((m) => m.id === 'h')), true);
});

test('a wider range draws the same things closer together', () => {
  const page = boot();
  page.show(scene());
  const near32 = page.view.marks().find((m) => m.id === 'b');
  page.view.update(Object.assign(scene(), { range: 64 }));
  page.draw();
  const near64 = page.view.marks().find((m) => m.id === 'b');
  near(near64.x - 300, (near32.x - 300) / 2);
  near(near64.y - 200, (near32.y - 200) / 2);
  assert.deepEqual(page.texts.slice(0, 4).map((w) => w.text), [64, 48, 32, 16].map((value) => i18n.t('units.metres', { value })));

  // No range given is the panel's usual one.
  page.view.update(Object.assign(scene(), { range: undefined }));
  page.draw();
  near(page.view.marks().find((m) => m.id === 'b').y, near32.y);
});

test('what is chosen is let go once the list no longer has it', () => {
  const page = boot();
  page.show(scene());
  page.canvas.fire('click', page.at('a'));
  page.canvas.fire('click', page.at('a1'));
  assert.equal(page.view.chosen(), 'a1');

  const without = scene();
  without.roots = without.roots.filter((root) => root.id !== 'a');
  page.view.update(without);
  assert.equal(page.view.chosen(), '');
  assert.equal(page.el('objects-view-actions').disabled, true);

  // One that stays keeps being chosen through a new reading of the list.
  page.canvas.fire('click', page.at('b'));
  page.view.update(scene());
  assert.equal(page.view.chosen(), 'b');
});

test('without the point it was measured from, a list is nothing the view can draw', () => {
  const page = boot();
  page.show(Object.assign(scene(), { origin: null }));
  assert.deepEqual(page.view.marks().map((m) => m.kind), ['self'], 'you, and nothing round you');
  assert.equal(page.el('objects-view-next').disabled, true);
  page.el('objects-view-next').click();
  assert.equal(page.view.chosen(), '');
});

test('nothing is drawn while the view is not the one on screen', () => {
  const page = boot();
  page.view.update(scene());
  page.draw();
  assert.deepEqual(page.view.marks(), []);
  assert.equal(page.caption().children.length, 0);
  page.view.setShown(true);
  page.draw();
  assert.equal(page.view.marks().length, 5);
  assert.equal(page.caption().children.length, 2);
});
