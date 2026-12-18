
// ------------------------------------------------------------------ wave 1
(() => {
  const W1 = D.wave1;
  if (!W1) return;
  document.getElementById("wave1").hidden = false;
  const MIX = { public: "Public reads on the benchmark data", seeded: "Reads that need the wave 1 data layer" };
  document.getElementById("lede").textContent +=
    ` Wave 1 adds the public reads: events, jobs, career lab, interest groups, boards, calendars, colleges, locations and partners.`;
  tile("Faster on wave 1 reads", nf(0).format(W1.wall_dj / W1.wall_rs) + "×",
    `${fmtS(W1.wall_dj)} with Django dev, ${fmtS(W1.wall_rs)} with the final Rust build, ${nf(0).format(W1.requests)} requests`);
  document.getElementById("w1-sub").textContent =
    `${W1.scenarios.length} GET request mixes, each sent a fixed number of times by 16 concurrent clients, first to Django dev, then to Rust, ` +
    `on a fresh copy of the 50,001-user benchmark database. Run ${W1.at}. Throughput gain, geometric mean over the mixes: ${fmtX(W1.geomean)}.`;

  // Stages: Django beside each Rust build.
  dumbbell(document.getElementById("w1-stages"), W1.stages.map((s) => ({ label: s.label, a: s.dj_wall_s, b: s.wall_s, s })), {
    better: "lower", tick: (t) => compact(t) + " s", aria: "Wall time of the wave 1 workload per Rust build, with Django beside it",
    aria_row: (r) => `${r.label}: Rust ${fmtS(r.b)}, Django ${fmtS(r.a)}`,
    tip: (t, r) => { tipTitle(t, r.label, r.s.detail); tipRow(t, css("--django"), fmtS(r.a), "Django dev, same run");
      tipRow(t, css("--rust"), fmtS(r.b), "Rust"); tipRow(t, css("--rust"), fmtMB(r.s.peak_rss_mb), "Rust peak memory");
      tipNote(t, fmtX(r.a / r.b) + " faster"); },
  });
  table("w1-stages-table", [["Build", 0], ["Detail", 0], ["Rust", 1], ["Django, same run", 1], ["Faster", 1], ["Rust peak memory", 1], ["Django peak memory", 1]],
    W1.stages.map((s) => [s.label, s.detail, fmtS(s.wall_s), fmtS(s.dj_wall_s), fmtX(s.dj_wall_s / s.wall_s), fmtMB(s.peak_rss_mb), fmtMB(s.dj_peak_rss_mb)]));

  // Every scenario, grouped by mix, with the same measures as the per-operation chart.
  let m1 = "rps";
  const host = document.getElementById("w1-controls");
  for (const [k, m] of Object.entries(MEASURES)) {
    const b = h("button", { type: "button", "aria-pressed": String(k === m1), text: m.name });
    b.addEventListener("click", () => { m1 = k; for (const x of host.children) x.setAttribute("aria-pressed", String(x === b)); draw(); });
    host.append(b);
  }
  function draw() {
    const m = MEASURES[m1];
    document.getElementById("w1-caption").textContent = m.cap + " The number at the right is the gain.";
    const rows = W1.scenarios.map((s) => ({ label: s.label, group: MIX[s.mix], a: s.dj[m.key], b: s.rs[m.key], s,
      flag: s.dj.ok < 0.999 || s.rs.ok < 0.999 ? "⚠" : "" }));
    dumbbell(document.getElementById("w1-scenarios"), rows, {
      better: m.better, tick: m.tick, aria: `${m.name} per wave 1 request mix, Django dev and Rust`,
      aria_row: (r) => `${r.label}: Django ${m.fmt(r.a)}, Rust ${m.fmt(r.b)}`,
      tip: (t, r) => {
        tipTitle(t, r.label, `${r.s.name} · ${nf(0).format(r.s.dj.n)} requests`);
        tipRow(t, css("--django"), m.fmt(r.a), `Django dev, ${pct(r.s.dj.ok)} 2xx`);
        tipRow(t, css("--rust"), m.fmt(r.b), `Rust, ${pct(r.s.rs.ok)} 2xx`);
        tipNote(t, (m.better === "lower" ? fmtX(r.a / r.b) : fmtX(r.b / r.a)) + (m.better === "lower" ? " less" : " more"));
      },
    });
  }
  draw();
  table("w1-table",
    [["Request mix", 0], ["Data", 0], ["Requests", 1], ["Django req/s", 1], ["Rust req/s", 1], ["Gain", 1], ["Django p50", 1], ["Rust p50", 1],
     ["Django p99", 1], ["Rust p99", 1], ["Django CPU/req", 1], ["Rust CPU/req", 1], ["Django 2xx", 1], ["Rust 2xx", 1]],
    W1.scenarios.map((s) => [s.label, s.mix, nf(0).format(s.dj.n), compact(s.dj.rps), compact(s.rs.rps), fmtX(s.rs.rps / s.dj.rps),
      fmtMs(s.dj.p50), fmtMs(s.rs.p50), fmtMs(s.dj.p99), fmtMs(s.rs.p99), fmtMs(s.dj.cpu), fmtMs(s.rs.cpu), pct(s.dj.ok), pct(s.rs.ok)]));

  const add = (s) => document.getElementById("method").append(h("li", { text: s }));
  add(`Wave 1: tools/bench_wave1.py sends each request mix a fixed number of times (oha, 16 clients) to Django dev and then to Rust, ` +
      `on a fresh copy of the benchmark database; the mixes that need events, jobs, colleges and partners run on a copy with the wave 1 data layer (tools/seed_w1.py). ` +
      `Rust runs with its per-client rate limits raised (MULEARN_RS_THROTTLE_FACTOR), because every request comes from one address and Django has no limit on these routes.`);
  if (D.parity && D.parity.waves) {
    const w = Object.entries(D.parity.waves).map(([k, c]) =>
      `${k.replace("wave", "wave ")}: ${nf(0).format((c.MATCH || 0) + (c.INTENDED || 0) + (c.REGRESSION || 0))} requests, ${nf(0).format(c.REGRESSION || 0)} regressions`);
    add(`Parity per wave: ${w.join("; ")}.`);
  }
})();
