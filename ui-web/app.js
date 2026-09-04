/*
 * tokenmon Tauri PoC — frontend logic.
 * Chart geometry (bar layout, GitHub-style heatmap, ISO metric blocks for the
 * 3D skyline) follows the patterns of token-monitor
 * (github.com/Javis603/token-monitor, MIT); this is a fresh implementation
 * over the Rust refresh_dashboard payload.
 *
 * Wire contract (serialized by src-tauri/src/lib.rs):
 *   { today|month|all_time: {tokens, cost},
 *     status: { level: "ok"|"warn"|"error", text,
 *               mirror: { state: "ok"|"failed"|"off", message } },
 *     daily30: [{date:"YYYY-MM-DD", tokens, cost}],   // bars & line
 *     daily366: [...],                                 // heatmap
 *     devices: [{hostname, updated_at, expired, today_expired, month_expired,
 *                today_tokens, today_cost, month_tokens, month_cost,
 *                all_time_tokens, all_time_cost}],
 *     models:  { today|month|all_time: [{model, tokens, cost}] },
 *     clients: { today|month|all_time: [{name, tokens}] } }
 *   // clients carry no cost on purpose: the store only tracks client→tokens
 *   // (pricing is per-model), same as the egui/TUI client views.
 */
"use strict";

const REFRESH_MS = 60_000;
const fmt = new Intl.NumberFormat(); // follow the system locale (was hard-coded "en-US")

/* fixed 4 decimals everywhere (user decision 2026-08-28: exact amounts beat
   pretty ones — the adaptive-magnitude experiment was reverted) */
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
let lastDashboard = null;

const TABS = ["models", "clients", "hostdetail", "charts", "hosts"];

