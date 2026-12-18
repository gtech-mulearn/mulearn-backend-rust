// ------------------------------------------------------------------ page
const D = DATA, H = D.headline, M = D.meta;
document.getElementById("lede").textContent =
  `Wave 0 of the migration: the authserver proxies, the leaderboards and 21 profile operations (${H.ops} measured operations). ` +
  `Django dev against the Rust service on the same MySQL copy and the same machine (${M.machine}).`;

const kpis = document.getElementById("kpis");
function tile(label, value, detail, hero) {
  kpis.append(h("div", { class: "tile" + (hero ? " hero-tile" : "") },
    h("div", { class: "label", text: label }), h("div", { class: "value", text: value }), h("div", { class: "detail", text: detail })));
}
const st = D.stages;
tile("Faster on the fixed workload", nf(0).format(H.workload_x) + "×",
  `${fmtS(st[0].wall_s)} with Django dev, ${fmtS(st[st.length - 1].wall_s)} with the final Rust build`, true);
tile("Throughput gain per operation", fmtX(H.ops_geomean), `geometric mean over ${H.ops} operations`);
tile("Peak memory on the workload", `${fmtMB(H.rss_rs)}`, `against ${fmtMB(H.rss_dj)} for Django's workers`);
if (D.parity) {
  tile("Parity regressions", nf(0).format(D.parity.REGRESSION || 0),
    `${nf(0).format(D.parity.requests)} requests over ${D.parity.seeds} seeds: ${nf(0).format(D.parity.MATCH || 0)} match, ${nf(0).format(D.parity.INTENDED || 0)} intended fixes`);
} else {
  tile("CPU time per request", fmtX(H.cpu_median_x), "median over the operations");
}

legend("[data-legend]", "Django dev", "Rust");
legend("[data-legend-py]", "Django (Python " + (M.python || "") + ")", "Rust");

// Stages
dumbbell(document.getElementById("stages"),
  st.map((s) => s.who === "django" ? { label: s.label, a: s.wall_s, who: "django", s } : { label: s.label, b: s.wall_s, who: "rust", s }),
  {
    ratio: false, fmt: fmtS, tick: (t) => compact(t) + " s", aria: "Wall time of the workload per build",
    aria_row: (r) => `${r.label}: ${fmtS(r.s.wall_s)}`,
    tip: (t, r) => { tipTitle(t, r.label, r.s.detail); tipRow(t, css(`--${r.who}`), fmtS(r.s.wall_s), "wall time");
      tipRow(t, css(`--${r.who}`), fmtMB(r.s.peak_rss_mb), "peak memory");
      if (r.who === "rust") tipNote(t, `${nf(0).format(st[0].wall_s / r.s.wall_s)}× faster than Django dev`); },
  });
table("stages-table", [["Build", 0], ["Detail", 0], ["Wall time", 1], ["Peak memory", 1], ["Idle memory", 1], ["vs Django", 1]],
  st.map((s) => [s.label, s.detail, fmtS(s.wall_s), fmtMB(s.peak_rss_mb), fmtMB(s.idle_rss_mb), s.who === "django" ? "" : fmtX(st[0].wall_s / s.wall_s)]));

// Scenarios
const scen = [...D.scenarios].sort((p, q) => q.dj_s / q.rs_s - p.dj_s / p.rs_s);
dumbbell(document.getElementById("scenarios"), scen.map((s) => ({ label: s.label, a: s.dj_s, b: s.rs_s, s })), {
  better: "lower", tick: (t) => compact(t) + " s", aria: "Seconds per request mix, Django dev and Rust",
  aria_row: (r) => `${r.label}: Django ${fmtS(r.a)}, Rust ${fmtS(r.b)}`,
  tip: (t, r) => { tipTitle(t, r.label); tipRow(t, css("--django"), fmtS(r.a), "Django dev"); tipRow(t, css("--rust"), fmtS(r.b), "Rust");
    tipNote(t, fmtX(r.a / r.b) + " faster"); },
});
table("scenarios-table", [["Request mix", 0], ["Django dev", 1], ["Rust", 1], ["Faster", 1]],
  scen.map((s) => [s.label, fmtS(s.dj_s), fmtS(s.rs_s), fmtX(s.dj_s / s.rs_s)]));

// Operations
document.getElementById("ops-sub").textContent =
  `Each operation is called for ${nf(0).format(M.duration_s)} s by ${M.concurrency} concurrent clients, first on Django dev, then on Rust, ` +
  `on a fresh copy of the benchmark database. Throughput counts every answer, including errors; the tooltip and the table give the share of 2xx answers.`;
