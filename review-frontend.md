# tokenmon Tauri 前端审查（ui-web + src-tauri 接线）

审查范围：`ui-web/{index.html,tokens.css,app.js}`、`src-tauri/{tauri.conf.json,src/lib.rs,capabilities}`。
对照基线：`src/chart.rs`（egui 版图表）、`README.md`、TUI 行为。

## 搁置项（用户决定暂不处理）

- ~~P0-1 内嵌 48MB 字体~~ —— 用户明确搁置。
- ~~P0-3 delta 不完整周期对比~~ —— 用户明确搁置。

---

## 勘误（第二轮复核，均已对代码验证）

第一轮有五处判断有误或说轻了。原始条目已在下文就地更正，这里集中列出差异。

### 勘误 1 —— P1-6 并发扫描概率算错了一个数量级，升级为 P0

原文算的是「手点落在定时刷新前 0.5s 内才会撞车」，隐含假设**扫描瞬间完成**。错。一次扫描 10~30s，而 `setInterval` 回调**不看 `btn.disabled`**——禁用只挡人手，挡不住定时器。所以只要手动扫描没跑完就撞上下一个整分节点，两个 `spawn_blocking` 就并行跑。

命中概率 ≈ 扫描时长 ÷ 60s = **17%~50%**，不是 0.8%。

### 勘误 2 —— P1-9 不是防御性优化，是现行 bug：镜像失败显示绿色

`fleet.rs:30` 拼出的状态串同时含两个关键词：

```rust
Ok((_, store::MirrorOutcome::Failed(msg))) => format!("已更新 {now_text} · 镜像失败: {msg}"),
```

`renderStatus` 于是把 `error` 和 `ok` **两个 class 都加上**；`tokens.css` 里 `.status-text.error`（282 行）写在 `.status-text.ok`（283 行）**之前**，同特异性后写者胜 → **绿色赢**。

结果：网盘镜像同步失败时，用户看到一句**绿色**的「镜像失败」。

### 勘误 3 —— P0-4「照模型表抄一遍」不成立，数据没传过来

`KpiView.clients` 是 `usize`（`period.clients.len()`），**只传了"有几个客户端"这个数字**。Rust 侧 `Period.clients: BTreeMap<String, i64>` 里每个客户端的用量根本没上 wire。要补这个页面必须先改 Rust 加字段。

两个补充事实：

- Rust 侧**没有** clients 的成本 map（`model_costs` 有，clients 没有），所以即使加了字段也拿不到成本列。
- egui 版客户端页本来就没成本列：`gui.rs:599` 传的是 `key_rows(&period.clients, None, …)`，`gui.rs:786` 有测试断言 `rows[0].cost == None`。照抄时别把成本列带上。

相比之下「从 DTO 删掉」才是真正的一行改动。

### 勘误 4 —— P1-10 对比度数字说满了，且主机头像那节漏判

切深字后 chip（实底 `var(--accent)`）的对比度精算：

| accent | 白字 | 深字 | chip 取哪个 |
|---|---|---|---|
| 星辉蓝 `#5b9dff` | 2.72 | **7.14** | 深 |
| 苹果蓝 `#0071e3` | **4.70** | 4.14 | 白 |
| 翡翠绿 `#10b981` | 2.54 | **7.66** | 深 |
| 琥珀橙 `#f59e0b` | 2.15 | **9.05** | 深 |
| 蔷薇粉 `#ec4899` | 3.53 | **5.51** | 深 |
| 紫罗兰 `#8b5cf6` | 4.23 | **4.59** | 深 |

原文「都能到 6:1 以上」只对四个色成立；**粉 5.51、紫 4.59**，过线（4.5）但没那么富余。

更要紧的是**主机头像被漏判**。它用 `linear-gradient(135deg, var(--accent), var(--accent-deep))`，一个字色要同时伺候渐变的亮头和暗头（`--accent-deep` = `shade(hex, -35)`）：

| accent | 亮头+白 | 亮头+深 | 暗头+白 | 暗头+深 | 头像 |
|---|---|---|---|---|---|
| 星辉蓝 | 2.72 | 7.14 | 4.21 | 4.61 | 深 ✓ |
| 苹果蓝 | 4.70 | 4.14 | 7.37 | 2.64 | 白 ✓ |
| 翡翠绿 | 2.54 | 7.66 | 3.80 | 5.11 | 深 ✓ |
| 琥珀橙 | 2.15 | 9.05 | 3.19 | 6.08 | 深 ✓ |
| 蔷薇粉 | 3.53 | 5.51 | 5.24 | 3.71 | **两端都无解** |
| 紫罗兰 | 4.23 | 4.59 | 6.74 | 2.88 | **两端都无解** |