function switchTab(tab) {
  activeTab = tab;
  TABS.forEach((t) => {
    const btn = $("tab-" + t);
    btn.classList.toggle("active", t === tab);
    btn.setAttribute("aria-selected", t === tab ? "true" : "false");
    $("panel-" + t).hidden = t !== tab;
  });
  if (!lastDashboard) return;
  if (tab === "models") renderModels();
  if (tab === "clients") renderClients();
  if (tab === "hostdetail") renderHostDetail();
  if (tab === "charts") renderChart();
  if (tab === "hosts") renderHosts(lastDashboard.devices);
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

/* ---------- window material: acrylic / blur / opaque / mica ---------- */

const MATERIAL_KEY = "tokenmon.material";
const MATERIALS = ["acrylic", "blur", "opaque", "mica"];

/* The backdrop layers are pure CSS ([data-material] in tokens.css); this
   only toggles the OS-side vibrancy effect behind the transparent window.
   Either half failing degrades gracefully: with no invoke (browser/smoke
   preview) the look is simply frosted CSS over the desktop-less page. */
/* mica is the default: Win11's system backdrop repaints cheaply while the
   window moves, where acrylic resamples the desktop per frame (drag flicker) */
function applyMaterial(mat) {
  if (!MATERIALS.includes(mat)) mat = "mica";
  document.documentElement.dataset.material = mat;
  document.querySelectorAll(".mat").forEach((b) => {
    b.classList.toggle("active", b.dataset.material === mat);
  });
  try {
    if (window.__TAURI__ && window.__TAURI__.core) {
      const dark = document.documentElement.dataset.theme === "dark";
      window.__TAURI__.core.invoke("set_window_material", { material: mat, dark });
    }
  } catch (e) { /* CSS-only environment */ }
}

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

/* WCAG relative luminance of a #rrggbb color — drives --accent-fg (P1-10) */
function relLuminance(hex) {
  const n = parseInt(hex.slice(1), 16);
  const [r, g, b] = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/* Both theme attribute and accent vars live on <html> (not body): the inline
   pre-paint script in index.html can only reach documentElement, and custom
   properties that reference --accent (the heat band) resolve on the element
   that declares them — everything must live on the same node. */
function applyTheme() {
  const saved = localStorage.getItem(THEME_KEY);
  const dark = saved === null ? true : saved === "dark";
  document.documentElement.dataset.theme = dark ? "dark" : "light";
  $("theme-btn").textContent = dark ? "☀" : "☾";
  // mica tint tracks the OS light/dark mode, so re-apply on theme switch
  if (document.documentElement.dataset.material === "mica") applyMaterial("mica");
  if (lastDashboard && activeTab === "charts") renderChart(); // heat band is accent/theme driven
}

function applyAccent(hex) {
  const style = document.documentElement.style;
  style.setProperty("--accent", hex);
  style.setProperty(
    "--accent-strong",
    ACCENT_PAIRS[hex] || lighten(hex, 45)
  );
  // derive a darker accent-deep for gradients / borders
  style.setProperty("--accent-deep", shade(hex, -35));
  // single source of truth for accent contrast: white when it clears 4.5:1,
  // near-black otherwise (only apple blue keeps white)
  style.setProperty(
    "--accent-fg",
    1.05 / (relLuminance(hex) + 0.05) >= 4.5 ? "#ffffff" : "#0b0d12"
  );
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
  renderKpiSpark("all", lastDashboard.daily30);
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
    const current = document.documentElement.dataset.theme === "dark" ? "dark" : "light";
    localStorage.setItem(THEME_KEY, current === "dark" ? "light" : "dark");
    applyTheme();
  });
  $("palette-btn").addEventListener("click", () => {
    $("palette").hidden = !$("palette").hidden;
    $("materials").hidden = true;
  });
  document.querySelectorAll(".swatch").forEach((s) => {
    s.addEventListener("click", () => {
      localStorage.setItem(ACCENT_KEY, s.dataset.accent);
      applyAccent(s.dataset.accent);
      $("palette").hidden = true;
    });
  });
  $("material-btn").addEventListener("click", () => {
    $("materials").hidden = !$("materials").hidden;
    $("palette").hidden = true;
  });
  document.querySelectorAll(".mat").forEach((b) => {
    b.addEventListener("click", () => {
      localStorage.setItem(MATERIAL_KEY, b.dataset.material);
      applyMaterial(b.dataset.material);
      $("materials").hidden = true;
    });
  });
  applyTheme();
  applyAccent(localStorage.getItem(ACCENT_KEY) || DEFAULT_ACCENT);
  applyMaterial(localStorage.getItem(MATERIAL_KEY) || "mica");
}

function switchKind(kind) {
  chartKind = kind;
  document.querySelectorAll("#chart-kinds .kind").forEach((b) => {
    b.classList.toggle("active", b.dataset.kind === kind);
  });
  if (lastDashboard) renderChart();
}

$("tab-models").addEventListener("click", () => switchTab("models"));
$("tab-clients").addEventListener("click", () => switchTab("clients"));
$("tab-hostdetail").addEventListener("click", () => switchTab("hostdetail"));
$("tab-charts").addEventListener("click", () => switchTab("charts"));
$("tab-hosts").addEventListener("click", () => switchTab("hosts"));
bindWindowControls();
initTheme();
observeChartResize();
document.querySelectorAll("#chart-kinds .kind").forEach((btn) => {
  btn.addEventListener("click", () => switchKind(btn.dataset.kind));
});

/* Each panel owns an independent scope controller: the 今日/本月/全部 group
   plus a 某日 toggle that serves one calendar day's breakdown from the
   backend cache (`day_detail`, no rescan on the happy path). The picked
   scope and the loaded day live in the returned state so the two tables
   don't fight over one variable. */
