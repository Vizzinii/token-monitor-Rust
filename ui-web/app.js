/*
 * tokenmon Tauri PoC — frontend logic.
 * Chart geometry (bar layout, GitHub-style heatmap, ISO metric blocks for the
 * 3D skyline) follows the patterns of token-monitor
 * (github.com/Javis603/token-monitor, MIT); this is a fresh implementation
 * over the Rust refresh_dashboard payload.
 *
 * Wire contract (serialized by src-tauri/src/lib.rs):
 *   { today|month|all_time: {tokens, cost, clients},
 *     status: string,
 *     daily30: [{date:"YYYY-MM-DD", tokens, cost}],   // bars & line
 *     daily366: [...],                                 // heatmap & 3D
 *     devices: [{id, hostname, updated_at, expired, today_tokens, today_cost,
 *                month_tokens, month_cost}],
 *     models: { today|month|all_time: [{model, tokens, cost}] } }
 */
"use strict";

const REFRESH_MS = 60_000;
const fmt = new Intl.NumberFormat("en-US");
const fmtCost = (v) => "$" + v.toFixed(4);

/* compact axis label: 1.2M / 890K / 123 — the raw full number overflows the
   narrow 460px window's left gutter */
function fmtAxis(v) {
  if (v >= 1e9) return (v / 1e9).toFixed(1) + "B";
  if (v >= 1e6) return (v / 1e6).toFixed(1) + "M";
  if (v >= 1e3) return (v / 1e3).toFixed(0) + "K";
  return String(Math.round(v));
}

const $ = (id) => document.getElementById(id);

/* ---------- tab + chart-kind switching ---------- */

let activeTab = "models";
let chartKind = "bars";
let modelScope = "today";
let lastDashboard = null;

function switchTab(tab) {
  activeTab = tab;
  $("tab-charts").classList.toggle("active", tab === "charts");
  $("tab-models").classList.toggle("active", tab === "models");
  $("tab-hosts").classList.toggle("active", tab === "hosts");
  $("panel-charts").hidden = tab !== "charts";
  $("panel-models").hidden = tab !== "models";
  $("panel-hosts").hidden = tab !== "hosts";
  if (tab === "models" && lastDashboard) renderModels();
  if (tab === "charts" && lastDashboard) renderChart();
  if (tab === "hosts" && lastDashboard) renderHosts(lastDashboard.devices);
}

/* frameless window controls (Tauri 2 window API, withGlobalTauri) */
function bindWindowControls() {
  if (!window.__TAURI__ || !window.__TAURI__.window) return;
  const win = window.__TAURI__.window.getCurrentWindow();
  $("win-min").addEventListener("click", () => { win.minimize(); });
  $("win-max").addEventListener("click", () => { win.toggleMaximize(); });
  $("win-close").addEventListener("click", () => { win.close(); });
}

/* ---------- theme: dark/light + accent color, remembered across restarts ---------- */

const THEME_KEY = "tokenmon.theme";
const ACCENT_KEY = "tokenmon.accent";
const DEFAULT_ACCENT = "#5b9dff";

/* accent → strong pairing: the strong tone feeds gradients and the heatmap
   top band, so it must stay chromatically close but visibly brighter */
const ACCENT_PAIRS = {
  "#5b9dff": "#22d3ee", // 星辉蓝
  "#0071e3": "#42a5f5", // 苹果蓝
  "#10b981": "#34d399", // 翡翠绿
  "#f59e0b": "#fbbf24", // 琥珀橙
  "#ec4899": "#f472b6", // 蔷薇粉
  "#8b5cf6": "#a78bfa", // 紫罗兰
};

function applyTheme() {
  const saved = localStorage.getItem(THEME_KEY);
  const dark = saved === null ? true : saved === "dark";
  document.body.dataset.theme = dark ? "dark" : "light";
  $("theme-btn").textContent = dark ? "☀" : "☾";
  if (lastDashboard && activeTab === "charts") renderChart(); // heat band is accent/theme driven
}

