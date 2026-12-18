"use strict";
const DATA = /*DATA*/null;
const SVGNS = "http://www.w3.org/2000/svg";

// ------------------------------------------------------------------ formatting
const nf = (d) => new Intl.NumberFormat("en-US", { maximumFractionDigits: d, minimumFractionDigits: d });
function compact(v) {
  const a = Math.abs(v);
  if (a >= 1e6) return nf(a >= 1e7 ? 0 : 1).format(v / 1e6) + "M";
  if (a >= 1e4) return nf(a >= 1e5 ? 0 : 1).format(v / 1e3) + "K";
  if (a >= 100) return nf(0).format(v);
  if (a >= 10) return nf(1).format(v);
  return nf(a >= 1 ? 2 : 3).format(v);
}
const fmtRps = (v) => compact(v) + " req/s";
function fmtMs(v) { return v >= 1000 ? nf(2).format(v / 1000) + " s" : (v >= 100 ? nf(0) : v >= 10 ? nf(1) : nf(2)).format(v) + " ms"; }
function fmtS(v) { return (v >= 100 ? nf(1) : v >= 1 ? nf(2) : nf(3)).format(v) + " s"; }
function fmtNs(v) {
  if (v >= 1e9) return nf(v >= 1e10 ? 0 : 1).format(v / 1e9) + " s";
  if (v >= 1e6) return (v >= 1e8 ? nf(0) : nf(1)).format(v / 1e6) + " ms";
  if (v >= 1e3) return (v >= 1e5 ? nf(0) : nf(1)).format(v / 1e3) + " µs";
  return nf(1).format(v) + " ns";
}
function fmtX(x) {
  if (x >= 1e6) return "×" + nf(1).format(x / 1e6) + "M";
  if (x >= 1000) return "×" + nf(0).format(x);
  if (x >= 10) return "×" + nf(0).format(x);
  return "×" + nf(x >= 1 ? 1 : 2).format(x);
}
const fmtMB = (v) => nf(v >= 100 ? 0 : 1).format(v) + " MB";
const pct = (v) => nf(v === 1 ? 0 : 1).format(v * 100) + "%";

// ------------------------------------------------------------------ dom helpers
function el(tag, attrs = {}, parent) {
  const n = document.createElementNS(SVGNS, tag);
  for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
  if (parent) parent.appendChild(n);
  return n;
}
function text(parent, x, y, s, attrs = {}) {
  const t = el("text", { x, y, ...attrs }, parent);
  t.textContent = s;
  return t;
}
function fitText(t, maxW) {
  if (t.getComputedTextLength() <= maxW) return;
  const full = t.textContent;
  t.appendChild(el("title")).textContent = full;
  let s = full;
  while (s.length > 4 && t.getComputedTextLength() > maxW) {
    s = s.slice(0, -2);
    t.firstChild.nodeValue = s + "…";
  }
}
function h(tag, props = {}, ...kids) {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k === "class") n.className = v; else if (k === "text") n.textContent = v; else n.setAttribute(k, v);
  }
  for (const k of kids) if (k != null) n.append(k);
  return n;
}

// ------------------------------------------------------------------ tooltip
const tip = document.getElementById("tooltip");
function showTip(evt, build, anchor) {
  tip.replaceChildren();
  build(tip);
  tip.style.display = "block";
  let x, y;
  if (evt && evt.clientX !== undefined && evt.type !== "focus") { x = evt.clientX + 14; y = evt.clientY + 14; }
  else { const r = anchor.getBoundingClientRect(); x = r.left + r.width * 0.55; y = r.bottom + 6; }
  const w = tip.offsetWidth, hgt = tip.offsetHeight;
  if (x + w > innerWidth - 8) x = Math.max(8, x - w - 28);
  if (y + hgt > innerHeight - 8) y = Math.max(8, y - hgt - 28);
  tip.style.left = x + "px"; tip.style.top = y + "px";
}
const hideTip = () => { tip.style.display = "none"; };
function tipTitle(t, s, sub) {
  const d = h("div", { class: "t-title", text: s });
  t.append(d);
  if (sub) t.append(h("div", { class: "t-sub", text: sub }));
}
function tipRow(t, color, value, name) {
  const key = h("span", { class: "t-key" });
  key.style.background = color;
  t.append(h("div", { class: "t-row" }, key, h("b", { text: value }), h("span", { class: "t-sub", text: name })));
}
function tipNote(t, s) { if (s) t.append(h("div", { class: "t-note", text: s })); }
const css = (name) => getComputedStyle(document.querySelector(".viz-root")).getPropertyValue(name).trim();