function bindPanelScope(panelId, prefix, onChange) {
  const state = { scope: "today", day: null }; // day: {date, models, clients, loading}
  const buttons = document.querySelectorAll("#" + panelId + " .scope:not(.day-toggle)");
  const dayBtn = $(prefix + "-day-btn");
  const dayInput = $(prefix + "-day-input");

  buttons.forEach((btn) => {
    btn.addEventListener("click", () => {
      state.scope = btn.dataset.scope;
      state.day = null; // leaving day mode
      dayBtn.textContent = "某日";
      dayBtn.classList.remove("active");
      buttons.forEach((b) => b.classList.toggle("active", b === btn));
      if (lastDashboard) onChange();
    });
  });

  dayBtn.addEventListener("click", () => {
    try { dayInput.showPicker(); } catch (e) { dayInput.click(); }
  });

  dayInput.addEventListener("change", async () => {
    const date = dayInput.value;
    if (!date) return;
    state.scope = "day";
    state.day = { date, models: [], clients: [], loading: true };
    buttons.forEach((b) => b.classList.remove("active"));
    dayBtn.textContent = date;
    dayBtn.classList.add("active");
    onChange(); // paint the loading row immediately
    try {
      const detail = await window.__TAURI__.core.invoke("day_detail", { date });
      if (state.day && state.day.date === detail.date) {
        state.day.models = detail.models;
        state.day.clients = detail.clients;
      }
    } catch (err) {
      if (state.day && state.day.date === date) {
        $("status-text").textContent = "查询失败: " + String(err);
        $("status-text").classList.add("error");
      }
    } finally {
      if (state.day && state.day.date === date) {
        state.day.loading = false;
        onChange();
      }
    }
  });

  return state;
}
const modelScope = bindPanelScope("panel-models", "model", renderModels);
const clientScope = bindPanelScope("panel-clients", "client", renderClients);

/* 主机明细 owns the plain 今日/本月/全部 group only — no 某日 toggle: the
   aggregate merges every host's daily series into fleet_daily, so a single
   host's day breakdown cannot be served without a core change. */
const hostScope = { scope: "today" };
document.querySelectorAll("#panel-hostdetail .scope").forEach((btn) => {
  btn.addEventListener("click", () => {
    hostScope.scope = btn.dataset.scope;
    document.querySelectorAll("#panel-hostdetail .scope").forEach((b) => {
      b.classList.toggle("active", b === btn);
    });
    if (lastDashboard) renderHostDetail();
  });
});

/* ---------- kpi (rolling counters, token-monitor style) ---------- */

const kpiEls = {
  today: { el: $("today-tokens"), last: null, probe: "" },
  month: { el: $("month-tokens"), last: null, probe: "" },
  all: { el: $("all-tokens"), last: null, probe: "" },
};

function easeOutQuart(t) { return 1 - Math.pow(1 - t, 4); }

/* All three cards share ONE number size (user feedback 2026-08-29: mixed
   sizes across the cards looked broken). Measured, not guessed from char
   counts: start at 19px, step down until the longest of the previous/next
   formatted values fits inside its card. Full digits always, never compact. */
function applyKpiFontSize() {
  for (let size = 19; size >= 11; size -= 2) {
    let fits = true;
    for (const key of ["today", "month", "all"]) {
      const entry = kpiEls[key];
      const box = entry.el.parentElement; // .kpi-value (overflow: hidden)
      const prevText = entry.el.textContent;
      entry.el.textContent = entry.probe;
      box.style.fontSize = size + "px";
      if (box.scrollWidth > box.clientWidth) fits = false;
      entry.el.textContent = prevText;
      if (!fits) break;
    }
    if (fits) return;
  }
}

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

function setKpis(today, month, all) {
  const values = { today, month, all };
  for (const key of ["today", "month", "all"]) {
    const entry = kpiEls[key];
    const nextText = fmt.format(values[key].tokens);
    const prevText = entry.last == null ? nextText : fmt.format(entry.last);
    entry.probe = nextText.length >= prevText.length ? nextText : prevText;
  }
  applyKpiFontSize();
  animateNumber(kpiEls.today, today.tokens);
  animateNumber(kpiEls.month, month.tokens);
  animateNumber(kpiEls.all, all.tokens);
  $("today-cost").textContent = fmtCost(today.cost);
  $("month-cost").textContent = fmtCost(month.cost);
  $("all-cost").textContent = fmtCost(all.cost);
}