粉：深字暗头 3.71 不够，白字亮头 3.53 不够。紫：深字暗头 2.88 不够，白字亮头 4.23 不够。**单个字色救不了渐变，收窄也救不了**：暗头收到 `color-mix(in srgb, var(--accent) 88%, #000)` 后，粉配深字约 4.39、紫约 3.71，仍不过线；紫的 accent 本身离深字 4.5 线只剩 0.005 的亮度余量，要收到 ~97% 渐变就名存实亡。**真解只有一条：头像改纯色底 `var(--accent)`，字色沿用 `--accent-fg`**（粉 5.51、紫 4.59、其余更高，全部过线）；`--accent-deep` 降级为头像的 1px 描边色，不再进渐变。

### 勘误 5 —— P1-7 的改法漏了悬停换算，末列那条是误报

- **改法漏了一处**：布局改成 `idx = i + lead` 之后，热力图的 `pointermove` 命中测试**必须同步反解**，否则悬停显示的日期会整体错位 `lead` 格：

```js
const i = col * 7 + row - lead;   // 原来是 col * 7 + row
const d = days[i];
```

- **末列是误报**：对齐之后最后一列就是「本周还没过完」（周一起到今天，后面几行留空），这正是 GitHub 热力图的样子，不是缺陷。原文的「366 = 52×7+2 → 末列只剩 2 格」只在**未对齐**的当前实现下成立，对齐后自动消失。

---

## 第三轮终审修订（合并稿复审，六处，均已对代码/实算验证）

第二轮合并稿本身有六处问题，已就地改正：

1. **P1-10 代码块自相矛盾**：`.host-avatar { color: var(--accent-fg) }` 与"不能用在头像"的警告并存。随第 3 条把头像底改纯色后，该行成立。
2. **`StatusView.mirror_ok: bool` 违反原则 4**：镜像有三态（未配置 / 健康 / 失败），bool 表达不了"未配置"——填 true 是假信号，填 false 是假警报。改 `MirrorState` 枚举，`NotConfigured` 时前端不渲染 chip。
3. **头像"收窄渐变"救不回来**（88% 时粉 4.39、紫 3.71）→ 定为纯色底，见勘误 4 的更新与 P1-10 的 CSS 片段。
4. **P1-6 改法缺接线**：启动如何首次调度没写、`nextAt` 声明没跟着改 `null`、`refresh()` 丢了 Tauri 早退——照抄会得到永不轮询 / 双时钟并存 / 隐藏恢复后卡「刷新中…」的页面。
5. **P1-10 亮度列四个旧值**（与同行对比度列不自洽）+ **标题「六个全部不达」与正文「五个不达标」矛盾**。
6. **主题色定稿**：全局一个，浅色主题三个 accent 变量删除（见 P2 对应条目）。

---

以下为各项展开版（现象 / 根因 / 为什么现在没炸 / 改法），已含上述全部更正。

---

## P0（必修）

### P0-2 tooltip 双重偏移

**现象。** 悬停图表时 tooltip 底边贴在光标上，而不是竖直居中；贴窗口右缘时右侧被切掉约 4px；窗口压到最小高度（520）且滚动到顶部时，tooltip 上半部分会飞出屏幕。

**根因。** 偏移量被算了两遍，一处 CSS 一处 JS：

```css
/* tokens.css:421 */
.tooltip { transform: translate(14px, -50%); }
```

```js
/* app.js:423-424 */
tip.style.left = Math.min(x + 14, window.innerWidth - w - 10) + "px";
tip.style.top  = Math.max(10, Math.min(y - h / 2, window.innerHeight - h - 10)) + "px";
```

逐项拆：

| | JS 写出 | transform 再叠加 | 实际 |
|---|---|---|---|
| 水平 | `x + 14` | `+14px` | `x + 28` |
| 水平（clamp 生效时） | `innerWidth - w - 10` | `+14px` | 右边界 `innerWidth + 4` → **溢出 4px** |
| 垂直 | `y - h/2` | `-50%` = `-h/2` | 顶边 `y - h`，底边 `y` → **整块上移半高** |
| 垂直（顶部钳制时） | `Math.max(10, …)` 钳到 10 | `-h/2` | 顶边 `10 - h/2`，h≈52 时 **顶边 -16px** |

关键点是 **clamp 算在 transform 之前**：JS 以为自己在给最终位置做边界约束，实际上约束的是"再被推走 14px / 半高之前"的坐标。

**为什么现在没炸。** 图表区在 640px 窗口里位于 y≈250 以下，`y - h/2` 远大于 10，顶部钳制几乎不触发；右侧溢出 4px 在 460px 窗口上肉眼接近不可见。所以日常只表现为"tip 偏上"，容易被当成设计选择而不是 bug。

**改法。** `transform` 只保留一处。推荐删掉 CSS 那行，让 JS 的钳制成为最终真值：