function applyAccent(hex) {
  document.body.style.setProperty("--accent", hex);
  document.body.style.setProperty(
    "--accent-strong",
    ACCENT_PAIRS[hex] || lighten(hex, 45)
  );
  // derive a darker accent-deep for gradients
  document.body.style.setProperty("--accent-deep", shade(hex, -35));
  document.querySelectorAll(".swatch").forEach((s) => {
    s.classList.toggle("active", s.dataset.accent === hex);
  });
  if (lastDashboard) {
    if (activeTab === "charts") renderChart(); // repaint chart accents + heatmap band
    refreshKpiSparks(); // sparkline stroke is CSS-var driven; rebuild for safety
  }
}

function refreshKpiSparks() {
  if (!lastDashboard) return;
  renderKpiSpark("today", lastDashboard.daily30.slice(-7));
  const thisMonth = monthKey(lastDashboard.daily366[lastDashboard.daily366.length - 1].date);
  renderKpiSpark("month", monthDays(lastDashboard.daily366, thisMonth));
}

function lighten(hex, amt) {
  const n = parseInt(hex.slice(1), 16);
  const r = Math.min(255, Math.max(0, (n >> 16) + amt));
  const g = Math.min(255, Math.max(0, ((n >> 8) & 0xff) + amt));
  const b = Math.min(255, Math.max(0, (n & 0xff) + amt));
  return `#${((r << 16) | (g << 8) | b).toString(16).padStart(6, "0")}`;
}

function shade(hex, amt) {
  const n = parseInt(hex.slice(1), 16);
  const r = Math.min(255, Math.max(0, (n >> 16) + amt));
  const g = Math.min(255, Math.max(0, ((n >> 8) & 0xff) + amt));
  const b = Math.min(255, Math.max(0, (n & 0xff) + amt));
  return `#${((r << 16) | (g << 8) | b).toString(16).padStart(6, "0")}`;
}

function initTheme() {
  $("theme-btn").addEventListener("click", () => {
    const current = document.body.dataset.theme === "dark" ? "dark" : "light";
    localStorage.setItem(THEME_KEY, current === "dark" ? "light" : "dark");
    applyTheme();
  });
  $("palette-btn").addEventListener("click", () => {
    $("palette").hidden = !$("palette").hidden;
  });
  document.querySelectorAll(".swatch").forEach((s) => {
    s.addEventListener("click", () => {
      localStorage.setItem(ACCENT_KEY, s.dataset.accent);
      applyAccent(s.dataset.accent);
      $("palette").hidden = true;
    });
  });
  applyTheme();
  applyAccent(localStorage.getItem(ACCENT_KEY) || DEFAULT_ACCENT);
}

function switchKind(kind) {
  chartKind = kind;
  document.querySelectorAll("#chart-kinds .kind").forEach((b) => {
    b.classList.toggle("active", b.dataset.kind === kind);
  });
  if (lastDashboard) renderChart();
}

$("tab-charts").addEventListener("click", () => switchTab("charts"));
$("tab-models").addEventListener("click", () => switchTab("models"));
$("tab-hosts").addEventListener("click", () => switchTab("hosts"));
bindWindowControls();
initTheme();
observeChartResize();
document.querySelectorAll("#chart-kinds .kind").forEach((btn) => {
  btn.addEventListener("click", () => switchKind(btn.dataset.kind));
});
document.querySelectorAll(".scope").forEach((btn) => {
  btn.addEventListener("click", () => {
    modelScope = btn.dataset.scope;
    document.querySelectorAll(".scope").forEach((b) => b.classList.toggle("active", b === btn));
    if (lastDashboard) renderModels();
  });
});

/* ---------- kpi (rolling counters, token-monitor style) ---------- */

const kpiEls = {
  today: { el: $("today-tokens"), last: null },
  month: { el: $("month-tokens"), last: null },
  all: { el: $("all-tokens"), last: null },
};

function easeOutQuart(t) { return 1 - Math.pow(1 - t, 4); }

/* The card is ~110px wide; a 10+ digit full-format number (1,000,000,000+)
   would clip under the 19px size. Step the font size down by digit count so
   the whole number always fits (P0: data must never be silently cut). */
