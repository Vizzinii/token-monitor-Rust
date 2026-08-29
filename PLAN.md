# tokenmon-rs 执行里程碑计划（交接版）

## 0. 背景与目标

用 Rust 重写 JS 项目 token-monitor 的核心链路：**读取本机 AI 工具的 token 用量 → 每主机写一份 JSON（本地 + 可选网盘镜像）→ 读共享目录聚合 → TUI 展示多主机各自用量与总和**。单二进制、无 Electron、无服务端、无 watch 守护。

- 参考项目（语义权威，只读）：`D:\工作即大五\8_GitHub网红项目\token-monitor-main`
- 新项目目录：`D:\BaiduSyncdisk\个人\5_personal-projects\3_token-monitor-Rust`
- 远程仓库：`Vizzinii/token-monitor-Rust`（GitHub）
- Rust 工具链装在 `D:\Rust`（若 `cargo` 不在 PATH，用 `D:\Rust\bin` 或设 `CARGO_HOME`/`RUSTUP_HOME`）

## 1. 技术决策（定稿）

| 决策 | 内容 |
|---|---|
| 数据来源 | tokscale-core 库（git 依赖锁 fork）：`tokscale-core = { git = "https://github.com/Javis603/tokscale", rev = "59712ada85640b7aaa00d7da92ed1a15367e961b" }`，不自己解析任何客户端格式。例外（2026-08-29 增补，均为注入 `graph.contributions` 的本地合并）：① Trae 本地快照（`src/trae_local.rs`）；② Continue 本地活读（`src/continue_local.rs`，`~/.continue/dev_data` 的 sqlite+JSONL 双源去重）——tokscale fork 归属不明，为加 source 走 fork push + rev bump 链路不划算 |
| 采集方式 | `generate_local_graph_report(ReportOptions)` 一次全量扫描返回按本地日历日的贡献（`contributions: Vec<DailyContribution>`），按 `date` 字符串分桶出 today/month/allTime 三窗口——无子进程、无 anchor/delta |
| 分组粒度 | `GroupBy::ClientModel`；客户端默认 `ClientId::ALL`（可用 `--clients` 过滤） |
| 依赖 | serde(+derive)、serde_json、chrono、ratatui、crossterm、**tokio(rt-multi-thread+macros)**（graph API 是 async fn） |

**wire schema（schemaVersion=2，camelCase；v2 新增每 period 的 `modelCosts`，读取端 `#[serde(default)]` 兼容 v1 文件）**：

```json
{
  "schemaVersion": 2,
  "deviceId": "desktop-a-3f8a2c",
  "hostname": "DESKTOP-A",
  "platform": "win32-x64",
  "updatedAt": "2026-08-25T09:00:00.000Z",
  "periodWindows": {
    "today": { "key": "2026-08-25", "endsAt": "2026-08-26T00:00:00.000Z" },
    "month": { "key": "2026-08",   "endsAt": "2026-09-01T00:00:00.000Z" }
  },
  "today":   { "totalTokens": 0, "costUsd": 0, "input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "clients": {}, "models": {}, "modelCosts": {} },
  "month":   { "...": 0 },
  "allTime": { "...": 0 }
}
```

- `periodWindows`：today.endsAt=下一**本地**午夜（转 UTC ISO），month.endsAt=下月初；
- 聚合时 today/month 过各自 endsAt 不计入，allTime 永不失效；clients/models 按 key 加和；
- allTime 纪元 = `TOKENMON_ALL_TIME_SINCE`（默认 `2024-01-01`）；
- 运行节奏：TUI 每 60s 扫描并写本地；网盘镜像仅当有实质变化或距上次 ≥5 分钟（`TOKENMON_NETDISK_DIR` 未设则不镜像）；
- deviceId = 规范化主机名（小写、非 `[a-z0-9_-]` 折叠为 `-`）+ 机器指纹后缀 6 位。

## 2. 硬性规则（评审修正，任何里程碑不得违背）

1. **token 总数只取 core 的权威 total 字段**（如 `DailyTotals.tokens`）。禁止自行把 TokenBreakdown 的 input/output/cache_read/cache_write/reasoning 加总当总数——普通客户端 reasoning 是 output 子集，自加必双算。
2. **所有 serde 结构体 `#[serde(rename_all = "camelCase")]`**，否则字段名错位会静默丢数据；配 golden-file 序列化测试锁死 wire schema。
3. **文件名白名单** `^[a-z0-9._-]+\.json$` 才解析；不做冲突后缀黑名单。同 deviceId 取 updatedAt 最新去重。
4. **原子写 tmp→rename 失败重试 3×100ms**（网盘客户端可能短暂锁文件）；先本地后镜像，镜像失败只记日志不影响本地成功。
5. **每次采集进函数取一次 `now` 贯穿分桶与 periodWindows**（防跨午夜错配）。
6. **机器指纹**：shell `reg query` 读 HKLM MachineGuid 取哈希前 6 位，失败回退首启生成并持久化的随机 6 位；算法一旦发布不再改（改了会分裂出第二个设备文件）。
7. tokscale-core 的 API 行号引用（lib.rs:4017 等）来自先前会话的源码核对，**以编译期实际签名为最终裁决**；若有出入按实际调整，第 1 条语义规则不变。