```css
.tooltip { /* 去掉 transform */ }
```

```js
const PAD = 8, GAP = 14;
tip.style.left = Math.max(PAD, Math.min(x + GAP, window.innerWidth  - w - PAD)) + "px";
tip.style.top  = Math.max(PAD, Math.min(y - h / 2, window.innerHeight - h - PAD)) + "px";
```

---

### P0-4 `clients` / `id` 字段白传

`KpiView.clients`（每个周期的客户端数）和 `DeviceView.id` 都序列化了，`app.js` 里 grep 不到任何消费者——`clients` 只出现在文件头的契约注释里。

- egui 版（`gui.rs`）和 TUI 版（`tui.rs`）都有 **按客户端** 视图，web 版缺这一档。
- `DeviceView.id` 同理：主机行只渲染了 hostname / updated_at / expired / 两组数值。

**改法（二选一，但成本差很多）。**

- **删掉**（一行改动）：`KpiView.clients` / `DeviceView.id` 直接移除即可。
- **补页面**（要先改 Rust，不是前端能独立完成的）：见勘误 3 —— 传过来的只有 `usize` 计数，没有每个客户端的用量；Rust 侧还得加一个 `Vec<ClientView>`。而且 **没有 clients 的成本 map**，所以页面不该带成本列（egui 版就是这么做的，有测试兜着）。

---

### P0-5 扫描期间零反馈

`lib.rs:133` 的注释写明「一次扫描要解析所有客户端日志，是秒级工作」，实际可达 10~30s。但 `refresh()` 只做了：

```js
btn.disabled = true;
/* … finally 里 btn.disabled = false */
```

按钮变灰，界面其余部分毫无变化。用户点「立即扫描」之后得不到任何"正在干活"的信号，只能反复点（而按钮已禁用，看上去像卡死）。

**改法。** 按钮文案切换 + 状态行给不确定进度：

```js
btn.textContent = "扫描中…";
/* finally: btn.textContent = "立即扫描"; */
```

配合 P1-6 把倒计时逻辑一起理顺。

---

## P1（体验与正确性）

### P1-6 轮询：两个独立时钟，且没有 in-flight 守卫

代码里有两个互不沟通的时钟：

```js
setInterval(() => { refresh(); }, REFRESH_MS);   // 时钟 A：固定 60s 节拍，永不被重置
$("scan-btn").addEventListener("click", refresh); // 手动扫描也走同一个 refresh
// refresh() 内部：nextAt = Date.now() + REFRESH_MS;   // 时钟 B：倒计时，每次 refresh 都重置
```

**后果 1 —— 倒计时跳变。** 手动点一次之后，时钟 B 被推后 60s，时钟 A 照原节拍走：

- t=0 首扫，nextAt=60；interval 已注册，将在 60/120/180 触发
- t=60 自动刷新，nextAt=120
- t=90 手动点击 → nextAt=150，倒计时从 60 重新往下走
- t=119 倒计时显示 **31s**
- t=120 interval 到点 → 真的刷新了，倒计时跳回 60

用户看到的是"倒计时走到 31 突然刷新并跳回 60"，即**刷新比倒计时承诺的早了 31s**。

**后果 2 —— 并发扫描（高概率，本条应为 P0）。** `btn.disabled` 只挡连点，**不挡 `setInterval`**：

```js
setInterval(() => { refresh(); }, REFRESH_MS);   // 不检查 btn.disabled，也不检查 in-flight
```

定时器触发时压根不看有没有扫描在跑。所以只要手动扫描还没结束就撞上下一个整分节点，两个 `refresh()` 同时挂起 → 后端两个 `spawn_blocking` 并行跑 `fleet::scan_pass` → **两次全量扫描、两次本地写 `devices/*.json`**（镜像写有 5 分钟节流会挡掉第二次，但本地写和 CPU 开销是实打实的）。

命中概率 ≈ 扫描时长 ÷ 60s。单次扫描 10~30s → **17%~50%**。

（另有一种同源情况：某台机器慢到单次扫描超过 60s，那么**不用手点也会**自我重叠。）

**后果 3 —— 隐藏窗口仍在跑重扫描。** 最小化后每 60s 继续全量解析客户端日志。

**改法。** 单一调度器 + in-flight 守卫：