// ------------------------------------------------------------------ scales
function logScale(min, max, x0, x1) {
  const lo = Math.floor(Math.log10(min)), hi = Math.ceil(Math.log10(max));
  const f = (v) => x0 + (Math.log10(v) - lo) / (hi - lo) * (x1 - x0);
  const ticks = [];
  for (let k = lo; k <= hi; k++) ticks.push(10 ** k);
  return { f, ticks };
}

// ------------------------------------------------------------------ charts
// rows: {label, sub?, group?, a?, b?, who?, note?, flag?}; a = Django, b = Rust.
function dumbbell(host, rows, o) {
  const draw = () => {
    host.replaceChildren();
    const W = host.clientWidth, narrow = W < 600;
    const rowH = narrow ? 44 : 26, groupH = 30, top = 4, axisH = 24;
    const labelW = narrow ? 0 : Math.min(360, W * 0.38), ratioW = o.ratio === false ? 72 : 64;
    const x0 = labelW + 10, x1 = W - ratioW - 8;
    const vals = rows.flatMap((r) => [r.a, r.b]).filter((v) => v != null && v > 0);
    const sc = logScale(Math.min(...vals), Math.max(...vals), x0, x1);
    const nGroups = new Set(rows.map((r) => r.group).filter(Boolean)).size;
    const H = top + rows.length * rowH + nGroups * groupH + axisH;
    const svg = el("svg", { viewBox: `0 0 ${W} ${H}`, height: H, role: "img", "aria-label": o.aria }, host);
    const grid = el("g", {}, svg), marks = el("g", {}, svg);
    let y = top, lastGroup = null;
    for (const r of rows) {
      if (r.group && r.group !== lastGroup) {
        lastGroup = r.group;
        text(marks, 0, y + groupH - 9, r.group, { class: "group" });
        y += groupH;
      }
      const g = el("g", { class: "row", tabindex: 0, role: "listitem", "aria-label": o.aria_row(r) }, marks);
      el("rect", { class: "hit", x: 0, y, width: W, height: rowH, rx: 4, fill: "transparent" }, g);
      const cy = narrow ? y + rowH - 12 : y + rowH / 2;
      const lab = text(g, narrow ? 0 : 0, narrow ? y + 15 : cy + 4, r.label);
      fitText(lab, narrow ? W - ratioW : labelW - 4);
      if (r.flag) text(g, narrow ? W - ratioW - 14 : labelW - 2, narrow ? y + 15 : cy + 4, r.flag, { class: "muted", "text-anchor": "end" });
      const xa = r.a != null ? sc.f(r.a) : null, xb = r.b != null ? sc.f(r.b) : null;
      if (xa != null && xb != null) {
        el("line", { x1: xa, x2: xb, y1: cy, y2: cy, stroke: css("--axis"), "stroke-width": 2, "stroke-linecap": "round" }, g);
      }
      for (const [x, who] of [[xa, "django"], [xb, "rust"]]) {
        if (x == null) continue;
        el("circle", { cx: x, cy, r: 5.5, fill: css(`--${r.who || who}`), stroke: css("--surface-1"), "stroke-width": 2 }, g);
      }
      if (o.ratio !== false && r.a && r.b) {
        const x = o.better === "lower" ? r.a / r.b : r.b / r.a;
        text(g, W, cy + 4, fmtX(x), { "text-anchor": "end", "font-weight": 600 });
      } else if (o.ratio === false) {
        text(g, W, cy + 4, o.fmt(r.a ?? r.b), { "text-anchor": "end" });
      }
      const show = (e) => showTip(e, (t) => o.tip(t, r), g);
      g.addEventListener("pointermove", show);
      g.addEventListener("pointerleave", hideTip);
      g.addEventListener("focus", show);
      g.addEventListener("blur", hideTip);
      y += rowH;
    }
    for (const t of sc.ticks) {
      const x = sc.f(t);
      el("line", { x1: x, x2: x, y1: top, y2: y, stroke: css("--grid"), "stroke-width": 1 }, grid);
      text(grid, x, y + 16, o.tick(t), { class: "tick", "text-anchor": "middle" });
    }
    el("line", { x1: x0, x2: x1, y1: y, y2: y, stroke: css("--axis"), "stroke-width": 1 }, grid);
    svg.setAttribute("role", "list");
  };
  draw();
  watch(host, draw);
}