function kpiFontSize(tokens) {
  const digits = fmt.format(tokens).length; // includes thousands separators
  if (digits >= 15) return "11px";
  if (digits >= 13) return "13px";
  if (digits >= 11) return "15px";
  return "19px";
}

function animateNumber(entry, next) {
  const from = entry.last == null ? next : entry.last;
  entry.last = next;
  entry.el.style.fontSize = kpiFontSize(next);
  const start = performance.now();
  const dur = 700;
  function frame(now) {
    const t = Math.min(1, (now - start) / dur);
    const v = Math.round(from + (next - from) * easeOutQuart(t));
    entry.el.textContent = fmt.format(v);
    if (t < 1) requestAnimationFrame(frame);
  }
  requestAnimationFrame(frame);
}

function setKpi(prefix, k) {
  animateNumber(kpiEls[prefix], k.tokens);
  $(prefix + "-cost").textContent = fmtCost(k.cost);
}

/* Sparkline in the KPI card corner — `days` is already the exact window to
   draw: today card = last 7 entries of daily30; month card = this calendar
   month's entries from daily366. Every card shows a different, real series. */
function renderKpiSpark(prefix, days) {
  const el = $("spark-" + prefix);
  if (!el || !days || days.length < 2) return;
  const svgNS = "http://www.w3.org/2000/svg";
  el.innerHTML = "";
  const W = 56, H = 22;
  const peak = Math.max(...days.map((d) => d.tokens), 1);
  const pts = days
    .map((d, i) => `${(i / Math.max(1, days.length - 1)) * (W - 2) + 1},${H - 1 - (d.tokens / peak) * (H - 4)}`)
    .join(" ");
  const poly = document.createElementNS(svgNS, "polyline");
  poly.setAttribute("points", pts);
  poly.setAttribute("fill", "none");
  poly.setAttribute("stroke", "var(--accent)");
  poly.setAttribute("stroke-width", "1.5");
  poly.setAttribute("stroke-linejoin", "round");
  poly.setAttribute("stroke-linecap", "round");
  el.append(poly);
}

/* One delta badge: pct >= 0 green ↗, negative red ↘; null hides the badge. */
function renderKpiDelta(prefix, pct) {
  const deltaEl = $("delta-" + prefix);
  if (pct == null) {
    deltaEl.textContent = "";
    deltaEl.className = "kpi-delta";
    return;
  }
  const cls = pct >= 0 ? "up" : "down";
  const arrow = pct >= 0 ? "↗" : "↘";
  deltaEl.textContent = (pct >= 0 ? "+" : "") + pct.toFixed(1) + "% " + arrow;
  deltaEl.className = "kpi-delta " + cls;
}

/* 今日 vs 昨日 — the day series ends today, so the last two entries are it. */
function renderTodayDelta(prefix, days) {
  if (days.length < 2) { renderKpiDelta(prefix, null); return; }
  const today = days[days.length - 1].tokens;
  const yesterday = days[days.length - 2].tokens;
  if (yesterday <= 0) { renderKpiDelta(prefix, null); return; }
  renderKpiDelta(prefix, ((today - yesterday) / yesterday) * 100);
}

function monthKey(dateStr) { return dateStr.slice(0, 7); } // "YYYY-MM"

function prevMonthKey(key) {
  const [y, m] = key.split("-").map(Number);
  return m === 1 ? `${y - 1}-12` : `${y}-${String(m - 1).padStart(2, "0")}`;
}

/* 本月 vs 上自然月: 8.28 → 8.1..8.28 vs 7.1..7.31 (calendar months from the
   year-long series, not a rolling 30-day window). */
function renderMonthDelta(prefix, days) {
  if (!days.length) { renderKpiDelta(prefix, null); return; }
  const thisMonth = monthKey(days[days.length - 1].date);
  const lastMonth = prevMonthKey(thisMonth);
  let cur = 0, prev = 0;
  for (const d of days) {
    const k = monthKey(d.date);
    if (k === thisMonth) cur += d.tokens;
    else if (k === lastMonth) prev += d.tokens;
  }
  if (prev <= 0) { renderKpiDelta(prefix, null); return; }
  renderKpiDelta(prefix, ((cur - prev) / prev) * 100);
}