```js
let autoTimer = null, inFlight = false;

async function refresh() {
  if (!window.__TAURI__) return; // 浏览器直开 index.html：保留原早退（app.js:735），别丢
  if (inFlight) return;          // 关键：并发守卫
  inFlight = true;
  setScanning(true);             // 按钮文案 + 禁用
  try {
    renderDashboard(await window.__TAURI__.core.invoke("refresh_dashboard"));
  } catch (err) { /* … */ }
  finally {
    inFlight = false;
    setScanning(false);
  }
}

function scheduleNext() {        // 递归 setTimeout，不再用 setInterval
  clearTimeout(autoTimer);
  nextAt = Date.now() + REFRESH_MS;
  autoTimer = setTimeout(async () => { await refresh(); scheduleNext(); }, REFRESH_MS);
}

// 手动扫描也走 scheduleNext：刚扫完却显示"37s 后刷新"会让用户困惑。
// 关键是仍然只有这一个写入者，不违反单一事实来源。
$("scan-btn").addEventListener("click", async () => { await refresh(); scheduleNext(); });

document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    clearTimeout(autoTimer); autoTimer = null;
    nextAt = null;                       // 见下：不清掉会卡在"刷新中…"
  } else if (!autoTimer) {
    refresh().then(scheduleNext);        // 恢复可见立刻补一次
  }
});
```

**三处接线件，漏一处本条就白修：**

- `nextAt` 的声明（app.js:723 的 `let nextAt = 0`）改成 `let nextAt = null`——hidden 分支置的是 null、`tickCountdown` 判的是 `== null`，声明不改就接不住。
- `refresh()` 保留开头的 `if (!window.__TAURI__) return;`（app.js:735，上面片段已含）——浏览器直接开 index.html 不能退化成报错刷屏。
- 启动段整体替换 app.js:752-755，旧的 `setInterval(() => { refresh(); }, REFRESH_MS)` 必须删掉，否则新旧两个时钟并存，本条白修：

```js
if (window.__TAURI__) {
  setInterval(tickCountdown, 1000);   // 倒计时 1s 心跳，nextAt == null 时显示「已暂停」
  refresh();
  scheduleNext();                     // 首扫即起 60s 节拍：扫描中倒计时归零恰好显示「刷新中…」
}
```

**注意一个连带坑。** `tickCountdown` 每 1s 无条件跑，`left = Math.max(0, …)`，所以 `nextAt` 一旦是过去时间就永远显示「刷新中…」。窗口隐藏时若只 `clearTimeout` 而不把 `nextAt` 置空，最小化期间倒计时会永久停在「刷新中…」这个假状态上。`tickCountdown` 要跟着处理：

```js
function tickCountdown() {
  const el = $("next-scan");
  if (nextAt == null) { el.textContent = "已暂停"; return; }
  const left = Math.max(0, Math.ceil((nextAt - Date.now()) / 1000));
  el.textContent = left ? left + "s 后刷新" : "刷新中…";
}
```

---

### P1-7 热力图：几何其实是对的，缺的是对齐与标签

> **更正上一版判断。** 我先前写"列不是自然周、读不出工作日/周末节律"，这个说法过重了，复核如下。

`col = Math.floor(i / 7), row = i % 7`，而 `i` 每天 +1：

- **行轴是恒定的星期轴。** `row = i % 7`，星期也是每天 +1，所以同一个 `row` 值永远对应同一个星期几——只是整体旋转了一个 `startDow`，没标出来。
- **列轴也是一致的周。** 每列含 7 个连续日，且因为 `7c mod 7 = 0`，**每一列都从同一个星期几开始**。列与列之间完全可比。

所以工作日/周末的模式**物理上一直都在**，只是认不出来。真正的问题是三个：

1. **没有行标 → 看不出哪两行是周末。** 周末行永远固定在某两行（由 `startDow` 决定），但没有任何标注，用户只能看到"有两条颜色浅的横带"而不知道它代表什么。这是对热力图语义最大的浪费。
2. **周边界是任意的。** 每列从"窗口首日那个星期几"开始，不是周一起、也不是周日起。月份标签放在"该月首次出现的列"上，误差最多约一列（6 天）。

（原列在这里的「尾列残缺」是误报：对齐之后末列就是"本周还没过完"，跟 GitHub 一致。见勘误 5。）

**改法。** 不用改几何，补三样即可：

```js
const startDow = new Date(days[0].date + "T00:00:00").getDay();      // 0=周日
const MON_FIRST = (d) => (d + 6) % 7;                                // 转成 0=周一
const lead = MON_FIRST(startDow);                                    // 前导空格数
const idx  = (i) => i + lead;
const cols = Math.ceil((lead + days.length) / 7);
// 绘制：col = Math.floor(idx(i) / 7), row = idx(i) % 7；跳过 idx < lead 的格子
// 左侧留 padL≈16 放「一/三/五」行标
// 月份标签用 idx 反算列：col(first day of month) 而不是 col(i)
```

**但命中测试必须同步反解**，否则悬停显示的日期会整体错位 `lead` 格（勘误 5）：

```js
// 原来是 const i = col * 7 + row;
const i = col * 7 + row - lead;
const d = (row >= 0 && row < 7 && col >= 0 && col < cols) ? days[i] : null;
```

---

### P1-8 KPI 主数字缩到 11px