/* resizes change the card width — re-fit (cheap: 3 boxes, ≤5 steps) */
window.addEventListener("resize", applyKpiFontSize);

/* Sparkline in the KPI card corner — `days` is already the exact window to
   draw: today card = last 7 entries of daily30, month card = this calendar
   month's entries from daily366, all card = the full 30-day window. Every
   card shows a different, real series. */
function renderKpiSpark(prefix, days) {
  const el = $("spark-" + prefix);
  if (!el) return;
  el.innerHTML = ""; // clear before the guard: a stale last-month curve must
  if (!days || days.length < 2) return; // never survive into the new month (P1-13)
  const svgNS = "http://www.w3.org/2000/svg";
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
  const firstDay = d.detail_first_date || "";
  for (const input of [$("model-day-input"), $("client-day-input")]) {
    input.min = firstDay;
    input.max = localToday();
  }
  setKpis(d.today, d.month, d.all_time);
  renderKpiSpark("today", d.daily30.slice(-7));
  const thisMonth = monthKey(d.daily366[d.daily366.length - 1].date);
  renderKpiSpark("month", monthDays(d.daily366, thisMonth));
  renderKpiSpark("all", d.daily30);
  renderTodayDelta("today", d.daily366);
  renderMonthDelta("month", d.daily366);
  renderStatus(d.status);
  renderChart();
  if (activeTab === "hosts") renderHosts(d.devices);
  if (activeTab === "hostdetail") renderHostDetail();
  if (activeTab === "models") renderModels();
  if (activeTab === "clients") renderClients();
}

/* status: structured DTO — level drives the color, the mirror chip is an
   independent dimension. No keyword grepping out of the sentence (P1-9). */
function renderStatus(status) {
  const el = $("status-text");
  el.textContent = status.text;
  el.classList.toggle("error", status.level === "error");
  el.classList.toggle("ok", status.level === "ok");
  const chip = $("mirror-chip");
  if (status.mirror.state === "failed") {
    chip.hidden = false;
    chip.title = status.mirror.message || "";
  } else {
    chip.hidden = true; // ok stays quiet, off means "not my business"
  }
}

/* Backend updatedAt is a UTC RFC3339 instant; render it in the local zone
   with the calendar date and the clock time on separate lines. Returns null
   when the string is unparseable (caller falls back to the raw text). */
function localStamp(updatedAt) {
  const d = new Date(updatedAt);
  if (isNaN(d.getTime())) return null;
  const p = (n) => String(n).padStart(2, "0");
  return {
    date: d.getFullYear() + "-" + p(d.getMonth() + 1) + "-" + p(d.getDate()),
    time: p(d.getHours()) + ":" + p(d.getMinutes()) + ":" + p(d.getSeconds()),
  };
}

/** Local calendar day "YYYY-MM-DD" — the date picker's `max`. */
function localToday() {
  const p = (n) => String(n).padStart(2, "0");
  const now = new Date();
  return now.getFullYear() + "-" + p(now.getMonth() + 1) + "-" + p(now.getDate());
}

function renderHosts(devices) {
  const box = $("hosts");
  box.innerHTML = "";
  if (!devices.length) {
    const span = document.createElement("span");
    span.className = "status-text";
    span.style.color = "var(--muted)";
    span.textContent = "暂无主机数据";
    box.append(span);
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
    const stamp = localStamp(d.updated_at);
    const dateLine = document.createElement("div");
    const timeLine = document.createElement("div");
    if (stamp) {
      dateLine.textContent = "更新于 " + stamp.date;
      timeLine.textContent = stamp.time + (d.expired ? " · 已过期" : "");
    } else {
      dateLine.textContent = "更新于 " + d.updated_at;
      timeLine.textContent = d.expired ? "已过期" : "";
    }
    meta.append(dateLine, timeLine);
    main.append(name, meta);

    const nums = document.createElement("div");
    nums.className = "host-nums";
    nums.append(
      hostNum("今日 tokens", fmt.format(d.today_tokens), fmtCost(d.today_cost)),
      hostNum("本月 tokens", fmt.format(d.month_tokens), fmtCost(d.month_cost))
    );

    row.append(avatar, main, nums);
    box.append(row);
  }
}