// rows: {label, v, who?, note?}; bars grow from `base` (1 on a log scale, 0 on a linear one).
function bars(host, rows, o) {
  const draw = () => {
    host.replaceChildren();
    const W = host.clientWidth, narrow = W < 600;
    const rowH = narrow ? 40 : 28, top = 4, axisH = o.axis === false ? 6 : 24;
    const labelW = narrow ? 0 : Math.min(300, W * 0.32), valW = 84;
    const x0 = labelW + 10, x1 = W - valW;
    const max = Math.max(...rows.map((r) => r.v));
    const sc = o.log ? logScale(1, max, x0, x1)
      : { f: (v) => x0 + v / (max * 1.02) * (x1 - x0), ticks: [] };
    const H = top + rows.length * rowH + axisH;
    const svg = el("svg", { viewBox: `0 0 ${W} ${H}`, height: H, role: "list", "aria-label": o.aria }, host);
    const grid = el("g", {}, svg), marks = el("g", {}, svg);
    let y = top;
    for (const r of rows) {
      const g = el("g", { class: "row", tabindex: 0, role: "listitem", "aria-label": `${r.label}: ${o.fmt(r.v)}` }, marks);
      el("rect", { class: "hit", x: 0, y, width: W, height: rowH, rx: 4, fill: "transparent" }, g);
      const by = narrow ? y + rowH - 16 : y + (rowH - 14) / 2;
      const lab = text(g, 0, narrow ? y + 14 : y + rowH / 2 + 4, r.label);
      fitText(lab, narrow ? W - valW : labelW - 4);
      const xe = sc.f(Math.max(r.v, o.log ? 1 : 0)), w = Math.max(2, xe - x0);
      // 4px rounded data end, square at the baseline
      const rr = Math.min(4, w / 2), bh = 14;
      el("path", {
        d: `M${x0},${by} H${x0 + w - rr} Q${x0 + w},${by} ${x0 + w},${by + rr} V${by + bh - rr} Q${x0 + w},${by + bh} ${x0 + w - rr},${by + bh} H${x0} Z`,
        fill: css(`--${r.who || "rust"}`),
      }, g);
      text(g, x0 + w + 6, by + 11, o.fmt(r.v), { "font-weight": 600 });
      if (o.tip) {
        const show = (e) => showTip(e, (t) => o.tip(t, r), g);
        g.addEventListener("pointermove", show);
        g.addEventListener("pointerleave", hideTip);
        g.addEventListener("focus", show);
        g.addEventListener("blur", hideTip);
      }
      y += rowH;
    }
    el("line", { x1: x0, x2: x0, y1: top, y2: y, stroke: css("--axis"), "stroke-width": 1 }, grid);
    if (o.axis !== false) {
      for (const t of sc.ticks) {
        const x = sc.f(t);
        if (t > 1) el("line", { x1: x, x2: x, y1: top, y2: y, stroke: css("--grid"), "stroke-width": 1 }, grid);
        text(grid, x, y + 16, o.tick(t), { class: "tick", "text-anchor": "middle" });
      }
    }
  };
  draw();
  watch(host, draw);
}

function watch(host, draw) {
  let w = host.clientWidth;
  new ResizeObserver(() => { if (host.clientWidth !== w) { w = host.clientWidth; draw(); } }).observe(host);
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", draw);
}

function table(hostId, head, rows) {
  const t = h("table");
  const tr = h("tr");
  head.forEach(([label, num]) => tr.append(h("th", { class: num ? "num" : "", text: label, scope: "col" })));
  t.append(h("thead", {}, tr));
  const tb = h("tbody");
  for (const r of rows) {
    const row = h("tr");
    r.forEach((c, i) => row.append(h("td", { class: head[i][1] ? "num" : "", text: c ?? "" })));
    tb.append(row);
  }
  t.append(tb);
  document.getElementById(hostId).append(t);
}

function legend(sel, a, b) {
  for (const n of document.querySelectorAll(sel)) {
    for (const [name, v] of [[a, "--django"], [b, "--rust"]]) {
      const i = h("i");
      i.style.background = `var(${v})`;
      n.append(h("span", {}, i, name));
    }
  }
}