const MEASURES = {
  rps: { name: "Throughput", key: "rps", better: "higher", fmt: fmtRps, tick: compact, cap: "Requests per second, log scale. Higher is better." },
  p50: { name: "Median latency", key: "p50", better: "lower", fmt: fmtMs, tick: (t) => compact(t) + " ms", cap: "Median time to answer, log scale. Lower is better." },
  p99: { name: "99th percentile", key: "p99", better: "lower", fmt: fmtMs, tick: (t) => compact(t) + " ms", cap: "99th-percentile time to answer, log scale. Lower is better." },
  cpu: { name: "CPU per request", key: "cpu", better: "lower", fmt: fmtMs, tick: (t) => compact(t) + " ms", cap: "Server CPU time per answered request, log scale. Lower is better." },
};
const opLabel = (o) => `${o.method} ${o.route}${o.variant ? " · " + o.variant : ""}`;
const MODULE_NAMES = { leaderboard: "Leaderboard", identity: "Identity (authserver proxies)", profile: "Profile" };
let measure = "rps";
const controls = document.getElementById("ops-controls");
for (const [k, m] of Object.entries(MEASURES)) {
  const b = h("button", { type: "button", "aria-pressed": String(k === measure), text: m.name });
  b.addEventListener("click", () => { measure = k; for (const x of controls.children) x.setAttribute("aria-pressed", String(x === b)); drawOps(); });
  controls.append(b);
}
function drawOps() {
  const m = MEASURES[measure];
  document.getElementById("ops-caption").textContent = m.cap + " The number at the right is the gain.";
  const rows = D.ops.map((o) => ({
    label: opLabel(o), group: MODULE_NAMES[o.module] || o.module, a: o.dj[m.key], b: o.rs[m.key], o,
    flag: o.dj.ok < 0.999 || o.rs.ok < 0.999 ? "⚠" : (o.note ? "*" : ""),
  }));
  dumbbell(document.getElementById("ops"), rows, {
    better: m.better, tick: m.tick, aria: `${m.name} per operation, Django dev and Rust`,
    aria_row: (r) => `${r.label}: Django ${m.fmt(r.a)}, Rust ${m.fmt(r.b)}`,
    tip: (t, r) => {
      tipTitle(t, r.label, `${r.o.module} · ${r.o.service} · ${r.o.auth ? "login" : "no login"} · ${r.o.kind}`);
      tipRow(t, css("--django"), m.fmt(r.a), `Django dev, ${pct(r.o.dj.ok)} 2xx`);
      tipRow(t, css("--rust"), m.fmt(r.b), `Rust, ${pct(r.o.rs.ok)} 2xx`);
      tipNote(t, (m.better === "lower" ? fmtX(r.a / r.b) : fmtX(r.b / r.a)) + (m.better === "lower" ? " less" : " more"));
      tipNote(t, r.o.note);
    },
  });
}
drawOps();
table("ops-table",
  [["Operation", 0], ["Module · service", 0], ["Django req/s", 1], ["Rust req/s", 1], ["Gain", 1], ["Django p50", 1], ["Rust p50", 1],
   ["Django p99", 1], ["Rust p99", 1], ["Django CPU/req", 1], ["Rust CPU/req", 1], ["Django 2xx", 1], ["Rust 2xx", 1], ["Note", 0]],
  D.ops.map((o) => [opLabel(o), `${o.module} · ${o.service}`, compact(o.dj.rps), compact(o.rs.rps), fmtX(o.rs.rps / o.dj.rps),
    fmtMs(o.dj.p50), fmtMs(o.rs.p50), fmtMs(o.dj.p99), fmtMs(o.rs.p99), fmtMs(o.dj.cpu), fmtMs(o.rs.cpu), pct(o.dj.ok), pct(o.rs.ok), o.note]));

// Rollups
const rollTip = (t, r) => { tipTitle(t, r.label, `${r.ops} operation${r.ops === 1 ? "" : "s"}`); tipRow(t, css("--rust"), fmtX(r.v), "geometric mean throughput gain"); };
bars(document.getElementById("modules"), D.modules.map((r) => ({ label: MODULE_NAMES[r.label] || r.label, v: r.x, ops: r.ops })),
  { log: true, fmt: fmtX, tick: (t) => "×" + compact(t), aria: "Throughput gain per module", tip: rollTip });