/* Three stacked lines (period label / token count / cost) mirror the KPI
   card structure, so the big numbers read as tokens at a glance. */
function hostNum(label, tokens, cost) {
  const cell = document.createElement("div");
  cell.className = "host-num";
  const head = document.createElement("div");
  head.className = "host-num-label";
  head.textContent = label;
  const b = document.createElement("b");
  b.textContent = tokens;
  const span = document.createElement("span");
  span.textContent = cost;
  cell.append(head, b, span);
  return cell;
}

/* ---------- key tables: models (with cost) & clients (no cost) ---------- */

/* Shared renderer for the by-model, by-client and host-detail tables. The
   share bar and percentage live in one stacked column so the name column
   keeps ~99px of text width at 460px (P1-11). A row with `muted: true`
   renders grayed — used for hosts whose selected window has expired. */
function renderKeyTable(tbodyId, rows, withCost, emptyText) {
  const tbody = $(tbodyId);
  tbody.innerHTML = "";
  if (!rows.length) {
    const tr = document.createElement("tr");
    const td = document.createElement("td");
    td.colSpan = withCost ? 4 : 3;
    td.textContent = emptyText;
    td.style.color = "var(--muted)";
    tr.append(td);
    tbody.append(tr);
    return;
  }
  const peak = Math.max(...rows.map((r) => r.tokens), 1);
  const totalTokens = rows.reduce((s, r) => s + r.tokens, 0);
  for (const r of rows) {
    const tr = document.createElement("tr");
    if (r.muted) tr.className = "muted";

    const tdName = document.createElement("td");
    tdName.className = "model-cell";
    tdName.textContent = r.name;

    const tdTokens = document.createElement("td");
    tdTokens.className = "num";
    tdTokens.textContent = fmt.format(r.tokens);

    tr.append(tdName, tdTokens);

    if (withCost) {
      const tdCost = document.createElement("td");
      tdCost.className = "num";
      tdCost.textContent = fmtCost(r.cost);
      tr.append(tdCost);
    }

    const tdShare = document.createElement("td");
    const bar = document.createElement("div");
    bar.className = "model-bar";
    bar.style.width = Math.max(2, (r.tokens / peak) * 100) + "%";
    const pct = document.createElement("span");
    pct.className = "model-pct";
    pct.textContent = (totalTokens ? (r.tokens / totalTokens) * 100 : 0).toFixed(1) + "%";
    tdShare.append(bar, pct);
    tr.append(tdShare);

    tbody.append(tr);
  }
}

function renderModels() {
  if (modelScope.scope === "day") {
    const day = modelScope.day;
    // DayDetailView keys the name as `model`; the shared table reads `name`
    const rows = day ? day.models.map((r) => ({ name: r.model, tokens: r.tokens, cost: r.cost })) : [];
    renderKeyTable("model-rows", rows, true, day && day.loading ? "加载中…" : "该日暂无数据");
    return;
  }
  if (!lastDashboard) return;
  // ModelView keys the name as `model`; the shared table reads `name`
  const rows = (lastDashboard.models[modelScope.scope] || [])
    .map((r) => ({ name: r.model, tokens: r.tokens, cost: r.cost }));
  renderKeyTable("model-rows", rows, true, "暂无模型数据");
}

function renderClients() {
  if (clientScope.scope === "day") {
    const day = clientScope.day;
    renderKeyTable("client-rows", day ? day.clients : [], false, day && day.loading ? "加载中…" : "该日暂无数据");
    return;
  }
  if (!lastDashboard) return;
  renderKeyTable("client-rows", lastDashboard.clients[clientScope.scope] || [], false, "暂无客户端数据");
}

