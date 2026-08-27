# tokenmon GUI 重构计划

> 本文件是 2026-08-27 会话产出的实施计划，独立于根目录 `PLAN.md`（那是整体里程碑计划，本条对应当中 M7「桌面 GUI」的深化）。
> 所有源码行号以当前 main（`dcaeade`）为准。

## 0. 背景与目标

当前 `src/gui.rs` 用 egui 0.36 默认样式，观感偏「调试工具」；且 `src/main.rs` 没有 `windows_subsystem`，双击 exe 会先弹一个 cmd 窗口、关掉它就杀掉进程。

三个目标：

1. 双击启动不再弹命令行窗口，关 cmd 不再杀进程。
2. GUI 全面重排为「克制近单色 + 单一强调色」的仪表盘风格（采纳 HTML 原型 `tokenmon-ui-prototype.html` 的视觉语言），黑白主题可切换。
3. 新增「每日历史」持久化，画出真实的每日消耗趋势图。

## 1. 关键结论（动手前先读）

- **每日数据上游已具备**：tokscale 每次扫描返回 `graph.contributions`（`Vec<DailyContribution>`：date + tokens + cost + 模型/客户端明细），默认自 `all_time_since = 2024-01-01` 至今（约两年半）。当前 `scan.rs::bucket_contributions` 只把它聚成 `today/month/allTime` 三个桶、丢弃逐日粒度。所谓「加每日历史」= **持久化逐日序列 + 聚合 + 展示**，而不是从零造一套跨扫描累积系统。
- **别引 `egui_plot = "0.29"`**：项目用 eframe / egui **0.36**。`egui_plot 0.29` 配的是 egui 0.29 那一代，`Plot::show` 接收的 `Ui` 与 eframe 0.36 的不同（会把两份 egui 编进依赖树、类型对不上）。趋势图改用 egui `Painter` 手绘：零新依赖、贴合克制单色风格；以后要坐标轴/hover 再考虑引入匹配 0.36 的 egui_plot。
- **趋势粒度是「天」不是「小时」**：tokscale 只给到天，趋势图是「每日 tokens / 费用」的柱状或折线，不是日内曲线。

## 2. 工作流

### WS1 去掉命令行窗口（根因修复）

- `src/main.rs` 顶部加 `#![cfg_attr(windows, windows_subsystem = "windows")]`（`cfg_attr` 形式在非 Windows 被忽略）。
- `pause_for_user()`（`src/main.rs:128-133`）改为 Windows `MessageBoxW`：双击启动出错（配置加载失败 / GUI 启动失败 / 已有实例）弹系统消息框；从终端运行时仍走 `stderr`。
- `Cargo.toml` 的 `windows-sys`（`[target.'cfg(windows)'.dependencies]`，现 `Win32_Foundation / Win32_Security / Win32_System_Threading`）增 `Win32_UI_WindowsAndMessaging`。
- 从终端跑 `collect --once` / `tui` / `pricing` 行为完全不变（继承终端句柄；库单测在 `src/lib.rs`，不受本属性影响）。

### WS2 GUI 视觉重排（主改动在 `src/gui.rs`，数据管线不动）

采纳 HTML 原型的视觉语言：

- **顶部栏**：品牌 + 设备身份（等宽小字）+「深/浅色」切换 +「扫描」按钮（扫描中 spinner）。
- **统计带**：三列「今天 / 本月 / 全部」，发丝分隔（非浮卡），等宽大数字 + 费用（强调绿）；「今天」列用强调色细线标出。
- **工具栏**：扁平分段控件——视图（主机 / 按客户端 / 按模型）+ 周期（今天 / 本月 / 全部）。
- **表格**：可滚动（`ScrollArea::vertical`）、数字列右对齐（等宽字体）、表头 muted、去廉价条纹改细分割线 / 悬停高亮；**修掉「按客户端」恒声明 4 列只画 3 列、右侧多一空列的 bug**（`gui.rs:261-264`）；顺带把误导的 `with_cost` 改名 `show_cost`（或直接传 `View`）。
- **底部状态栏**：状态点（绿/红）+ 状态文字 + 倒计时。
- 统一配色变量、间距、字号层级；整套 `Visuals`/`Style` 随 dark/light 切换（默认深色）。

### WS3 每日历史 + 趋势图（schema v3，最小侵入）

- `src/record.rs`：`DeviceRecord`（`record.rs:18-28`）新增 `daily: BTreeMap<String, DayTotal>`（日期 → tokens + cost），`SCHEMA_VERSION` 2→3，`#[serde(default)]` 兼容旧文件（读入 daily 为空、下次扫描自动回填）。
- `src/scan.rs`：新增「按日收集」（把 `graph.contributions` 逐日收进 daily map）；现有 `bucket_contributions`（`scan.rs:85-116`）保留，只在其上加一层输出。
- `src/aggregate.rs`：跨设备把 daily 求和成「舰队每日序列」（参考 `aggregate_records`，`aggregate.rs:39-75`）。
- `src/store.rs`：`daily` 是 record 的一部分，序列化 / 镜像 / 变更签名自动生效，无需单独改。
- `src/gui.rs`：用 egui `Painter` 手绘「每日 tokens / 费用」柱状或折线（默认最近 30 天）。
- 持久化用**方案 A**：按日期键覆盖当次 tokscale 返回值（等于 `all_time` 的逐日展开，多日趋势立刻可用）；方案 B（落盘时与已有历史合并、旧日即使 tokscale 以后不再返回也永久保留）列为后续可选。

## 3. 逐文件改动清单

| 文件 | 改动 |
|---|---|
| `src/main.rs` | `windows_subsystem` 属性；`pause_for_user` → `MessageBoxW` |
| `Cargo.toml` | `windows-sys` 增 `Win32_UI_WindowsAndMessaging` |
| `src/record.rs` | `DeviceRecord.daily`、`DayTotal`、`SCHEMA_VERSION=3`、兼容默认 |
| `src/scan.rs` | 按日收集 daily map |
| `src/aggregate.rs` | 舰队 daily 合并 |
| `src/gui.rs` | 视觉重排（WS2）+ 趋势图（WS3）+ 黑白切换 |

## 4. 构建、测试与部署

- `cargo test`：现有单测保持通过；为 daily 收集 / 聚合 / 旧文件兼容补少量单测。
- `cargo build --release`：需 w64devkit 的 `dlltool` 在 PATH。
- 覆盖 `D:\tokenmon\tokenmon.exe`（覆盖前先核对现有 exe 确为 release 构建产物）。

## 5. 边界与取舍

- 趋势粒度 = 天（tokscale 只给到天）。
- 趋势图先做舰队级；按主机下钻（需主机选择交互）列为后续。
- 黑白主题默认深色；主题选择持久化（eframe storage，实现时确认 API，不可用则退化为每次启动默认深色）。
- 双击出错从「黑窗口文字」变为系统消息框。

## 6. 明确不做 / 后续

- 本轮不做：左侧导航栏、模型颜色标签、当前 QPS / 每分钟 token / 成本预测 / 预算剩余、数字滚动等动画、托盘常驻与通知。
- 后续候选：趋势图按主机下钻、方案 B 每日历史永久累积（本地合并）、若需坐标轴/悬停则引入匹配 egui 0.36 的 egui_plot、整体框架层面评估 Slint（备选路线）。