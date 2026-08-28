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
 *     devices: [{id, hostname, updated_at, expired}],
 *     models: { today|month|all_time: [{model, tokens, cost}] } }
 */
"use strict";

const REFRESH_MS = 60_000;
const fmt = new Intl.NumberFormat("en-US");

const $ = (id) => document.getElementById(id);

/* ---------- tab + chart-kind switching ---------- */

let activeTab = "charts";
let chartKind = "bars";
let modelScope = "today";
let lastDashboard = null;

function switchTab(tab) {
  activeTab = tab;
  $("tab-charts").classList.toggle("active", tab === "charts");
  $("tab-models").classList.toggle("active", tab === "models");
  $("panel-charts").hidden = tab !== "charts";
  $("panel-models").hidden = tab !== "models";
  if (tab === "models" && lastDashboard) renderModels();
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

function animateNumber(entry, next) {
  const from = entry.last == null ? next : entry.last;
  entry.last = next;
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
  $(prefix + "-cost").textContent = "$" + k.cost.toFixed(2);
}

function renderDashboard(d) {
  lastDashboard = d;
  setKpi("today", d.today);
  setKpi("month", d.month);
  setKpi("all", d.all_time);
  renderStatus(d.status);
  renderChart();
  renderHosts(d.devices);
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
    const pill = document.createElement("span");
    pill.className = "host-pill" + (d.expired ? " expired" : "");
    const name = document.createElement("span");
    name.className = "host-name";
    name.textContent = d.hostname;
    const meta = document.createElement("span");
    meta.className = "host-meta";
    meta.textContent = d.updated_at;
    pill.append(name, meta);
    box.append(pill);
  }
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
    td.colSpan = 4;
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
    tdCost.textContent = "$" + r.cost.toFixed(2);
    const tdShare = document.createElement("td");
    tdShare.className = "model-share-cell";
    const share = document.createElement("div");
    share.className = "model-bar";
    share.style.width = Math.max(2, (r.tokens / peak) * 100) + "%";
    const shareText = document.createElement("span");
    shareText.textContent = (totalTokens ? (r.tokens / totalTokens) * 100 : 0).toFixed(1) + "%";
    shareText.style.display = "block";
    shareText.style.marginTop = "2px";
    tdShare.append(share, shareText);
    tr.append(tdModel, tdTokens, tdCost, tdShare);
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
  box.innerHTML = "";
  switch (chartKind) {
    case "bars": renderBars(lastDashboard.daily30, box); break;
    case "line": renderLine(lastDashboard.daily30, box); break;
    case "heat": renderHeatmap(lastDashboard.daily366, box); break;
    case "sky": renderSkyline(lastDashboard.daily366, box); break;
  }
}

/* ---------- 30-day bars ---------- */

function renderBars(days, box) {
  const W = 1000, H = 200, padL = 46, padB = 24, padT = 10;
  const plotW = W - padL - 12, plotH = H - padT - padB;
  const peak = Math.max(...days.map((d) => d.tokens), 1);
  const n = days.length || 1;
  const slot = plotW / n;
  const barW = Math.max(2, Math.min(16, slot * 0.6));

  const svg = svgEl("svg", { viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: "none" });
  const g = svgEl("g", {});

  for (let i = 0; i <= 4; i++) {
    const y = padT + plotH - (plotH * i) / 4;
    g.append(svgEl("line", { x1: padL, y1: y, x2: W - 12, y2: y, stroke: "rgba(255,255,255,0.07)", "stroke-width": 1 }));
    const lab = svgEl("text", { x: padL - 8, y: y + 4, "text-anchor": "end", fill: "var(--muted)", "font-size": 10 });
    lab.textContent = fmt.format(Math.round((peak * i) / 4));
    g.append(lab);
  }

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
    rect.addEventListener("pointerenter", (e) => {
      showTooltip(e.clientX, e.clientY,
        `<div class="tt-date">${d.date}</div>` +
        `<div class="tt-val">${fmt.format(d.tokens)} tokens</div>` +
        `<div class="tt-val">$${d.cost.toFixed(2)}</div>`);
    });
    rect.addEventListener("pointerleave", hideTooltip);
    g.append(rect);

    if (i === 0 || i === n - 1) {
      const lab = svgEl("text", { x: x + barW / 2, y: H - 8, "text-anchor": "middle", fill: "var(--muted)", "font-size": 9 });
      lab.textContent = d.date.slice(5);
      g.append(lab);
    }
  });

  svg.append(g);
  box.append(svg);
}