/** Days of `thisMonth` (e.g. "2026-08") from a year-long series. */
function monthDays(days, key) {
  return days.filter((d) => monthKey(d.date) === key);
}

function renderDashboard(d) {
  lastDashboard = d;
  setKpi("today", d.today);
  setKpi("month", d.month);
  setKpi("all", d.all_time);
  // real, per-card series: today = last 7 days, month = this calendar month
  renderKpiSpark("today", d.daily30.slice(-7));
  const thisMonth = monthKey(d.daily366[d.daily366.length - 1].date);
  renderKpiSpark("month", monthDays(d.daily366, thisMonth));
  renderTodayDelta("today", d.daily366);
  renderMonthDelta("month", d.daily366);
  renderStatus(d.status);
  renderChart();
  if (activeTab === "hosts") renderHosts(d.devices);
  if (activeTab === "models") renderModels();
}

function renderStatus(text) {
  const el = $("status-text");
  el.textContent = text;
  el.classList.toggle("error", text.includes("失败") || text.includes("错误"));
  el.classList.toggle("ok", text.includes("已更新"));
}

function renderHosts(devices) {
  const box = $("hosts");
  box.innerHTML = "";
  if (!devices.length) {
    box.innerHTML = '<span class="status-text" style="color:var(--muted)">暂无主机数据</span>';
    return;
  }
  for (const d of devices) {
    const row = document.createElement("div");
    row.className = "host-row" + (d.expired ? " expired" : "");

    const avatar = document.createElement("div");
    avatar.className = "host-avatar";
    avatar.textContent = (d.hostname || "?").charAt(0).toUpperCase();

    const main = document.createElement("div");
    main.className = "host-main";
    const name = document.createElement("div");
    name.className = "host-name";
    name.textContent = d.hostname;
    const meta = document.createElement("div");
    meta.className = "host-meta";
    meta.textContent = "更新于 " + d.updated_at + (d.expired ? " · 已过期" : "");
    main.append(name, meta);

    const nums = document.createElement("div");
    nums.className = "host-nums";
    nums.append(
      hostNum("今日", fmt.format(d.today_tokens), fmtCost(d.today_cost)),
      hostNum("本月", fmt.format(d.month_tokens), fmtCost(d.month_cost))
    );

    row.append(avatar, main, nums);
    box.append(row);
  }
}

function hostNum(label, tokens, cost) {
  const cell = document.createElement("div");
  cell.className = "host-num";
  const b = document.createElement("b");
  b.textContent = tokens;
  const span = document.createElement("span");
  span.textContent = label + " · " + cost;
  cell.append(b, span);
  return cell;
}

/* ---------- model detail table ---------- */

function renderModels() {
  if (!lastDashboard) return;
  const rows = lastDashboard.models[modelScope] || [];
  const tbody = $("model-rows");
  tbody.innerHTML = "";
  if (!rows.length) {
    const tr = document.createElement("tr");
    const td = document.createElement("td");
    td.colSpan = 5;
    td.textContent = "暂无模型数据";
    td.style.color = "var(--muted)";
    tr.append(td);
    tbody.append(tr);
    return;
  }
  const peak = Math.max(...rows.map((r) => r.tokens), 1);
  const totalTokens = rows.reduce((s, r) => s + r.tokens, 0);
  for (const r of rows) {
    const tr = document.createElement("tr");
    const tdModel = document.createElement("td");
    tdModel.className = "model-cell";
    tdModel.textContent = r.model;
    const tdTokens = document.createElement("td");
    tdTokens.className = "num";
    tdTokens.textContent = fmt.format(r.tokens);
    const tdCost = document.createElement("td");
    tdCost.className = "num";
    tdCost.textContent = fmtCost(r.cost);
    const tdBar = document.createElement("td");
    tdBar.className = "model-bar-cell";
    const share = document.createElement("div");
    share.className = "model-bar";
    share.style.width = Math.max(2, (r.tokens / peak) * 100) + "%";
    tdBar.append(share);
    const tdPct = document.createElement("td");
    tdPct.className = "num model-pct";
    tdPct.textContent = (totalTokens ? (r.tokens / totalTokens) * 100 : 0).toFixed(1) + "%";
    tr.append(tdModel, tdTokens, tdCost, tdBar, tdPct);
    tbody.append(tr);
  }
}