/* ---------- host detail table (今日 / 本月 / 全部, no day mode) ---------- */

/* Rows come straight off the shared `devices` payload — the same data the
   主机 cards read — but sorted here by the active scope's tokens so the
   payload order (device_id) stays untouched and the two views stay
   independent. Expired hosts keep their numbers, grayed per scope. */
function renderHostDetail() {
  if (!lastDashboard) return;
  const scope = hostScope.scope; // "today" | "month" | "all_time"
  const rows = (lastDashboard.devices || [])
    .map((d) => ({
      name: d.hostname || "?",
      tokens: d[scope + "_tokens"],
      cost: d[scope + "_cost"],
      muted: scope === "today"
        ? d.today_expired
        : scope === "month"
          ? d.month_expired
          : false, // allTime never expires
    }))
    .sort((a, b) => b.tokens - a.tokens);
  renderKeyTable("hostdetail-rows", rows, true, "暂无主机数据");
}

/* ---------- svg helpers ---------- */

function svgEl(tag, attrs) {
  const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
  return el;
}

/* ---------- tooltip (wants to *stay* while the pointer rests) ---------- */

let tooltipTimer = null;

/* DOM-built (never innerHTML — tooltip content may someday carry model or
   host names from third-party client logs, and Tauri turns XSS into native
   API access, P1-14). Offset lives ONLY here: clamp the final coordinates,
   no CSS transform re-shifting them (P0-2). */
function showTooltip(x, y, d) {
  clearTimeout(tooltipTimer);
  const tip = $("tooltip");
  const date = document.createElement("div");
  date.className = "tt-date";
  date.textContent = d.date;
  const tokens = document.createElement("div");
  tokens.className = "tt-val";
  tokens.textContent = fmt.format(d.tokens) + " tokens";
  const cost = document.createElement("div");
  cost.className = "tt-val";
  cost.textContent = fmtCost(d.cost);
  tip.replaceChildren(date, tokens, cost);
  tip.hidden = false;
  const w = tip.offsetWidth, h = tip.offsetHeight;
  const PAD = 8, GAP = 14;
  tip.style.left = Math.max(PAD, Math.min(x + GAP, window.innerWidth - w - PAD)) + "px";
  tip.style.top = Math.max(PAD, Math.min(y - h / 2, window.innerHeight - h - PAD)) + "px";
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
      label.textContent = "近 30 天（tokens）";
      renderBars(lastDashboard.daily30, box, W); break;
    case "line":
      label.textContent = "近 30 天（tokens）";
      renderLine(lastDashboard.daily30, box, W); break;
    case "heat":
      label.textContent = "近一年（tokens）";
      setAvgLabel(0); // no mean line on the heatmap — clear the title number
      renderHeatmap(lastDashboard.daily366, box, W); break;
  }
  lastChartW = W; // RO guard baseline (P1-15)
}

// Redraw on window resize: the viewBox is bound to the container width, so a
// stretch must re-layout rather than let preserveAspectRatio squash it.
// Without a width guard, renderChart's clear+rebuild would re-trigger the
// observer the moment content height stops being pinned by min-height — an
// infinite redraw loop waiting to happen (P1-15).
let chartResizeRaf = null;
let lastChartW = 0;
function observeChartResize() {
  const box = $("chart-view");
  if (!box || !window.ResizeObserver) return;
  new ResizeObserver((entries) => {
    const w = Math.round(entries[0].contentRect.width);
    if (w === lastChartW || chartResizeRaf || !lastDashboard || activeTab !== "charts") return;
    lastChartW = w;
    chartResizeRaf = requestAnimationFrame(() => {
      chartResizeRaf = null;
      renderChart();
    });
  }).observe(box);
}

/* ---------- 30-day bars ---------- */