## 3. 里程碑

### M0 环境
- 任务：确认 `cargo --version` 可用（处理 PATH/CARGO_HOME）；`git init` 新项目目录。
- 验收：cargo 可用，空仓库建好。

### M1 采集闭环（无 TUI）
- 任务：Cargo.toml + `record.rs`（模型+纯函数）/ `scan.rs`（调 core→分桶→DeviceRecord）/ `store.rs`（本地原子写+读端白名单去重）/ `config.rs`（env+参数）/ `main.rs`（`collect --once`）；golden-file 序列化测试。
- 验收：`cargo build` 通过；`tokenmon collect --once` 在 `%APPDATA%\tokenmon\devices\` 产出合法 camelCase JSON；**对账**：同时刻跑 `tokscale --json --today/--month/--since 2024-01-01` 与本工具比三窗口 totalTokens/costUsd（允许秒级漂移误差），数字必须对上。

### M2 TUI 单机
- 任务：`tui.rs` 最小界面（汇总头 + 本机 today/month/allTime 表 + q/r 键），60s tick 内嵌采集循环（复用 collect 路径）。
- 验收：TUI 显示值与 `collect --once` 的 JSON 一致。

### M3 多机聚合
- 任务：`aggregate.rs` 完整实现 + 单测（过期排除、key 加和、双 key 去重、白名单过滤）；TUI 升级为多主机表（每行 hostname/tokens/cost/新鲜度，过期主机置灰）+ Tab 切换按工具/按模型视图。
- 验收：手工造两个假设备文件（其一故意过期），合计与手算一致、过期者被排除且置灰。

### M4 网盘镜像
- 任务：`TOKENMON_NETDISK_DIR` 双写 + 节流（实质变化或 ≥5min）+ rename 重试；README 说明 cursor/antigravity 需手动 `tokscale ... sync` 否则显示 0 属预期。
- 验收：设环境变量后镜像目录出现同名 JSON 且内容一致；未设时不产生任何额外写入。

### M5 真机联调与打磨
- 任务：两台机器同一网盘路径实测；柱状图/排序/错误提示打磨；LICENSE(MIT)+README。
- 验收：A 机写入后 B 机 TUI 数分钟内出现 A 行并计入合计；断网侧正确显示"X 分钟前"。

### M6 自定义模型价格
- 任务：`pricing.rs`（`model-pricing.json` 合并进 tokscale `custom-pricing.json`，managed 快照支撑"删了恢复拉取价"）；每次 collect 前同步；`Period.modelCosts`（schema v2）；by-model 视图 cost 列；`tokenmon pricing` 只读命令。
- 验收：配置某模型价格后 `collect --once` 的 costUsd 按新价变化；删除条目后恢复拉取价；`cargo test` 全绿。注意 `TOKSCALE_CONFIG_DIR` 会影响 tokscale 定价文件路径（pricing.rs 已尊重）。

### M7 桌面 GUI（egui）
- 任务：`gui.rs`（eframe 0.36：后台扫描线程 + hosts/clients/models 三视图 + 三窗口切换 + 立即扫描/状态行，扫描不冻结窗口）；`format.rs` 共享格式化（tui/gui 复用）；无参数入口改为 GUI，`tui`/`collect`/`pricing` 保留；中文字体从系统加载（msyh 等）。
- 验收：窗口显示真实 fleet 数据；60s 周期扫描自动刷新；`tokenmon tui`、`collect --once`、`pricing` 仍正常工作。
- 后续可做（本期不做）：GUI 内编辑价格、设置页、托盘常驻与通知。

## 4. 提交与推送

Conventional commits（`feat(scope): …`，≤72 字符，无 AI 署名 trailer）。M0 即首次提交；此后每里程碑至少一提交；**M1 对账通过后推送首个 main**（LICENSE+README+骨架），之后每里程碑推一次；凭证不可用则完成本地提交并报告。

## 5. 语义移植对照表（JS 权威源码位置）

| 语义 | JS 位置 | 移植为 |
|---|---|---|
| periodWindows 计算 | `src/shared/collector.js:763` | `record::compute_period_windows` |
| 过期判定 | `src/shared/usage.js:1274` | `record::is_period_expired` |
| 按 key 加和 | `src/shared/usage.js:1214` | `record::add_period_into` |
| 主机名规范化 | `src/shared/config.js:73` | `record::device_id_from_hostname` |
| token 计数规则（reasoning 例外说明） | `src/shared/usage.js:12-14, 86-100` | 不自己实现——取 core 权威 total |

## 6. v1 明确不做

sessions/projects/趋势视图、限额 provider、订阅列表、watch 体系（轮询替代）、hub/SSE/认证、WSL 扫描、Electron/托盘、cursor/antigravity 自同步、i18n、自动更新、非 Windows 打包（代码保持跨平台）。

---

## 附：执行提醒

- M1 的对账环节是整个计划里唯一能抓住语义偏差的手段，别跳过；
- 硬性规则第 7 条意味着遇到 API 签名出入时以编译器为准自行调整，不需要回来重新确认。