/* ---------- svg helpers ---------- */

function svgEl(tag, attrs) {
  const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
  return el;
}

/* ---------- tooltip (wants to *stay* while the pointer rests) ---------- */

let tooltipTimer = null;

function showTooltip(x, y, html) {
  // cancel any pending hide so hovered rects keep the tip visible
  clearTimeout(tooltipTimer);
  const tip = $("tooltip");
  tip.innerHTML = html;
  tip.hidden = false;
  const w = tip.offsetWidth, h = tip.offsetHeight;
  tip.style.left = Math.min(x + 14, window.innerWidth - w - 10) + "px";
  tip.style.top = Math.max(10, Math.min(y - h / 2, window.innerHeight - h - 10)) + "px";
}

function hideTooltip(after = 80) {
  clearTimeout(tooltipTimer);
  tooltipTimer = setTimeout(() => { $("tooltip").hidden = true; }, after);
}

/* ---------- chart dispatcher ---------- */

function renderChart() {
  const box = $("chart-view");
  // render at the container's real pixel width so the SVG viewBox is 1:1
  // with the layout: text keeps its px size and never stretches with the
  // window (previous fixed 1000-wide viewBox + preserveAspectRatio=none
  // warped everything, labels included, when the window was resized).
  const W = Math.max(200, box.clientWidth || 600);
  box.innerHTML = "";
  const label = $("chart-window-label");
  switch (chartKind) {
    case "bars":
      label.textContent = "近 30 天";
      renderBars(lastDashboard.daily30, box, W); break;
    case "line":
      label.textContent = "近 30 天";
      renderLine(lastDashboard.daily30, box, W); break;
    case "heat":
      label.textContent = "近一年";
      renderHeatmap(lastDashboard.daily366, box, W); break;
  }
}

// Redraw on window resize: the viewBox is bound to the container width, so a
// stretch must re-layout rather than let preserveAspectRatio squash it.
let chartResizeRaf = null;
function observeChartResize() {
  const box = $("chart-view");
  if (!box || !window.ResizeObserver) return;
  new ResizeObserver(() => {
    if (chartResizeRaf || !lastDashboard || activeTab !== "charts") return;
    chartResizeRaf = requestAnimationFrame(() => {
      chartResizeRaf = null;
      renderChart();
    });
  }).observe(box);
}

/* ---------- 30-day bars ---------- */

/** Mean-reference label: dashed line + a chip that sits above it near the
    right edge. The chip has a translucent backing so it stays readable even
    when a tall bar runs underneath (P1-11). */
function appendMeanLabel(g, x, y, text) {
  const lab = svgEl("text", {
    x, y, "text-anchor": "end", fill: "var(--muted)", "font-size": 9,
  });
  lab.textContent = text;
  g.append(lab);
  // measure after attach so getBBox has layout; pad the chip around the text
  const bb = lab.getBBox();
  const padX = 5, padY = 3, chipH = bb.height + padY * 2;
  const chip = svgEl("rect", {
    x: x - bb.width - padX,
    y: y - bb.height - padY,
    width: bb.width + padX * 2,
    height: chipH,
    rx: 4,
    fill: "var(--surface)",
    opacity: 0.85,
  });
  g.insertBefore(chip, lab);
}