> **用户决定（2026-08-28/29，两轮）：本条按用户方案落地，不采用紧凑记数。** 保留完整数字；卡片加高为上下两区（上区 = 标签 + 大数字，固定比例；下区 = 金额 + 趋势图）；三张卡共享**同一个**字号——从 19px 起按最长数字实测回缩，不再各卡各缩导致数字大小不一。

`kpiFontSize()` 按**格式化后字符串长度**分三档降到 11px。两个问题：

- 用字符数估算宽度本身不准（`1,111,111` 和 `8,888,888` 等宽字体下同长，非等宽下不同）。
- 更根本的是：把 hero number 缩到 11px，跟 13px 的正文、11px 的副文本挤在一起，**"大数字"这个视觉层级直接塌掉**——这恰恰是这个设计语言（token-monitor 系）最核心的特征。

**改法（推荐第一种）。**

- **超阈值改紧凑记数**：主位显示 `1.24M` / `12.3B`，完整值放 `title` 属性并允许选中复制。保住字号，也保住精度可达。
- 或**实测回缩**：`while (el.scrollWidth > el.clientWidth && size > 13) size--`，比字符数启发式准，但仍会在极端值下变小。
- 不要用三档硬跳，视觉上会有明显的"数字一多界面就抖一下"。

---

### P1-9 状态判定靠中文子串匹配

```js
el.classList.toggle("error", text.includes("失败") || text.includes("错误"));
el.classList.toggle("ok",    text.includes("已更新"));
```

`status` 是 Rust 侧拼好的一句人类可读的话（更新时间 + 镜像结果混在一起）。前端从中 grep 关键词反推状态级别。

**这已经是现行 bug，不是防御性优化。** `fleet.rs:30` 的镜像失败分支产出 `已更新 18:55 · 镜像失败: xxx` —— 「已更新」和「失败」**同时命中**，两个 class 都被加上，而 `.status-text.ok`（283 行）写在 `.status-text.error`（282 行）之后，同特异性后写者胜 → **绿色赢**。用户看到的是一句**绿色的「镜像失败」**。（详见勘误 2）

剩下的结构性问题：

- Rust 改一个词、调一下语序、加英文，前端配色全失效；
- 镜像失败这种需要独立视觉呈现的信息，被埋在一句话里没法单独成块。

**改法。** DTO 给结构化状态，前端只做 `level → class` 映射：

```rust
enum MirrorState {
    Ok,              // 镜像健康：写入成功或内容未变被节流（对应 Written / Unchanged）
    Failed(String),  // 已配置但写入失败，带原因
    NotConfigured,   // 没配 netdisk_dir —— 前端不渲染 chip，而不是伪造「正常」
}

struct StatusView {
    level: StatusLevel,   // Ok | Warn | Error —— 主状态，互斥枚举（原则 4）
    text: String,         // 仍然给人读的那句话
    updated_at: String,
    mirror: MirrorState,  // 独立维度，不参与 level 的互斥；不能用 bool：「未配置」
                          // 既不是成功也不是失败。Rust 侧枚举是现成的（MirrorOutcome，
                          // store.rs:105-117，NotConfigured 变体都在），只是 fleet.rs:31
                          // 的 Ok(_) 通配把它和 Unchanged 一起折进了「已更新」文本
}
```

这样镜像状态可以在状态行右侧做成独立的小圆点/chip，而不是塞进句子里靠红字区分。三个态都由数据说话：`Failed` 显红 chip、`NotConfigured` 不渲染（没配网盘的机器不该有一盏常亮的灯）、`Ok` 不渲染或显灰点。

---

### P1-10 accent 上写死白字，六个主题色里五个不达 WCAG AA

```css
.kind.active  { background: var(--accent); color: #fff; }   /* 11px 粗体 */
.host-avatar  { color: #fff; }                              /* 14px 粗体 */
```

按 WCAG 相对亮度公式实算（白字 vs accent，小字需 ≥ 4.5:1）：

| accent | 亮度 L | 白字对比度 | 判定 |
|---|---|---|---|
| 星辉蓝 `#5b9dff`（默认） | 0.3355 | 2.72 | ✗ |
| 苹果蓝 `#0071e3` | 0.1736 | 4.70 | ✓ |
| 翡翠绿 `#10b981` | 0.3640 | 2.54 | ✗ |
| 琥珀橙 `#f59e0b` | 0.4389 | 2.15 | ✗ |
| 蔷薇粉 `#ec4899` | 0.2477 | 3.53 | ✗ |
| 紫罗兰 `#8b5cf6` | 0.1980 | 4.23 | ✗ |

六个色里五个不达标，默认色就是其中之一。用户把主题色切成琥珀橙时最糟（2.15）。

`.host-avatar`（14px 粗体）是**另一件事**，因为它用渐变底，见勘误 4 —— 粉和紫在渐变下**换什么字色都过不了**。