/* ---------- 30-day line / area ---------- */

function renderLine(days, box) {
  const W = 1000, H = 200, padL = 46, padB = 24, padT = 14;
  const plotW = W - padL - 12, plotH = H - padT - padB;
  const peak = Math.max(...days.map((d) => d.tokens), 1);
  const n = days.length || 1;
  const step = plotW / Math.max(1, n - 1);

  const px = (i) => padL + i * step;
  const py = (t) => padT + plotH - (t / peak) * plotH;

  const pt = (i) => `${px(i)},${py(days[i].tokens)}`;
  const line = days.map((_, i) => pt(i)).join(" ");
  const area = `${padL},${padT + plotH} ` + line + ` ${px(n - 1)},${padT + plotH}`;

  const svg = svgEl("svg", { viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: "none" });
  const g = svgEl("g", {});

  for (let i = 0; i <= 4; i++) {
    const y = padT + plotH - (plotH * i) / 4;
    g.append(svgEl("line", { x1: padL, y1: y, x2: W - 12, y2: y, stroke: "rgba(255,255,255,0.07)", "stroke-width": 1 }));
    const lab = svgEl("text", { x: padL - 8, y: y + 4, "text-anchor": "end", fill: "var(--muted)", "font-size": 10 });
    lab.textContent = fmt.format(Math.round((peak * i) / 4));
    g.append(lab);
  }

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
    dot.addEventListener("pointerenter", (e) => {
      showTooltip(e.clientX, e.clientY,
        `<div class="tt-date">${d.date}</div>` +
        `<div class="tt-val">${fmt.format(d.tokens)} tokens</div>` +
        `<div class="tt-val">$${d.cost.toFixed(2)}</div>`);
    });
    dot.addEventListener("pointerleave", hideTooltip);
    g.append(dot);
  });

  svg.append(g);
  box.append(svg);
}

/* ---------- 366-day github-style heatmap ---------- */

const HEAT_LEVELS = ["rgba(255,255,255,0.06)", "rgba(91,157,255,0.28)", "rgba(91,157,255,0.5)", "rgba(91,157,255,0.75)", "rgba(34,211,238,0.95)"];

function heatLevel(tokens, peak) {
  if (tokens <= 0) return 0;
  const r = tokens / (peak || 1);
  if (r < 0.25) return 1;
  if (r < 0.5) return 2;
  if (r < 0.75) return 3;
  return 4;
}