function renderBars(days, box, W) {
  const H = 190, padL = 40, padB = 22, padT = 12;
  const plotW = W - padL - 14, plotH = H - padT - padB;
  const peak = Math.max(...days.map((d) => d.tokens), 1);
  const avg = days.reduce((s, d) => s + d.tokens, 0) / Math.max(1, days.length);
  const n = days.length || 1;
  const slot = plotW / n;
  const barW = Math.max(2, Math.min(15, slot * 0.6));

  const svg = svgEl("svg", { viewBox: `0 0 ${W} ${H}` });
  const g = svgEl("g", {});

  for (let i = 0; i <= 4; i++) {
    const y = padT + plotH - (plotH * i) / 4;
    g.append(svgEl("line", { x1: padL, y1: y, x2: W - 14, y2: y, stroke: "var(--grid)", "stroke-width": 1 }));
    const lab = svgEl("text", { x: padL - 7, y: y + 4, "text-anchor": "end", fill: "var(--muted)", "font-size": 9.5 });
    lab.textContent = fmtAxis((peak * i) / 4);
    g.append(lab);
  }

  // 30-day mean reference line (dashed)
  const meanY = padT + plotH - (avg / peak) * plotH;
  g.append(svgEl("line", {
    x1: padL, y1: meanY, x2: W - 14, y2: meanY,
    stroke: "var(--muted)", "stroke-width": 1.2, "stroke-dasharray": "6 5", opacity: 0.7,
  }));
  appendMeanLabel(g, W - 16, meanY - 4, "30日均 " + fmtAxis(avg));

  days.forEach((d, i) => {
    const h = Math.max(1, (d.tokens / peak) * plotH);
    const x = padL + i * slot + (slot - barW) / 2;
    const y = padT + plotH - h;
    const rect = svgEl("rect", {
      x, y, width: barW, height: h, rx: 2, class: "bar",
      fill: i === n - 1 ? "var(--accent-strong)" : "var(--accent)",
      opacity: 0.9,
    });
    rect.style.setProperty("--delay", (i * 8) + "ms");
    g.append(rect);

    if (i === 0 || i === n - 1) {
      const lab = svgEl("text", { x: x + barW / 2, y: H - 8, "text-anchor": "middle", fill: "var(--muted)", "font-size": 9 });
      lab.textContent = d.date.slice(5);
      g.append(lab);
    }
  });

  svg.append(g);
  box.append(svg);

  // Container-level hit testing (same as the heatmap): map the pointer back to
  // a bar slot so hover stays sticky across the gaps between bars.
  svg.addEventListener("pointermove", (e) => {
    const r = svg.getBoundingClientRect();
    const vx = ((e.clientX - r.left) / r.width) * W;
    const i = Math.floor((vx - padL) / slot);
    const d = days[i];
    if (d && i >= 0 && i < n) {
      showTooltip(e.clientX, e.clientY,
        `<div class="tt-date">${d.date}</div>` +
        `<div class="tt-val">${fmt.format(d.tokens)} tokens</div>` +
        `<div class="tt-val">${fmtCost(d.cost)}</div>`);
    } else {
      hideTooltip(150);
    }
  });
  svg.addEventListener("pointerleave", () => hideTooltip(0));
}

/* ---------- 30-day line / area ---------- */

