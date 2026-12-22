/**
 * The Interactions panel's view of its list: where each object is, drawn
 * round the point the distances were measured from. One plain canvas and no
 * frame loop - it is drawn again when something changes and at no other time.
 */
const BeeInteractView = (function () {
  'use strict';

  const t = BeeI18n.t;

  type Point = { x: number; y: number; z: number };
  type Camera = { yaw: number; tilt: number; zoom: number; tx: number; ty: number; tz: number };
  type Scene = { origin: Point | null; range: number; roots: any[]; note: string };
  type Dot = {
    id: string; kind: 'self' | 'root' | 'part'; obj: any;
    x: number; y: number; fromX: number; fromY: number;
    depth: number; rise: number; r: number;
  };
  type Hooks = {
    menu?: (obj: any, x: number, y: number) => void;
    owner?: (id: string) => string;
  };

  const DEG = Math.PI / 180;
  const TILT_HOME = 36 * DEG;
  const TILT_MIN = 6 * DEG;
  const TILT_MAX = 90 * DEG;
  const TILT_STEP = 12 * DEG;
  const YAW_STEP = 15 * DEG;
  const ZOOM_STEP = 1.4;
  const ZOOM_MIN = 0.6;
  /// Never more pixels to a metre than this, whatever the range.
  const SCALE_MAX = 90;
  /// Room kept round the outermost ring, for the words on it.
  const MARGIN = 30;
  const RINGS = 4;
  const R_SELF = 5;
  const R_ROOT = 4.5;
  const R_PART = 3;
  /// How far a press may wander and still be a tap, in pixels.
  const SLOP = 6;
  /// A turn of the view for each pixel dragged, in radians.
  const DRAG_TURN = 0.01;
  const DRAG_TILT = 0.008;
  const LABEL_MAX = 32;

  // The view it starts from and comes back to. Told the size of the picture,
  // it is closed in as far as the ground within the range still fits from
  // this height: on a wide picture that is closer than fits everything over
  // and under you too, which one step back shows again.
  function home(width?: number, height?: number): Camera {
    return { yaw: 0, tilt: TILT_HOME, zoom: width && height ? homeZoom(width, height) : 1, tx: 0, ty: 0, tz: 0 };
  }

  function homeZoom(width: number, height: number) {
    const round = Math.max(40, Math.min(width, height) / 2 - MARGIN);
    const flat = Math.max(40, Math.min(width / 2 - MARGIN, (height / 2 - MARGIN) / Math.sin(TILT_HOME)));
    return flat / round;
  }

  function clamp(v: number, lo: number, hi: number) {
    return Math.min(hi, Math.max(lo, v));
  }

  function isPoint(p: any): p is Point {
    return !!p && [p.x, p.y, p.z].every(function (v) {
      return typeof v === 'number' && isFinite(v);
    });
  }

  // Metres east, north and up of the point looked at, as pixels right and
  // down of the middle of the picture. With no turn north is up the screen;
  // the tilt is how far above the horizon the eye is, a right angle being
  // straight down. `depth` grows away from the eye.
  function project(dx: number, dy: number, dz: number, cam: Camera, scale: number) {
    const cos = Math.cos(cam.yaw);
    const sin = Math.sin(cam.yaw);
    const st = Math.sin(cam.tilt);
    const ct = Math.cos(cam.tilt);
    const rx = dx * cos - dy * sin;
    const ry = dx * sin + dy * cos;
    return {
      x: rx * scale,
      y: -(ry * st + dz * ct) * scale,
      depth: ry * ct - dz * st
    };
  }

  // The way back for a step across the picture: so many pixels right and
  // down are this many metres east, north and up, within the plane the eye
  // faces.
  function planeStep(px: number, py: number, cam: Camera, scale: number): Point {
    const cos = Math.cos(cam.yaw);
    const sin = Math.sin(cam.yaw);
    const st = Math.sin(cam.tilt);
    const ct = Math.cos(cam.tilt);
    const right = px / scale;
    const up = -py / scale;
    return {
      x: right * cos + up * sin * st,
      y: -right * sin + up * cos * st,
      z: up * ct
    };
  }

  // Pixels to a metre when everything within the range fits the picture
  // whichever way it is turned.
  function fitScale(width: number, height: number, range: number) {
    return Math.max(40, Math.min(width, height) / 2 - MARGIN) / Math.max(1, range);
  }

  // The point looked at is you until the view is closed in, and after that
  // no further from you than keeps the picture within the range: there is
  // nothing to see beyond it. Backing off so brings the view home by itself.
  function held(cam: Camera, range: number): Camera {
    const limit = range * Math.max(0, 1 - 1 / cam.zoom);
    const far = Math.hypot(cam.tx, cam.ty, cam.tz);
    if (far <= limit) return cam;
    const k = limit / far;
    // The added zero keeps an offset shrunk to nothing from coming out as -0.
    return Object.assign({}, cam, { tx: cam.tx * k + 0, ty: cam.ty * k + 0, tz: cam.tz * k + 0 });
  }

  // How close the view may come: never more than SCALE_MAX pixels to a metre.
  function closest(fit: number) {
    return Math.max(1, SCALE_MAX / fit);
  }

  function turned(cam: Camera, yaw: number, tilt: number): Camera {
    let next = (cam.yaw + yaw) % (2 * Math.PI);
    if (next < 0) next += 2 * Math.PI;
    return Object.assign({}, cam, {
      yaw: next,
      tilt: clamp(cam.tilt + tilt, TILT_MIN, TILT_MAX)
    });
  }

  // Closer or further by `factor`, with what is under (px, py) - pixels from
  // the middle of the picture - staying under it as far as `held` allows.
  function zoomed(cam: Camera, factor: number, px: number, py: number, fit: number, range: number): Camera {
    const zoom = clamp(cam.zoom * factor, ZOOM_MIN, closest(fit));
    if (zoom === cam.zoom) return cam;
    const was = planeStep(px, py, cam, fit * cam.zoom);
    const now = planeStep(px, py, cam, fit * zoom);
    return held(Object.assign({}, cam, {
      zoom: zoom,
      tx: cam.tx + was.x - now.x,
      ty: cam.ty + was.y - now.y,
      tz: cam.tz + was.z - now.z
    }), range);
  }

  // The picture pushed so many pixels right and down.
  function panned(cam: Camera, px: number, py: number, scale: number, range: number): Camera {
    const step = planeStep(px, py, cam, scale);
    return held(Object.assign({}, cam, {
      tx: cam.tx - step.x, ty: cam.ty - step.y, tz: cam.tz - step.z
    }), range);
  }

  // The root an id belongs to: itself, or the one whose part it is.
  function rootOf(roots: any[], id: string) {
    if (!id) return null;
    for (let i = 0; i < roots.length; i++) {
      if (roots[i].id === id) return roots[i];
      const parts = roots[i].children || [];
      for (let j = 0; j < parts.length; j++) {
        if (parts[j].id === id) return roots[i];
      }
    }
    return null;
  }

  function find(roots: any[], id: string) {
    const root = rootOf(roots, id);
    if (!root || root.id === id) return root;
    return (root.children || []).find(function (part) { return part.id === id; }) || null;
  }

  function byDistance(a: any, b: any) {
    return (a.distance || 0) - (b.distance || 0);
  }

  // The order Previous and Next go in: nearest first, with the parts of the
  // root that is open straight after it, as the list unfolds them.
  function walk(roots: any[], selectedId: string) {
    const open = rootOf(roots, selectedId);
    const out = [];
    roots.slice().sort(byDistance).forEach(function (root) {
      out.push(root);
      if (root !== open) return;
      (root.children || []).slice().sort(byDistance).forEach(function (part) { out.push(part); });
    });
    return out;
  }

  // The id one step on from the one chosen; from nothing, the nearest going
  // forward and the furthest going back. The ends meet.
  function stepFrom(roots: any[], selectedId: string, dir: number) {
    const order = walk(roots, selectedId);
    if (!order.length) return '';
    const at = order.findIndex(function (obj) { return obj.id === selectedId; });
    if (at === -1) return order[dir > 0 ? 0 : order.length - 1].id;
    return order[(at + dir + order.length) % order.length].id;
  }

  function rings(range: number) {
    const out = [];
    for (let i = 1; i <= RINGS; i++) out.push(range * i / RINGS);
    return out;
  }

  // Everything that gets a mark, far to near so that what is in front is
  // drawn over what is behind: you, each root with a position, and the parts
  // of the root that is open. A root's line starts on the ground you stand
  // on, straight under or over it; a part's starts at its root. Before
  // anything is read there is no point to measure from, and you alone are
  // marked, in the middle of what is to come.
  function place(scene: Scene, cam: Camera, width: number, height: number, selectedId: string): Dot[] {
    const known = isPoint(scene.origin);
    const o: Point = known ? scene.origin : { x: 0, y: 0, z: 0 };
    const scale = fitScale(width, height, scene.range) * cam.zoom;
    const cx = width / 2;
    const cy = height / 2;
    const dots: Dot[] = [];
    const add = function (kind: Dot['kind'], obj: any, at: Point, r: number, from: Dot | null) {
      const dx = at.x - o.x - cam.tx;
      const dy = at.y - o.y - cam.ty;
      const top = project(dx, dy, at.z - o.z - cam.tz, cam, scale);
      const foot = from ? null : project(dx, dy, -cam.tz, cam, scale);
      const dot: Dot = {
        id: obj ? String(obj.id || '') : '',
        kind: kind,
        obj: obj,
        x: cx + top.x,
        y: cy + top.y,
        fromX: from ? from.x : cx + foot.x,
        fromY: from ? from.y : cy + foot.y,
        depth: top.depth,
        rise: at.z - o.z,
        r: r
      };
      dots.push(dot);
      return dot;
    };
    add('self', null, o, R_SELF, null);
    if (!known) return dots;
    const open = rootOf(scene.roots, selectedId);
    scene.roots.forEach(function (root) {
      if (!isPoint(root.position)) return;
      const dot = add('root', root, root.position, R_ROOT, null);
      if (root !== open) return;
      (root.children || []).forEach(function (part) {
        if (isPoint(part.position)) add('part', part, part.position, R_PART, dot);
      });
    });
    return dots.sort(function (a, b) { return b.depth - a.depth; });
  }

  // What a press at (x, y) lands on: the nearest mark within reach, and of
  // two as near the one in front. You are not there to be picked.
  function pick(dots: Dot[], x: number, y: number, reach: number): Dot | null {
    let best: Dot | null = null;
    let bestGap = Infinity;
    dots.forEach(function (dot) {
      if (dot.kind === 'self') return;
      const gap = Math.hypot(dot.x - x, dot.y - y);
      if (gap > Math.max(reach, dot.r)) return;
      if (gap < bestGap - 0.5 || (best && gap < bestGap + 0.5 && dot.depth < best.depth)) {
        best = dot;
        bestGap = gap;
      }
    });
    return best;
  }

  // How far over or under you something is, in words; nothing for what is
  // about level with you.
  function riseText(rise: number) {
    if (!(Math.abs(rise) >= 0.5)) return '';
    const distance = t('units.metres', { value: Math.abs(rise).toFixed(1) });
    return rise > 0
      ? t('interact.viewAbove', { distance: distance })
      : t('interact.viewBelow', { distance: distance });
  }

  function nameOf(obj: any) {
    return (obj && obj.name) || t('interact.unnamed');
  }

  let canvas: HTMLCanvasElement | null = null;
  let ctx: CanvasRenderingContext2D | null = null;
  let hooks: Hooks = {};
  let scene: Scene = { origin: null, range: 32, roots: [], note: '' };
  let cam = home();
  /// The size of the picture the view was last fitted to; none before the
  /// first drawing.
  let fitW = 0;
  let fitH = 0;
  let selectedId = '';
  let hoverId = '';
  /// What the last drawing put where, for the pointer to find.
  let dots: Dot[] = [];
  let shown = false;
  let frame = 0;

  function schedule() {
    if (frame || !shown || !canvas) return;
    frame = window.requestAnimationFrame(function () {
      frame = 0;
      draw();
    });
  }

  // The theme's own colours, read each time so a change of theme needs no
  // word from anyone.
  function inks() {
    const style = window.getComputedStyle(canvas);
    const read = function (name: string, fallback: string) {
      return style.getPropertyValue(name).trim() || fallback;
    };
    return {
      text: read('--text', '#f8f2e6'),
      muted: read('--text-muted', '#b5a68a'),
      accent: read('--accent', '#f0b429'),
      line: read('--border', '#443a28'),
      floor: read('--bg-elevated', '#241e14'),
      back: read('--bg-deep', '#0c0a06'),
      font: style.fontFamily || 'sans-serif'
    };
  }

  function draw() {
    if (!canvas || !ctx || !shown) return;
    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    if (!width || !height) return;
    const ratio = window.devicePixelRatio || 1;
    const pw = Math.round(width * ratio);
    const ph = Math.round(height * ratio);
    if (canvas.width !== pw || canvas.height !== ph) {
      canvas.width = pw;
      canvas.height = ph;
    }
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    ctx.clearRect(0, 0, width, height);
    refit(width, height);
    const ink = inks();
    const scale = fitScale(width, height, scene.range) * cam.zoom;
    const you = project(-cam.tx, -cam.ty, -cam.tz, cam, scale);
    drawGround(ink, width / 2 + you.x, height / 2 + you.y, scale);
    dots = place(scene, cam, width, height, selectedId);
    dots.forEach(function (dot) { drawDot(ink, dot); });
    drawLabels(ink, width, height);
  }

  // The ground you stand on: rings a quarter of the range apart, the lines
  // of the compass across them, and where north is.
  function drawGround(ink: ReturnType<typeof inks>, cx: number, cy: number, scale: number) {
    const squash = Math.sin(cam.tilt);
    const all = rings(scene.range);
    const edge = scene.range * scale;
    ctx.lineWidth = 1;
    ctx.setLineDash([]);

    ctx.beginPath();
    ctx.ellipse(cx, cy, edge, Math.max(0.5, edge * squash), 0, 0, 2 * Math.PI);
    ctx.globalAlpha = 0.45;
    ctx.fillStyle = ink.floor;
    ctx.fill();

    const north = project(0, scene.range, 0, cam, scale);
    const east = project(scene.range, 0, 0, cam, scale);
    ctx.globalAlpha = 0.5;
    ctx.strokeStyle = ink.line;
    ctx.beginPath();
    ctx.moveTo(cx - north.x, cy - north.y);
    ctx.lineTo(cx + north.x, cy + north.y);
    ctx.moveTo(cx - east.x, cy - east.y);
    ctx.lineTo(cx + east.x, cy + east.y);
    ctx.stroke();

    all.forEach(function (radius, i) {
      ctx.beginPath();
      ctx.ellipse(cx, cy, radius * scale, Math.max(0.5, radius * scale * squash), 0, 0, 2 * Math.PI);
      ctx.globalAlpha = i === all.length - 1 ? 1 : 0.6;
      ctx.stroke();
    });

    // How far each ring is, written inside it where it crosses the middle on
    // the right: that place does not move as the view turns. The outermost
    // always, and one inside it only where there is room for the words.
    ctx.globalAlpha = 1;
    ctx.font = '10px ' + ink.font;
    ctx.textAlign = 'right';
    ctx.textBaseline = 'top';
    ctx.fillStyle = ink.muted;
    let lastAt = Infinity;
    for (let i = all.length - 1; i >= 0; i--) {
      const reach = all[i] * scale;
      if (lastAt - reach < 34 || reach < 34) continue;
      lastAt = reach;
      ctx.fillText(t('units.metres', { value: all[i] }), cx + reach - 4, cy + 3);
    }

    const span = Math.hypot(north.x, north.y) || 1;
    ctx.font = '600 12px ' + ink.font;
    ctx.textAlign = 'center';
    ctx.textBaseline = 'middle';
    ctx.fillStyle = ink.accent;
    ctx.fillText(
      t('interact.viewNorth'),
      cx + north.x + (north.x / span) * 13,
      cy + north.y + (north.y / span) * 13
    );
  }

  function drawDot(ink: ReturnType<typeof inks>, dot: Dot) {
    const chosen = !!dot.id && dot.id === selectedId;
    if (dot.kind === 'self') {
      ctx.globalAlpha = 1;
      ctx.fillStyle = ink.accent;
      ctx.strokeStyle = ink.back;
      ctx.lineWidth = 1;
      ctx.fillRect(dot.x - dot.r, dot.y - dot.r, dot.r * 2, dot.r * 2);
      ctx.strokeRect(dot.x - dot.r, dot.y - dot.r, dot.r * 2, dot.r * 2);
      return;
    }
    ctx.beginPath();
    ctx.moveTo(dot.fromX, dot.fromY);
    ctx.lineTo(dot.x, dot.y);
    // Under the ground you stand on, the line is a broken one.
    ctx.setLineDash(dot.kind === 'root' && dot.rise < 0 ? [3, 3] : []);
    ctx.lineWidth = 1;
    ctx.globalAlpha = chosen ? 0.95 : 0.5;
    ctx.strokeStyle = chosen ? ink.accent : ink.muted;
    ctx.stroke();
    ctx.setLineDash([]);
    if (dot.kind === 'root') {
      ctx.beginPath();
      ctx.arc(dot.fromX, dot.fromY, 1.5, 0, 2 * Math.PI);
      ctx.fillStyle = chosen ? ink.accent : ink.muted;
      ctx.fill();
    }
    ctx.globalAlpha = 1;
    ctx.beginPath();
    ctx.arc(dot.x, dot.y, dot.r + (chosen ? 1.5 : 0), 0, 2 * Math.PI);
    ctx.fillStyle = chosen ? ink.accent : (dot.kind === 'part' ? ink.muted : ink.text);
    ctx.fill();
    ctx.strokeStyle = ink.back;
    ctx.stroke();
    if (chosen || dot.id === hoverId) {
      ctx.beginPath();
      ctx.arc(dot.x, dot.y, dot.r + 5.5, 0, 2 * Math.PI);
      ctx.lineWidth = chosen ? 2 : 1;
      ctx.strokeStyle = ink.accent;
      ctx.stroke();
    }
  }

  function drawLabels(ink: ReturnType<typeof inks>, width: number, height: number) {
    // The words go to the right of a mark, or to its left by choice, and to
    // the other side where the picture ends.
    const write = function (text: string, dot: Dot, strong: boolean, toLeft: boolean) {
      const words = text.length > LABEL_MAX ? text.slice(0, LABEL_MAX - 3) + '...' : text;
      ctx.font = (strong ? '600 ' : '') + '12px ' + ink.font;
      const pad = 5;
      const boxW = Math.ceil(ctx.measureText(words).width) + pad * 2;
      const boxH = 18;
      const onRight = dot.x + dot.r + 9;
      const onLeft = dot.x - dot.r - 9 - boxW;
      let left = toLeft ? (onLeft < 2 ? onRight : onLeft) : (onRight + boxW > width - 2 ? onLeft : onRight);
      left = clamp(left, 2, Math.max(2, width - boxW - 2));
      const top = clamp(dot.y - boxH / 2, 2, Math.max(2, height - boxH - 2));
      ctx.globalAlpha = 0.9;
      ctx.fillStyle = ink.back;
      ctx.fillRect(left, top, boxW, boxH);
      ctx.globalAlpha = 1;
      ctx.textAlign = 'left';
      ctx.textBaseline = 'middle';
      ctx.fillStyle = strong ? ink.text : ink.muted;
      ctx.fillText(words, left + pad, top + boxH / 2 + 0.5);
    };
    // Yours stands to the left, clear of the distances written on the right.
    dots.forEach(function (dot) {
      if (dot.kind === 'self') write(t('common.you'), dot, false, true);
    });
    dots.forEach(function (dot) {
      if (dot.id && dot.id === hoverId && dot.id !== selectedId) write(nameOf(dot.obj), dot, false, false);
    });
    dots.forEach(function (dot) {
      if (dot.id && dot.id === selectedId) write(nameOf(dot.obj), dot, true, false);
    });
  }

  // Under the picture: what is chosen, or failing that why nothing is there
  // to choose, or how the view is worked.
  function paintCaption() {
    const box = document.getElementById('objects-view-caption');
    const obj = find(scene.roots, selectedId);
    const set = function (id: string, enabled: boolean) {
      const btn = document.getElementById(id) as HTMLButtonElement | null;
      if (btn) btn.disabled = !enabled;
    };
    set('objects-view-prev', scene.roots.length > 0);
    set('objects-view-next', scene.roots.length > 0);
    set('objects-view-actions', !!obj);
    if (!box) return;
    box.textContent = '';
    const add = function (tag: string, cls: string, text: string) {
      if (!text) return;
      const el = document.createElement(tag);
      el.className = cls;
      el.textContent = text;
      box.appendChild(el);
    };
    if (obj) {
      add('strong', 'objects-view__name', nameOf(obj));
      add('span', 'objects-view__fact', t('units.metres', { value: Number(obj.distance || 0).toFixed(1) }));
      if (isPoint(obj.position) && scene.origin) {
        add('span', 'objects-view__fact', riseText(obj.position.z - scene.origin.z));
      }
      add('span', 'objects-view__fact', hooks.owner ? hooks.owner(obj.ownerId) : '');
      return;
    }
    if (scene.note) {
      // Built by the list, out of texts that are already escaped.
      const note = document.createElement('span');
      note.className = 'objects-view__hint';
      note.innerHTML = scene.note;
      box.appendChild(note);
      return;
    }
    add('span', 'objects-view__hint', t('interact.viewHint'));
    if (!document.documentElement.classList.contains('remote-nav')) {
      add('span', 'objects-view__hint', t('interact.viewHintPointer'));
    }
  }

  function dotOf(id: string) {
    if (!id) return null;
    return dots.find(function (dot) { return dot.id === id; }) || null;
  }

  // A picture of another shape is filled as well as the one before was: the
  // view stays as much closer or further than the home view as it had been.
  // The first picture finds the plain view, and makes it its home.
  function refit(width: number, height: number) {
    if (width === fitW && height === fitH) return;
    const was = fitW && fitH ? homeZoom(fitW, fitH) : 1;
    fitW = width;
    fitH = height;
    cam = held(Object.assign({}, cam, {
      zoom: clamp(cam.zoom * homeZoom(width, height) / was, ZOOM_MIN, closest(fitScale(width, height, scene.range)))
    }), scene.range);
  }

  // Chosen from the buttons, a mark may be off the picture: look at it then.
  function reveal(id: string) {
    if (!canvas || !scene.origin) return;
    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    const dot = place(scene, cam, width, height, id).find(function (d) { return d.id === id; });
    if (!dot || !isPoint(dot.obj.position)) return;
    if (dot.x >= 12 && dot.x <= width - 12 && dot.y >= 12 && dot.y <= height - 12) return;
    cam = held(Object.assign({}, cam, {
      tx: dot.obj.position.x - scene.origin.x,
      ty: dot.obj.position.y - scene.origin.y,
      tz: dot.obj.position.z - scene.origin.z
    }), scene.range);
  }

  function select(id: string) {
    if (id === selectedId) return;
    selectedId = id;
    paintCaption();
    schedule();
  }

  function openMenu(id: string, x: number, y: number) {
    const obj = find(scene.roots, id);
    if (obj && hooks.menu) hooks.menu(obj, x, y);
  }

  // The menu of what is chosen, opened from the button: beside its mark when
  // that is on the picture, and beside the button when it is not.
  function openChosenMenu(button: HTMLElement) {
    const dot = dotOf(selectedId);
    const box = canvas.getBoundingClientRect();
    const on = dot && dot.x >= 0 && dot.x <= box.width && dot.y >= 0 && dot.y <= box.height;
    const at = on ? { x: box.left + dot.x, y: box.top + dot.y } : (function () {
      const b = button.getBoundingClientRect();
      return { x: b.left, y: b.top };
    })();
    openMenu(selectedId, at.x, at.y);
  }

  function zoomBy(factor: number, px: number, py: number) {
    if (!canvas) return;
    cam = zoomed(cam, factor, px, py,
      fitScale(canvas.clientWidth, canvas.clientHeight, scene.range), scene.range);
    schedule();
  }

  // From the buttons the view closes in on what is chosen, when that is on
  // the picture, and on the middle otherwise.
  function zoomStep(factor: number) {
    if (!canvas) return;
    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    const dot = dotOf(selectedId);
    const on = dot && dot.x >= 0 && dot.x <= width && dot.y >= 0 && dot.y <= height;
    zoomBy(factor, on ? dot.x - width / 2 : 0, on ? dot.y - height / 2 : 0);
  }

  function wirePointer() {
    const down: Record<string, { x: number; y: number }> = {};
    let press: { x: number; y: number; moved: boolean; touch: boolean } | null = null;
    let gap = 0;
    let mid = { x: 0, y: 0 };

    const local = function (e: { clientX: number; clientY: number }) {
      const box = canvas.getBoundingClientRect();
      return { x: e.clientX - box.left, y: e.clientY - box.top };
    };
    const fingers = function () {
      return Object.keys(down).map(function (id) { return down[id]; });
    };
    const measure = function () {
      const f = fingers();
      gap = Math.hypot(f[0].x - f[1].x, f[0].y - f[1].y);
      mid = { x: (f[0].x + f[1].x) / 2, y: (f[0].y + f[1].y) / 2 };
    };
    const hover = function (id: string) {
      if (id === hoverId) return;
      hoverId = id;
      canvas.style.cursor = id ? 'pointer' : '';
      schedule();
    };

    canvas.addEventListener('pointerdown', function (e) {
      if (e.pointerType === 'mouse' && e.button !== 0) return;
      const at = local(e);
      down[e.pointerId] = at;
      try { canvas.setPointerCapture(e.pointerId); } catch (_e) { /* a pointer that is already gone */ }
      if (fingers().length === 1) {
        press = { x: at.x, y: at.y, moved: false, touch: e.pointerType === 'touch' };
      } else {
        if (press) press.moved = true;
        if (fingers().length === 2) measure();
      }
    });

    canvas.addEventListener('pointermove', function (e) {
      const at = local(e);
      const was = down[e.pointerId];
      if (!was) {
        if (e.pointerType === 'mouse') {
          const dot = pick(dots, at.x, at.y, 8);
          hover(dot ? dot.id : '');
        }
        return;
      }
      const count = fingers().length;
      if (count === 1) {
        if (press && !press.moved && Math.hypot(at.x - press.x, at.y - press.y) < SLOP) return;
        if (press) press.moved = true;
        down[e.pointerId] = at;
        cam = turned(cam, (at.x - was.x) * DRAG_TURN, (at.y - was.y) * DRAG_TILT);
        schedule();
        return;
      }
      down[e.pointerId] = at;
      if (count !== 2) return;
      // Two fingers: apart or together to close in or back off, and along
      // together to push the picture.
      const wasGap = gap;
      const wasMid = mid;
      measure();
      const width = canvas.clientWidth;
      const height = canvas.clientHeight;
      const fit = fitScale(width, height, scene.range);
      if (wasGap > 0 && gap > 0) {
        cam = zoomed(cam, gap / wasGap, mid.x - width / 2, mid.y - height / 2, fit, scene.range);
      }
      cam = panned(cam, mid.x - wasMid.x, mid.y - wasMid.y, fit * cam.zoom, scene.range);
      schedule();
    });

    const lift = function (e: PointerEvent) {
      if (!down[e.pointerId]) return;
      delete down[e.pointerId];
      try { canvas.releasePointerCapture(e.pointerId); } catch (_e) { /* never held */ }
      gap = 0;
    };
    canvas.addEventListener('pointerup', lift);
    canvas.addEventListener('pointercancel', function (e) {
      if (press) press.moved = true;
      lift(e);
    });
    canvas.addEventListener('pointerleave', function () { hover(''); });

    // A tap, not a drag: the first on a mark chooses it, the next opens its
    // menu, and one on nothing lets go of what was chosen.
    canvas.addEventListener('click', function (e) {
      const tap = press;
      press = null;
      if (tap && tap.moved) return;
      const at = local(e);
      const dot = pick(dots, at.x, at.y, tap && tap.touch ? 20 : 10);
      if (!dot) {
        select('');
        return;
      }
      if (dot.id !== selectedId) {
        select(dot.id);
        return;
      }
      // The page closes a menu on any click that reaches it.
      e.stopPropagation();
      openMenu(dot.id, e.clientX, e.clientY);
    });

    canvas.addEventListener('contextmenu', function (e) {
      const at = local(e);
      const dot = pick(dots, at.x, at.y, 10);
      if (!dot) return;
      e.preventDefault();
      e.stopPropagation();
      select(dot.id);
      openMenu(dot.id, e.clientX, e.clientY);
    });

    canvas.addEventListener('wheel', function (e) {
      e.preventDefault();
      const at = local(e);
      const lines = e.deltaMode === 1 ? 33 : (e.deltaMode === 2 ? 400 : 1);
      const turn = clamp(e.deltaY * lines, -300, 300);
      zoomBy(Math.exp(-turn * 0.0022), at.x - canvas.clientWidth / 2, at.y - canvas.clientHeight / 2);
    }, { passive: false });
  }

  function wireButtons() {
    const on = function (id: string, fn: (btn: HTMLElement, e: Event) => void) {
      const btn = document.getElementById(id);
      if (btn) btn.addEventListener('click', function (e) { fn(btn, e); });
    };
    const turn = function (yaw: number, tilt: number) {
      return function () {
        cam = turned(cam, yaw, tilt);
        schedule();
      };
    };
    const step = function (dir: number) {
      return function () {
        const next = stepFrom(scene.roots, selectedId, dir);
        if (!next) return;
        reveal(next);
        select(next);
      };
    };
    on('objects-view-left', turn(YAW_STEP, 0));
    on('objects-view-right', turn(-YAW_STEP, 0));
    on('objects-view-raise', turn(0, TILT_STEP));
    on('objects-view-lower', turn(0, -TILT_STEP));
    on('objects-view-in', function () { zoomStep(ZOOM_STEP); });
    on('objects-view-out', function () { zoomStep(1 / ZOOM_STEP); });
    on('objects-view-reset', function () {
      fitW = canvas.clientWidth;
      fitH = canvas.clientHeight;
      cam = home(fitW, fitH);
      schedule();
    });
    on('objects-view-prev', step(-1));
    on('objects-view-next', step(1));
    on('objects-view-actions', function (btn, e) {
      e.stopPropagation();
      openChosenMenu(btn);
    });
  }

  function init(options?: Hooks) {
    hooks = options || {};
    canvas = document.getElementById('objects-view-canvas') as HTMLCanvasElement | null;
    if (!canvas || !canvas.getContext) return;
    ctx = canvas.getContext('2d');
    if (!ctx) return;
    wirePointer();
    wireButtons();
    window.addEventListener('resize', schedule);
    if (typeof ResizeObserver !== 'undefined') {
      new ResizeObserver(schedule).observe(canvas);
    }
    // The theme and the reading direction are set on the page's root.
    if (typeof MutationObserver !== 'undefined') {
      new MutationObserver(function () {
        if (!shown) return;
        paintCaption();
        schedule();
      }).observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme', 'class', 'dir'] });
    }
  }

  // What to draw, from the panel: the point the list was measured from, the
  // range, the roots the list would show, and the list's own word for why
  // there are none.
  function update(next: { origin?: any; range?: number; roots?: any[]; note?: string }) {
    const origin = next && isPoint(next.origin) ? next.origin : null;
    scene = {
      origin: origin,
      range: (next && Number(next.range)) || 32,
      roots: origin && next.roots ? next.roots : [],
      note: (next && next.note) || ''
    };
    if (selectedId && !find(scene.roots, selectedId)) selectedId = '';
    if (hoverId && !find(scene.roots, hoverId)) hoverId = '';
    cam = held(cam, scene.range);
    if (!shown) return;
    paintCaption();
    schedule();
  }

  function setShown(on: boolean) {
    shown = !!on;
    if (!shown) return;
    paintCaption();
    schedule();
  }

  return {
    init: init,
    update: update,
    setShown: setShown,
    marks: function () { return dots.slice(); },
    chosen: function () { return selectedId; },
    camera: function () { return Object.assign({}, cam); },
    home: home,
    project: project,
    planeStep: planeStep,
    fitScale: fitScale,
    turned: turned,
    zoomed: zoomed,
    panned: panned,
    rootOf: rootOf,
    walk: walk,
    stepFrom: stepFrom,
    rings: rings,
    place: place,
    pick: pick,
    riseText: riseText
  };
})();

window.BeeInteractView = BeeInteractView;