bars(document.getElementById("services"), D.services.map((r) => ({ label: r.label, v: r.x, ops: r.ops })),
  { log: true, fmt: fmtX, tick: (t) => "×" + compact(t), aria: "Throughput gain per service", tip: rollTip });
table("rollup-table", [["Group", 0], ["Operations", 1], ["Geometric mean gain", 1]],
  [...D.modules.map((r) => [MODULE_NAMES[r.label] || r.label, String(r.ops), fmtX(r.x)]),
   ...D.services.map((r) => [r.label, String(r.ops), fmtX(r.x)])]);

// Functions
document.getElementById("micro-sub").textContent =
  `Each Django function is imported from dev's own code and timed in the Django virtualenv (Python ${M.python}, Django ${M.django}); ` +
  `each Rust port is timed in a release build. Both read the same exported data (the ${nf(0).format(M.board_rows)}-row student board) ` +
  `and use the same method: calibrated batches, 11 of them, median time per call.`;
dumbbell(document.getElementById("micro"), D.micro.map((m) => ({ label: m.label, a: m.py_ns, b: m.rs_ns, flag: m.fair ? "" : "≠", m })), {
  better: "lower", tick: (t) => fmtNs(t).replace(".0 ", " "), aria: "Time per call, Django and Rust",
  aria_row: (r) => `${r.label}: Django ${fmtNs(r.a)}, Rust ${fmtNs(r.b)}${r.m.fair ? "" : ", different work"}`,
  tip: (t, r) => { tipTitle(t, r.label, r.m.case); tipRow(t, css("--django"), fmtNs(r.a), "Django"); tipRow(t, css("--rust"), fmtNs(r.b), "Rust");
    tipNote(t, r.a >= r.b ? fmtX(r.a / r.b) + " faster" : `Rust takes ${fmtX(r.b / r.a).slice(1)}× as long`); tipNote(t, r.m.note); },
});
table("micro-table", [["Function", 0], ["Case", 0], ["Django", 1], ["Rust", 1], ["Ratio", 1], ["Same work", 0], ["Note", 0]],
  D.micro.map((m) => [m.label, m.case, fmtNs(m.py_ns), fmtNs(m.rs_ns), fmtX(m.py_ns / m.rs_ns), m.fair ? "yes" : "no", m.note]));

// Memory
bars(document.getElementById("memory"), st.map((s) => ({ label: s.label, v: s.peak_rss_mb, who: s.who })),
  { log: false, axis: false, fmt: fmtMB, aria: "Peak memory per build" });
table("memory-table", [["Build", 0], ["Peak memory", 1], ["Idle memory", 1]], st.map((s) => [s.label, fmtMB(s.peak_rss_mb), fmtMB(s.idle_rss_mb)]));
document.getElementById("memory-note").textContent =
  `In the longer per-operation run, which also exercises every cache and every write, the process peaks were ` +
  `${fmtMB(H.run_rss_dj)} for Django's workers and ${fmtMB(H.run_rss_rs)} for Rust.`;

// Method
const method = [
  `Machine: ${M.machine}. Database: ${M.db}, a local copy of the dev database plus seeded data; nothing touched a shared server.`,
  `Django dev ran under gunicorn with 12 workers × 4 threads and its Redis cache; Rust ran as one process. Both used the same database copy, the same Redis and the same local fakes for the authserver and the Discord webhook.`,
  `Fixed workload: 11 request mixes at 16 concurrent clients; Rust stages from the first safe port to fat LTO with profile-guided optimisation. The last two stages are the median of 5 interleaved runs.`,
  `Per-operation run: ${M.ops_db}, ${nf(0).format(M.duration_s)} s per operation per server, ${M.concurrency} clients, the PGO build. CPU time per request is the server's CPU time over the run divided by the requests it answered.`,
  `Leaderboards and ranks in Rust come from an in-memory snapshot rebuilt every 60 s (ADR 0006, ADR 0016); Django ranks with SQL on every request. Mentor boards are cached for 60 s per id.`,
  `Rows marked ⚠ had error answers on one side: Django answered some requests with 500 under this load (see each row's note). Rows marked * carry a note.`,
  `Function cases marked ≠ compare different work on purpose or by construction; their ratio is not a like-for-like speedup.`,
  `Results: bench/results/ (bench_*_warm.json, ops.json, micro_py.json, micro_rs.json, parity.json). This page: tools/perf_report.py. Per-operation run ${M.ops_at}; function run ${M.micro_at}.`,
];
const ul = document.getElementById("method");
for (const s of method) ul.append(h("li", { text: s }));
