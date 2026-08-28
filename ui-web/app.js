/*
 * tokenmon Tauri PoC — frontend logic.
 * Chart geometry (bar layout, GitHub-style heatmap) follows the patterns of
 * token-monitor (github.com/Javis603/token-monitor, MIT); this is a fresh
 * implementation over the Rust refresh_dashboard payload.
 *
 * Wire contract (serialized by src-tauri/src/lib.rs):
 *   { today|month|all_time: {tokens, cost, clients},
 *     status: string,
 *     daily30: [{date:"YYYY-MM-DD", tokens, cost}],
 *     daily366: [...],
 *     devices: [{id, hostname, updated_at, expired}] }
 */
"use strict";

const REFRESH_MS = 60_000;
const fmt = new Intl.NumberFormat("en-US");

const $ = (id) => document.getElementById(id);

/* ---------- tab switching ---------- */

let activeTab = "charts";
let modelScope = "today";

function switchTab(tab) {
  activeTab = tab;
  $("tab-charts").classList.toggle("active", tab === "charts");
  $("tab-models").classList.toggle("active", tab === "models");
  $("panel-charts").hidden = tab !== "charts";
  $("panel-models").hidden = tab !== "models";
  if (tab === "models" && lastDashboard) renderModels();
}

$("tab-charts").addEventListener("click", () => switchTab("charts"));
$("tab-models").addEventListener("click", () => switchTab("models"));
document.querySelectorAll(".scope").forEach((btn) => {
  btn.addEventListener("click", () => {
    modelScope = btn.dataset.scope;
    document.querySelectorAll(".scope").forEach((b) => b.classList.toggle("active", b === btn));
    if (lastDashboard) renderModels();
  });
});

/* ---------- kpi ---------- */

// Rolling number counters (ease-out-quart, token-monitor style): on refresh
// the digits glide from the old value to the new one instead of snapping.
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
  $(prefix + "-clients").textContent = fmt.format(k.clients);
}

let lastDashboard = null;

function renderDashboard(d) {
  lastDashboard = d;
  setKpi("today", d.today);
  setKpi("month", d.month);
  setKpi("all", d.all_time);
  renderStatus(d.status);
  renderBars(d.daily30);
  renderHeatmap(d.daily366);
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
    shareText.style.marginTop = "3px";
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

let tooltipTimer = null;
function showTooltip(x, y, html) {
  const tip = $("tooltip");
  tip.innerHTML = html;
  tip.hidden = false;
  // keep inside the viewport
  const w = tip.offsetWidth, h = tip.offsetHeight;
  tip.style.left = Math.min(x + 14, window.innerWidth - w - 10) + "px";
  tip.style.top = Math.max(10, Math.min(y - h / 2, window.innerHeight - h - 10)) + "px";
}
function hideTooltip() {
  clearTimeout(tooltipTimer);
  tooltipTimer = setTimeout(() => { $("tooltip").hidden = true; }, 120);
}

/* ---------- 30-day bars ---------- */

function renderBars(days) {
  const box = $("bars");
  box.innerHTML = "";
  const W = 1000, H = 220, padL = 54, padB = 26, padT = 12;
  const plotW = W - padL - 12, plotH = H - padT - padB;
  const peak = Math.max(...days.map((d) => d.tokens), 1);
  const n = days.length || 1;
  const slot = plotW / n;
  const barW = Math.max(2, Math.min(18, slot * 0.6));

  const svg = svgEl("svg", { viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: "none" });
  const g = svgEl("g", {});

  // gridlines + y labels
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

    // label first + last date
    if (i === 0 || i === n - 1) {
      const lab = svgEl("text", { x: x + barW / 2, y: H - 8, "text-anchor": "middle", fill: "var(--muted)", "font-size": 10 });
      lab.textContent = d.date.slice(5); // MM-DD
      g.append(lab);
    }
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

function renderHeatmap(days) {
  const box = $("heatmap");
  box.innerHTML = "";
  // GitHub-style layout: columns are weeks, rows are weekdays. days[0] is the
  // oldest day (chronological), so day i sits at (week = floor(i/7), row = i%7).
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
    rect.addEventListener("pointerenter", (e) => {
      showTooltip(e.clientX, e.clientY,
        `<div class="tt-date">${d.date}</div>` +
        `<div class="tt-val">${fmt.format(d.tokens)} tokens</div>` +
        `<div class="tt-val">$${d.cost.toFixed(2)}</div>`);
    });
    rect.addEventListener("pointerleave", hideTooltip);
    g.append(rect);
  });

  // month labels: first day of each month column (the column that day starts)
  const months = new Map();
  days.forEach((d, i) => {
    const m = d.date.slice(0, 7); // YYYY-MM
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