function renderLine(days, box, W) {
  const H = 190, padL = 40, padB = 22, padT = 16;
  const plotW = W - padL - 14, plotH = H - padT - padB;
  const peak = Math.max(...days.map((d) => d.tokens), 1);
  const avg = days.reduce((s, d) => s + d.tokens, 0) / Math.max(1, days.length);
  const n = days.length || 1;
  const step = plotW / Math.max(1, n - 1);

  const px = (i) => padL + i * step;
  const py = (t) => padT + plotH - (t / peak) * plotH;

  const pt = (i) => `${px(i)},${py(days[i].tokens)}`;
  const line = days.map((_, i) => pt(i)).join(" ");
  const area = `${padL},${padT + plotH} ` + line + ` ${px(n - 1)},${padT + plotH}`;

  const svg = svgEl("svg", { viewBox: `0 0 ${W} ${H}` });
  const g = svgEl("g", {});

  for (let i = 0; i <= 4; i++) {
    const y = padT + plotH - (plotH * i) / 4;
    g.append(svgEl("line", { x1: padL, y1: y, x2: W - 14, y2: y, stroke: "var(--grid)", "stroke-width": 1 }));
    const lab = svgEl("text", { x: padL - 7, y: y + 4, "text-anchor": "end", fill: "var(--muted)", "font-size": 9.5 });
    lab.textContent = fmtAxis((peak * i) / 4);
    g.append(lab);
  }

  // 30-day mean reference line (dashed)
  const meanY = py(avg);
  g.append(svgEl("line", {
    x1: padL, y1: meanY, x2: W - 14, y2: meanY,
    stroke: "var(--muted)", "stroke-width": 1.2, "stroke-dasharray": "6 5", opacity: 0.7,
  }));
  appendMeanLabel(g, W - 16, meanY - 4, "30日均 " + fmtAxis(avg));

  const areaPoly = svgEl("polygon", { points: area, fill: "url(#line-grad)", opacity: 0.35 });
  const defs = svgEl("defs", {});
  const grad = svgEl("linearGradient", { id: "line-grad", x1: 0, y1: 0, x2: 0, y2: 1 });
  grad.append(svgEl("stop", { offset: "0%", "stop-color": "var(--accent)" }));
  grad.append(svgEl("stop", { offset: "100%", "stop-color": "var(--accent)", "stop-opacity": 0 }));
  defs.append(grad);
  svg.append(defs);

  g.append(areaPoly);
  g.append(svgEl("polyline", { points: line, fill: "none", stroke: "var(--accent-strong)", "stroke-width": 2.5, "stroke-linejoin": "round", "stroke-linecap": "round" }));

  days.forEach((d, i) => {
    const dot = svgEl("circle", {
      cx: px(i), cy: py(d.tokens), r: 3.2, class: "bar",
      fill: i === n - 1 ? "var(--accent-strong)" : "var(--accent)",
    });
    dot.style.setProperty("--delay", (i * 8) + "ms");
    g.append(dot);
  });

  svg.append(g);
  box.append(svg);

  // Container-level hit testing: snap the pointer x to the nearest data point
  // (half a step on either side) so the tip stays put between dots.
  svg.addEventListener("pointermove", (e) => {
    const r = svg.getBoundingClientRect();
    const vx = ((e.clientX - r.left) / r.width) * W;
    const i = Math.round((vx - padL) / step);
    const d = days[i];
    if (d && i >= 0 && i < n) {
      showTooltip(e.clientX, e.clientY,
        `<div class="tt-date">${d.date}</div>` +
        `<div class="tt-val">${fmt.format(d.tokens)} tokens</div>` +
        `<div class="tt-val">${fmtCost(d.cost)}</div>`);
    } else {
      hideTooltip(150);
    }
  });
  svg.addEventListener("pointerleave", () => hideTooltip(0));
}

/* ---------- 366-day github-style heatmap ---------- */

// Band driven by CSS variables (--heat-0..4) so the heatmap follows the
// active theme instead of a hard-coded dark-only palette.
const HEAT_LEVELS = ["var(--heat-0)", "var(--heat-1)", "var(--heat-2)", "var(--heat-3)", "var(--heat-4)"];

function heatLevel(tokens, peak) {
  if (tokens <= 0) return 0;
  const r = tokens / (peak || 1);
  if (r < 0.25) return 1;
  if (r < 0.5) return 2;
  if (r < 0.75) return 3;
  return 4;
}