function renderHeatmap(days, box) {
  const W = 1000, CELL = 14, GAP = 3;
  const cols = Math.ceil(days.length / 7);
  const H = 7 * (CELL + GAP) + 10;
  const peak = Math.max(...days.map((d) => d.tokens), 1);

  const svg = svgEl("svg", { viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: "none" });
  const g = svgEl("g", {});
  days.forEach((d, i) => {
    if (!d) return;
    const col = Math.floor(i / 7), row = i % 7;
    const x = col * (CELL + GAP), y = row * (CELL + GAP);
    const rect = svgEl("rect", {
      x, y, width: CELL, height: CELL, rx: 2.5, class: "heat-cell",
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
    const lab = svgEl("text", { x: col * (CELL + GAP), y: H - 2, fill: "var(--muted)", "font-size": 9 });
    lab.textContent = m.slice(5) + "月";
    g.append(lab);
  }

  svg.append(g);
  box.append(svg);

  // Container-level hit testing: hover any cell (or the 3px gaps around it)
  // keeps the tooltip visible; it only hides when the pointer leaves the
  // chart. Per-cell enter/leave flickered on the gaps.
  svg.addEventListener("pointermove", (e) => {
    const r = svg.getBoundingClientRect();
    const vx = ((e.clientX - r.left) / r.width) * W;
    const vy = ((e.clientY - r.top) / r.height) * H;
    const col = Math.floor(vx / (CELL + GAP));
    const row = Math.floor(vy / (CELL + GAP));
    const i = col * 7 + row;
    const d = days[i];
    if (d && row >= 0 && row < 7 && col >= 0 && col < cols) {
      showTooltip(e.clientX, e.clientY,
        `<div class="tt-date">${d.date}</div>` +
        `<div class="tt-val">${fmt.format(d.tokens)} tokens</div>` +
        `<div class="tt-val">$${d.cost.toFixed(2)}</div>`);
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

/* ---------- 366-day isometric 3D skyline ---------- */

// Each week becomes one isometric block; the grid is laid out by columns
// (week index) so tall days read as a skyline. Faces: top = light accent,
// left = mid, right = deep — the same three-tone scheme as the Slint skyline.

function renderSkyline(days, box) {
  const WEEKS = 52;
  const W = 1000, H = 240, padL = 30, padT = 18;
  const CW = 16, CH = 10;          // block width / depth
  const MAX_H = 150;

  // aggregate daily366 (oldest -> newest) into weeks (newest last)
  const weekly = [];
  for (let w = 0; w < WEEKS; w++) {
    const from = Math.max(0, days.length - (w + 1) * 7);
    const to = days.length - w * 7;
    const slice = days.slice(from, to);
    weekly.unshift({
      tokens: slice.reduce((s, d) => s + d.tokens, 0),
      cost: slice.reduce((s, d) => s + d.cost, 0),
      date: slice.length ? slice[0].date : "",
    });
  }
  const peak = Math.max(...weekly.map((w) => w.tokens), 1);
  const cols = 13, rows = Math.ceil(WEEKS / cols);
  const svg = svgEl("svg", { viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: "none" });
  const g = svgEl("g", {});

  const facePath = (cx, cy, h) => {
    const top = cy - h;
    // top face (diamond), left face, right face as one path each
    const topFace = `${cx - CW},${top} ${cx},${top - CH} ${cx + CW},${top} ${cx},${top + CH}`;
    const leftFace = `${cx - CW},${top} ${cx},${top - CH} ${cx},${top - CH + h + CH} ${cx - CW},${top + h}`;
    const rightFace = `${cx + CW},${top} ${cx},${top - CH} ${cx},${top - CH + h + CH} ${cx + CW},${top + h}`;
    return { topFace, leftFace, rightFace };
  };

  weekly.forEach((w, i) => {
    if (!w) return;
    const col = i % cols, row = Math.floor(i / cols);
    const cx = padL + col * (CW * 2 + 3);
    const cy = padT + row * (CH + MAX_H / 4) + CW;
    const h = Math.max(2, (w.tokens / peak) * MAX_H);
    const { topFace, leftFace, rightFace } = facePath(cx, cy, h);

    const grp = svgEl("g", { class: "sky-group" });
    grp.append(svgEl("polygon", { points: topFace, fill: "var(--accent-strong)", class: "sky-face", opacity: 0.95 }));
    grp.append(svgEl("polygon", { points: leftFace, fill: "var(--accent)", class: "sky-face", opacity: 0.75 }));
    grp.append(svgEl("polygon", { points: rightFace, fill: "#1d2bd1", class: "sky-face", opacity: 0.85 }));
    g.append(grp);
  });

  svg.append(g);
  box.append(svg);

  // Container-level hit testing (same rationale as the heatmap): the pointer
  // position maps back to a week column, and the tip stays while inside.
  svg.addEventListener("pointermove", (e) => {
    const r = svg.getBoundingClientRect();
    const vx = ((e.clientX - r.left) / r.width) * W;
    const vy = ((e.clientY - r.top) / r.height) * H;
    const col = Math.floor((vx - padL) / (CW * 2 + 3));
    const row = Math.floor((vy - padT - CW) / (CH + MAX_H / 4));
    const i = row * cols + col;
    const w = weekly[i];
    if (w && col >= 0 && col < cols && row >= 0 && row < rows) {
      showTooltip(e.clientX, e.clientY,
        `<div class="tt-date">${w.date} 当周</div>` +
        `<div class="tt-val">${fmt.format(w.tokens)} tokens</div>` +
        `<div class="tt-val">$${w.cost.toFixed(2)}</div>`);
    } else {
      hideTooltip(150);
    }
  });
  svg.addEventListener("pointerleave", () => hideTooltip(0));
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