**改法。** 在 `applyAccent()` 里按亮度挑前景色，写成 CSS 变量：

```js
function relLuminance(hex) {
  const n = parseInt(hex.slice(1), 16);
  const [r, g, b] = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
// 白字对比度 = 1.05 / (L + 0.05)；不够就换深色
document.body.style.setProperty("--accent-fg",
  1.05 / (relLuminance(hex) + 0.05) >= 4.5 ? "#ffffff" : "#0b0d12");
```

```css
.kind.active { background: var(--accent); color: var(--accent-fg); }
/* 头像：底从 linear-gradient(var(--accent), var(--accent-deep)) 改纯色 var(--accent)，
   字色才能共用 --accent-fg；--accent-deep 降级为 1px 描边（装饰，无对比度要求） */
.host-avatar { background: var(--accent); border: 1px solid var(--accent-deep); color: var(--accent-fg); }
```

结果：苹果蓝保持白字（4.70），其余五个自动切成深色。但要说准：切深字后星辉蓝 7.14、翡翠绿 7.66、琥珀橙 9.05，而**粉只有 5.51、紫只有 4.59** —— 都过线，只是没那么富余（勘误 4）。

`.host-avatar` 的前提是**底色从渐变改纯色**（见上面 CSS）：渐变底下粉和紫两端无解，收窄也救不回来（88% 时粉 4.39、紫 3.71，勘误 4）；改成纯色 `var(--accent)` 后，字色直接共用 `--accent-fg`，六个色全部过线（最差紫 4.59）。

---

### P1-11 模型表 5 列在 460px 下太挤

`table-layout: fixed`，但只给第 4 列（84px）和第 5 列（52px）定了宽，**剩下三列均分剩余宽度**。

算一下 460px 窗口：

```
460 − body padding 24 − panel padding 30 − scrollbar gutter 9 = 397px
固定列：84 + 52 = 136px
剩余 261px ÷ 3 = 每列 87px
模型列可用文本宽 = 87 − td padding 16 = 71px
```

71px 大概能放 5 个汉字或 11 个拉丁字符。`claude-sonnet-4-20250514` 会被压成 `claude-so…`——而模型名是这一行的**主标识**。Tokens 列（`1,234,567` ≈ 65px + 16 padding = 81px）刚好卡住，成本列（`$.1234567`）同理，都没余量。

**改法（按推荐度）。**

1. **合并占比两列**：占比条和百分比放同一格（条在上、数字在右），省下 84px → 模型列文本宽 71px → **99px**。
2. **占比条改整行衬底**：`background: linear-gradient(90deg, var(--accent) 0 X%, transparent X%)`，完全不占列宽，模型列可拿到约 130px。
3. 显式给百分比宽度而不是让三列均分：

```css
.model-table th:nth-child(1) { width: 42%; }
.model-table th:nth-child(2) { width: 78px; }
.model-table th:nth-child(3) { width: 68px; }
```

顺带加 `thead th { position: sticky; top: 0; background: var(--surface); }`，30+ 模型时表头不该滚走。

---

### P1-12 `--font-mono` 的等宽字体是死代码

```css
--font-mono: "HarmonyOS Sans SC", ui-monospace, "SF Mono", Consolas, "Cascadia Mono", monospace;
```

CSS 字体回退是**逐字形**生效的：HarmonyOS Sans SC 含拉丁字母和数字，且排在首位，只要有它就永远命中它，后面的 `ui-monospace / SF Mono / Consolas` **一个都不会被用到**。

推论：

- `.mono`（KPI 数字、表格数字、倒计时、host-meta）实际渲染的是 HarmonyOS Sans SC，**根本不等宽**。
- 真正让数字对齐的是 `font-variant-numeric: tabular-nums`（HarmonyOS Sans 支持 tnum），**不是字体栈**。
- 所以这个栈的后半段是误导性死代码，`.mono` 这个类名也不准确。

**改法（二选一）。**

- 若本意是"中文环境下数字字形统一 + tnum 对齐"（这条路是自洽的，也确实达到了效果）：**删掉后面那一串**，在 CSS 里注明"靠 tabular-nums 对齐，非等宽"，避免后人误改。
- 若真要等宽：把 `ui-monospace` 提到最前面，但要接受中文会掉到系统 fallback，数字与汉字字形不统一。

---

### P1-13 `renderKpiSpark` 早退不清空 → 月初残留旧曲线

```js
function renderKpiSpark(prefix, days) {
  const el = $("spark-" + prefix);
  if (!el || !days || days.length < 2) return;   // ← 早退
  el.innerHTML = "";                              // ← 清空在这一行
  …
}
```