function renderHeatmap(days, box, W) {
  const padL = 6, padR = 6, padB = 16;
  const cols = Math.ceil(days.length / 7);
  // Cell size must fit the real container width: the previous Math.max(6,..)
  // floor made a 53-column grid 74px wider than the viewBox and the rightmost
  // ~8 weeks were clipped. Tighten the gap on narrow windows and re-check the
  // total instead of trusting a single-cell clamp.
  const GAP = W < 520 ? 2 : 3;
  const CELL = Math.min(16, Math.max(3, (W - padL - padR - (cols - 1) * GAP) / cols));
  const gridW = padL + cols * CELL + (cols - 1) * GAP + padR;
  const H = 7 * (CELL + GAP) + padB;
  const peak = Math.max(...days.map((d) => d.tokens), 1);

  const svg = svgEl("svg", { viewBox: `0 0 ${W} ${H}` });
  const g = svgEl("g", {});
  days.forEach((d, i) => {
    if (!d) return;
    const col = Math.floor(i / 7), row = i % 7;
    const x = padL + col * (CELL + GAP), y = row * (CELL + GAP);
    const rect = svgEl("rect", {
      x, y, width: CELL, height: CELL, rx: Math.min(2.5, CELL * 0.18), class: "heat-cell",
      fill: HEAT_LEVELS[heatLevel(d.tokens, peak)],
    });
    rect.style.setProperty("--delay", (col * 10) + "ms");
    g.append(rect);
  });

  const months = new Map();
  days.forEach((d, i) => {
    const m = d.date.slice(0, 7);
    if (!months.has(m)) months.set(m, i);
  });
  for (const [m, i] of months) {
    const col = Math.floor(i / 7);
    const lab = svgEl("text", { x: padL + col * (CELL + GAP), y: H - 3, fill: "var(--muted)", "font-size": 9 });
    lab.textContent = m.slice(5) + "月";
    g.append(lab);
  }

  svg.append(g);
  box.append(svg);

  // Container-level hit testing: hover any cell (or the gaps around it)
  // keeps the tooltip visible; it only hides when the pointer leaves the
  // chart. Per-cell enter/leave flickered on the gaps.
  svg.addEventListener("pointermove", (e) => {
    const r = svg.getBoundingClientRect();
    const vx = ((e.clientX - r.left) / r.width) * W;
    const vy = ((e.clientY - r.top) / r.height) * H;
    const col = Math.floor((vx - padL) / (CELL + GAP));
    const row = Math.floor(vy / (CELL + GAP));
    const i = col * 7 + row;
    const d = days[i];
    if (d && row >= 0 && row < 7 && col >= 0 && col < cols) {
      showTooltip(e.clientX, e.clientY,
        `<div class="tt-date">${d.date}</div>` +
        `<div class="tt-val">${fmt.format(d.tokens)} tokens</div>` +
        `<div class="tt-val">${fmtCost(d.cost)}</div>`);
    } else {
      hideTooltip(150);
    }
  });
  svg.addEventListener("pointerleave", () => hideTooltip(0));

  const legend = document.createElement("div");
  legend.className = "legend";
  legend.innerHTML = "<span>少</span>";
  for (let l = 0; l < HEAT_LEVELS.length; l++) {
    const sw = document.createElement("span");
    sw.className = "legend-swatch";
    sw.style.background = HEAT_LEVELS[l];
    legend.append(sw);
  }
  legend.innerHTML += "<span>多</span>";
  box.append(legend);
}

/* ---------- polling ---------- */

let nextAt = 0;
function tickCountdown() {
  const el = $("next-scan");
  const left = Math.max(0, Math.ceil((nextAt - Date.now()) / 1000));
  el.textContent = left ? left + "s 后刷新" : "刷新中…";
}
if (!window.__TAURI__) {
  $("status-text").textContent = "未检测到 Tauri 运行时（请用 tokenmon-tauri.exe 打开）";
  $("status-text").classList.add("error");
}

async function refresh() {
  if (!window.__TAURI__) return;
  const btn = $("scan-btn");
  btn.disabled = true;
  nextAt = Date.now() + REFRESH_MS;
  try {
    const data = await window.__TAURI__.core.invoke("refresh_dashboard");
    renderDashboard(data);
  } catch (err) {
    $("status-text").textContent = "刷新失败: " + String(err);
    $("status-text").classList.add("error");
  } finally {
    btn.disabled = false;
  }
}

$("scan-btn").addEventListener("click", refresh);

if (window.__TAURI__) {
  refresh(); // first scan on launch
  setInterval(() => { refresh(); }, REFRESH_MS);
  setInterval(tickCountdown, 1000);
}