/** 30-day mean is drawn as a full-width dashed line; the number lives in the
    panel title (right side, empty whitespace) instead of a chip that could
    sit under a tall bar (P1-11). */
function setAvgLabel(avg) {
  const el = $("chart-avg-label");
  el.textContent = avg > 0 ? " · 30日均 " + fmtAxis(avg) : "";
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

  // 30-day mean reference line (full-width dashed, no inline label)
  const meanY = padT + plotH - (avg / peak) * plotH;
  g.append(svgEl("line", {
    x1: padL, y1: meanY, x2: W - 14, y2: meanY,
    stroke: "var(--muted)", "stroke-width": 1.2, "stroke-dasharray": "6 5", opacity: 0.7,
  }));
  setAvgLabel(avg);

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
      showTooltip(e.clientX, e.clientY, d);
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

  // 30-day mean reference line (full-width dashed, no inline label)
  const meanY = py(avg);
  g.append(svgEl("line", {
    x1: padL, y1: meanY, x2: W - 14, y2: meanY,
    stroke: "var(--muted)", "stroke-width": 1.2, "stroke-dasharray": "6 5", opacity: 0.7,
  }));
  setAvgLabel(avg);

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
      showTooltip(e.clientX, e.clientY, d);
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
  const padL = 20, padR = 6, padB = 16; // padL leaves room for the weekday labels
  // Monday-first alignment (P1-7): without the lead offset every column
  // starts on the window's first weekday, so no row can be labeled and month
  // marks drift by up to a column. The trailing partial column becomes
  // "this week in progress" — GitHub's convention, not a defect.
  const startDow = new Date(days[0].date + "T00:00:00").getDay(); // 0=周日
  const lead = (startDow + 6) % 7; // days from Monday to the window start
  const cols = Math.ceil((lead + days.length) / 7);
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

  const WEEKDAY_LABELS = ["一", "三", "五"];
  for (let r = 0; r < WEEKDAY_LABELS.length; r++) {
    const lab = svgEl("text", {
      x: padL - 6, y: r * 2 * (CELL + GAP) + CELL / 2 + 3,
      "text-anchor": "end", fill: "var(--muted)", "font-size": 8,
    });
    lab.textContent = WEEKDAY_LABELS[r];
    g.append(lab);
  }

  days.forEach((d, i) => {
    if (!d) return;
    const col = Math.floor((i + lead) / 7), row = (i + lead) % 7;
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
    const col = Math.floor((i + lead) / 7);
    const lab = svgEl("text", { x: padL + col * (CELL + GAP), y: H - 3, fill: "var(--muted)", "font-size": 9 });
    lab.textContent = m.slice(5) + "月";
    g.append(lab);
  }

  svg.append(g);
  box.append(svg);

  // Container-level hit testing: hover any cell (or the gaps around it)
  // keeps the tooltip visible; it only hides when the pointer leaves the
  // chart. Per-cell enter/leave flickered on the gaps. Inverse of the lead
  // layout: i = col*7 + row - lead, else the hovered date shifts by `lead`.
  svg.addEventListener("pointermove", (e) => {
    const r = svg.getBoundingClientRect();
    const vx = ((e.clientX - r.left) / r.width) * W;
    const vy = ((e.clientY - r.top) / r.height) * H;
    const col = Math.floor((vx - padL) / (CELL + GAP));
    const row = Math.floor(vy / (CELL + GAP));
    const i = col * 7 + row - lead;
    const d = (row >= 0 && row < 7 && col >= 0 && col < cols && i >= 0 && i < days.length)
      ? days[i] : null;
    if (d) {
      showTooltip(e.clientX, e.clientY, d);
    } else {
      hideTooltip(150);
    }
  });
  svg.addEventListener("pointerleave", () => hideTooltip(0));

  const legend = document.createElement("div");
  legend.className = "legend";
  const less = document.createElement("span");
  less.textContent = "少";
  legend.append(less);
  for (let l = 0; l < HEAT_LEVELS.length; l++) {
    const sw = document.createElement("span");
    sw.className = "legend-swatch";
    sw.style.background = HEAT_LEVELS[l];
    legend.append(sw);
  }
  const more = document.createElement("span");
  more.textContent = "多";
  legend.append(more);
  box.append(legend);
}

/* ---------- polling: ONE scheduler owns nextAt (P1-6) ---------- */

/* Two clocks used to race: setInterval fired on its own beat while nextAt
   was reset by every refresh, so the countdown promised a time the interval
   ignored (refresh arrived 31s early) and nothing prevented overlapping
   scans — which run seconds each and write devices/*.json twice. Now a
   single recursive setTimeout schedules, `nextAt` is written only by
   scheduleNext, inFlight guards re-entry, and hidden windows stop polling. */
let autoTimer = null;
let inFlight = false;
let nextAt = null; // null = scheduler not armed (hidden window / boot)

function tickCountdown() {
  const el = $("next-scan");
  if (nextAt == null) { el.textContent = "已暂停"; return; }
  const left = Math.max(0, Math.ceil((nextAt - Date.now()) / 1000));
  el.textContent = left ? left + "s 后刷新" : "刷新中…";
}

/* P0-5: a scan takes 10-30s of silent work — the button must say so. */
function setScanning(on) {
  const btn = $("scan-btn");
  btn.disabled = on;
  btn.textContent = on ? "扫描中…" : "立即扫描";
}

async function refresh() {
  if (!window.__TAURI__) return;
  if (inFlight) return;
  inFlight = true;
  setScanning(true);
  try {
    renderDashboard(await window.__TAURI__.core.invoke("refresh_dashboard"));
    await refreshDayScopes();
  } catch (err) {
    $("status-text").textContent = "刷新失败: " + String(err);
    $("status-text").classList.add("error");
  } finally {
    inFlight = false;
    setScanning(false);
  }
}

/* A background refresh just replaced the cached aggregate; day mode re-asks
   the backend so the picked day stays current. Silent on failure — the scan
   status line already reports the real error. */
function refreshDayScopes() {
  const jobs = [];
  for (const scope of [modelScope, clientScope]) {
    if (scope.scope !== "day" || !scope.day || scope.day.loading) continue;
    const date = scope.day.date;
    jobs.push(
      window.__TAURI__.core.invoke("day_detail", { date }).then((detail) => {
        if (scope.day && scope.day.date === detail.date) {
          scope.day.models = detail.models;
          scope.day.clients = detail.clients;
        }
      }).catch(() => {})
    );
  }
  if (!jobs.length) return Promise.resolve();
  return Promise.all(jobs).then(() => { renderModels(); renderClients(); });
}

function scheduleNext() { // the only writer of nextAt
  clearTimeout(autoTimer);
  nextAt = Date.now() + REFRESH_MS;
  autoTimer = setTimeout(async () => { await refresh(); scheduleNext(); }, REFRESH_MS);
}

/* Manual scans re-arm through scheduleNext (never writing nextAt directly):
   the countdown restarts from scan completion, single-writer preserved. */
$("scan-btn").addEventListener("click", async () => {
  await refresh();
  scheduleNext();
});

document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    clearTimeout(autoTimer);
    autoTimer = null;
    nextAt = null; // cleared with the timer, or the countdown sticks at 0
  } else if (!autoTimer) {
    refresh().then(scheduleNext); // back to the front: catch up immediately
  }
});

if (!window.__TAURI__) {
  $("status-text").textContent = "未检测到 Tauri 运行时（请用 tokenmon-tauri.exe 打开）";
  $("status-text").classList.add("error");
}

if (window.__TAURI__) {
  setInterval(tickCountdown, 1000); // 1s heartbeat; nextAt == null → 「已暂停」
  refresh();
  scheduleNext(); // arm the 60s beat; while the first scan runs the countdown
  // hits 0 and shows「刷新中…」, which doubles as its progress signal
}