`renderKpiSpark("month", monthDays(daily366, thisMonth))`：每月 1 号 `monthDays` 只返回 1 天 → `length < 2` → 提前 return → **上个月的完整 sparkline 原样留在 DOM 里**。

观感上更糟：1 号那天"本月"卡片显示的是一条画满的曲线，跟"本月才刚开始"直接矛盾。

同一个文件里 `renderKpiDelta` 的 null 分支是会清文本的（`deltaEl.textContent = ""`），两个函数不对称。

注：`today` 卡片用 `daily30.slice(-7)`，而 `TrendData::collect` 恒定返回 `window_days` 个 slot（缺失日补零），所以恒为 30 条，不受影响。

**改法。** 把清空提到守卫之前；单点时画一条平线或直接留空：

```js
el.innerHTML = "";
if (!days || days.length < 2) return;
```

---

### P1-14 `showTooltip` 用 `innerHTML` 拼数据

```js
tip.innerHTML = `<div class="tt-date">${d.date}</div>`
              + `<div class="tt-val">${fmt.format(d.tokens)} tokens</div>`
              + `<div class="tt-val">${fmtCost(d.cost)}</div>`;
```

**当前是安全的**：`d.date` 来自 Rust 侧 `chrono` 格式化，tokens/cost 是数字。

但风险在于方向：模型名和主机名的源头是**磁盘上的第三方客户端日志**（内容不完全可控）。一旦以后给 tooltip 加上模型名、或者给「客户端」tab 复用这个函数，就是现成的注入面。

而在 Tauri 里，XSS 的爆炸半径比网页大——注入的脚本能拿到 `window.__TAURI__.core.invoke`。当前 `capabilities/default.json` 只开了 `core:default` + 窗口 min/max/close，实际危害有限，但这是"显示 bug"和"能调原生 API"的区别。

**配套两点。**

1. 统一 `createElement` + `textContent`（`renderHosts` / `renderModels` 已经这么做了，`showTooltip` 是唯一例外）。
2. 补 CSP：`tauri.conf.json` 现在是 `csp: null`。加上：

```json
"csp": "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; script-src 'self'"
```

---

### P1-15 ResizeObserver 没有"尺寸真变了"守卫

```js
new ResizeObserver(() => {
  if (chartResizeRaf || !lastDashboard || activeTab !== "charts") return;
  chartResizeRaf = requestAnimationFrame(() => {
    chartResizeRaf = null;
    renderChart();      // ← 会清空并重建 box 内容
  });
}).observe(box);
```

`renderChart()` 第一步就是 `box.innerHTML = ""`，然后重新 append SVG——**这本身就是一次尺寸变更**，会再次触发 RO。回调里只靠 `chartResizeRaf` 做同帧合并，没有比对宽度是否真的变了。

**为什么现在没炸。** `.chart-canvas { min-height: 190px }` 把 box 高度钉死了：柱状/折线 SVG 高 190px，热力图约 71px + 图例，两者都 ≤ 190，所以清空再重建后 box 的实测高度**恒为 190**，RO 检测不到变化，不会回调。这属于**偶然安全**。

**什么时候会炸。** 去掉 `min-height`、或把图表高度提到 190px 以上（比如柱状图改 240px）、或在容器里加任何随内容变高的元素——"清空（塌到 min-height）→ 重建（撑高）"就会在相邻两帧之间抖动，进入每帧重绘的死循环。

**改法。** 缓存上一次的宽度，不变就不重绘：

```js
let lastChartW = 0;
new ResizeObserver((entries) => {
  const w = Math.round(entries[0].contentRect.width);
  if (w === lastChartW || !lastDashboard || activeTab !== "charts") return;
  lastChartW = w;
  /* …rAF 合并… */
}).observe(box);
// renderChart() 末尾同步：lastChartW = W;
```

---

## P2（打磨）

- **主题闪烁**：`applyTheme()` 要等 `app.js` 执行才跑，透明窗口首帧是暗色再跳浅色。`<head>` 里内联三行先写 `document.documentElement.dataset.theme`。
- **用户选过的主题色会永久覆盖浅色主题自带的蓝色，浅色主题的 `#0071e3` 从没生效过。** `initTheme()` 无条件调用 `applyAccent(localStorage.getItem(ACCENT_KEY) || DEFAULT_ACCENT)`，而 `applyAccent` 写的是 **body 上的行内样式**，行内样式压过任何样式表规则 —— 于是 `[data-theme="light"] { --accent: #0071e3 }` 永远被 `#5b9dff`（或用户上次选的色）盖掉。切换主题也不会重新推导，因为 `applyTheme()` 不调 `applyAccent()`。**已定（第三轮终审）：全局一个。** 理由：单一事实来源（原则 3）——accent 只有一个值、一份存储、一次亮度计算；浅色下偏淡的补点在 heat 浓度层（tokens.css:88-91 本来就单独调过），不必为此引入双份 accent；将来真要跟随主题，拆 `.dark/.light` 两个 key、`applyTheme()` 里调一次 `applyAccent()` 即可，局部改动。落地：`[data-theme="light"]` 里的 `--accent / --accent-strong / --accent-deep` 三行删掉（tokens.css:79-81），`:root` 的三个注释改为「applyAccent 运行前的首帧默认值」；`applyTheme()` 不需要调 `applyAccent()`。
- **缺 `color-scheme`**：`:root { color-scheme: dark }` / `[data-theme=light] { color-scheme: light }`，否则 UA 控件与滚动条在暗色主题下仍是亮色样式。
- **无障碍**：无 `:focus-visible` 样式（依赖 UA 默认 outline）、tab 无 `role="tab"` / `aria-selected`、图标按钮只有 `title` 没有 `aria-label`。
- **第三张 KPI 卡不对称**：「全部」没有 sparkline 也没有 delta，脚部只有成本，跟前两张视觉重量不一致。
- **成本格式**：`fmtCost` 固定 4 位小数 → 小额 `$0.0000`、大额 `$12345.6789`（11 字符塞进窄卡片）。按量级自适应（<0.01 用 6 位 / <1 用 4 位 / ≥1 用 2 位），并考虑币种可配。（**用户决定 2026-08-28：保留固定 4 位，自适应实验已回退**；币种可配仍待定。）
- **`Intl.NumberFormat("en-US")` 硬编码**：改 `undefined` 跟随系统 locale。
- **窗口状态不记忆**：缺 `tauri-plugin-window-state`，每次开都是 460×640。
- **配置在 UI 里不可见**：数据目录 / 镜像目录 / 定价文件路径全是环境变量驱动。多机部署排障时最需要的就是这三个路径——建议加「关于/诊断」面板，配合 P1-9 的结构化状态一起展示。
- **`legend.innerHTML +=`** 会重建已 append 的节点，脆弱，一次性构造即可。
- **缺导出与筛选**：模型表不能搜索/排序，日序列不能导出 CSV。
- **图表口径说明缺失**：Y 轴无单位、柱状图只标首尾日期、均值虚线无图例（数字只在标题里）。

---

## 待定的两个方向问题

1. **默认 tab 应该是「模型明细」吗？** KPI 已经给了今日/本月总量。一个消耗监测工具的首屏放趋势图（回答"我是不是用多了"）是否比放明细表（回答"钱花在哪个模型上"）更合理？
2. **460×640 是做"竖长挂件"还是可扩展窗口？** 直接决定模型表砍不砍列、图表给不给更高、主机 tab 要不要横向卡片布局。

---

## 通用原则

1. **数据诚实优先于视觉完整。** 不完整周期不做无口径对比；数字宁可变紧凑（1.24M）也不缩到看不清；状态用结构化字段。一个错误的红色 ↓ 比没有 ↓ 更糟。
2. **前端只做渲染，判定下沉 Rust。** delta 口径、状态级别、单位格式化都应在 DTO 里给结论。前端一旦开始"猜"后端字符串，就会随每次文案调整而腐化。
3. **单一事实来源。** 定位的偏移量只在 JS 算一遍、刷新的时刻只由一个调度器决定、对比度只由一次亮度计算决定——凡是"两处各算一半"的地方，迟早对不上（P0-2、P1-6、P1-10 都是同一个病）。
4. **状态要是互斥的枚举，不是可叠加的布尔量。** 绿色「镜像失败」就是反面教材：两个独立标志同时为真，结果由样式表的书写顺序决定——这不是设计，是巧合。凡是需要二选一的状态，就得让类型系统或数据结构保证它只能取一个值。

---

## 建议动手顺序

按「改动量小 + 收益大 + 有依赖顺序」排：

1. **三个一行改动**：tooltip（删 CSS 的 `transform`）、月初残留（把 `innerHTML=""` 提到守卫前）、图表重绘加宽度守卫。
2. **扫描调度器一次性改造**（并发概率修正后升为 P0）：加 in-flight 守卫、改递归 `setTimeout`、顺带把「扫描中…」的反馈做掉；记得一并处理手动扫描重置倒计时、以及隐藏时倒计时卡在「刷新中…」的假状态。
3. **状态结构化** —— 根治绿色「镜像失败」，顺带让镜像状态能独立成块。
4. **对比度** —— 默认蓝自己就不达标，改动小收益大；头像那两个无解的色单独处理。
5. **其余打磨**：KPI 大数字、热力图标签（记得同步命中测试）、模型表、字体栈注释、CSP、主题色定稿落地（全局一个：删浅色主题的三个 accent 变量，见 P2）。
6. **「按客户端」二选一**：补的话先加后端字段（且别带成本列），不补就从 DTO 删掉。
