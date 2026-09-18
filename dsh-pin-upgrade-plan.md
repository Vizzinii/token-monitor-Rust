# dsh 探测修复 —— 修改方案（待审核，未执行）

目标：修复 VIZZINIX16 上 `dsh`（DeepSeek Harness）用量完全探测不到。
根因见 [dsh-detection-rootcause.md](dsh-detection-rootcause.md)：dsh 升到格式代际 v3 后日志文件名变为 `session.v3.jsonl.zstd`，pin 版扫描器精确匹配 0 命中。

**本文件是方案，不是执行记录。仓库源码零改动。**

---

## 一、改动清单（P0 = 不改就跑不起来）

### P0-1 升 pin（`Cargo.toml:8`）

```diff
-tokscale-core = { git = "https://github.com/Javis603/tokscale", rev = "59712ada85640b7aaa00d7da92ed1a15367e961b" }
+tokscale-core = { git = "https://github.com/Javis603/tokscale", rev = "09cf5471e48064c04be5f81e2b766538caf55e04" }
```

选点理由：`09cf5471` 是上游**已发布 release** `token-monitor-09cf5471`（2026-09-15），不是随机主干提交。它包含全部 5 个 dsh 修复：

| 提交 | 修什么 |
|---|---|
| `11d24ec58a` | 读带版本段的 `session.v<N>.jsonl` 转写（**本次主因**，仅改 scanner.rs +42/-5） |
| `1425488c1b` | 计入 streamed `assistant/attempt` 用量 |
| `8a93308b70` | 尊重 v3 的 `session/end-seed` 继承边界（防 fork 双算） |
| `030d667039` | summary 按 compaction id 归并 |
| `eac9d7da90` | 归属到 provider 实际服务的模型（`responseModel`） |

代价：pin → main 共 174 commits、228 个文件。**不存在更小的有效点** —— 最近的 dsh 修复点 `11d24ec58a` 也是 158 commits / 226 文件，只省 16 个提交，却会立刻落后。

### P0-2 补 3 处测试字面量（升 pin 后唯一会编译失败的地方）

上游把 `GraphResult` 第 6 个字段改名、并新增第 7 个字段：

```
- pub unpriced_submission_exclusions: Vec<...>
+ pub unpriced_submission_usage: Vec<UnpricedSubmissionUsage>
+ pub incomplete_cost_dates: BTreeSet<String>
```

`GraphResult` **没有 derive Default**，字段必须列全，所以三处字面量都会编译失败：

| 位置 | 上下文 |
|---|---|
| `src/scan.rs:398` | `device_id_composes_hostname_and_fingerprint` 测试 |
| `src/trae_local.rs:202` | `graph_with()` 测试辅助函数 |
| `src/continue_local.rs:384` | `graph()` 测试辅助函数 |

三处改动完全相同的同一行替换：

```diff
             time_metrics: None,
-            unpriced_submission_exclusions: vec![],
+            unpriced_submission_usage: vec![],
+            incomplete_cost_dates: Default::default(),
         };
```

用 `Default::default()` 是为了不给测试模块新增 `BTreeSet` import。**三处都在 `#[cfg(test)]` 内，生产代码零改动。**

### P0-3 更新 `Cargo.lock`

构建后 lock 里 `tokscale-core` 会从 `4.13.0` 变为 `4.17.0`、rev 更新，并新增 `rustls` / `ring` 等条目。**必须一起提交**，否则别人构建时 lock 与 manifest 不一致会触发重新解析。

---

## 二、明确不需要改的（已逐项核对，避免误改）

| 项 | 核对结果 |
|---|---|
| `ReportOptions` 9 个字段名 + 类型 | 与上游**完全一致** → `scan.rs:30-40` 不用动 |
| `generate_local_graph_report` 签名 | 一致，仍返回 `Result<GraphResult, String>` |
| `GraphMeta` / `DataSummary` / `DailyContribution` / `DailyTotals` / `ClientContribution` / `TokenBreakdown` | 字段名与顺序**全部一致** |
| `GroupBy::ClientModel` | 仍在，枚举无 Default |
| `WorktreeRollup::default()` | 仍在 |
| `pricing/custom.rs`、`paths.rs` | 与 pin 版**逐字节一致** → `pricing.rs` 的自定义定价合并逻辑不受影响（`custom-pricing.json` schema、`TOKSCALE_CONFIG_DIR` 解析都没变） |
| `rusqlite` | 上游仍是 `0.32` → `Cargo.toml:18` 那句 `links="sqlite3"` 对齐注释依然成立，**不会冲突** |
| `zstd` | 上游仍是 `0.13` |
| `tests/golden.rs` | 不依赖 tokscale，不受影响 |
| `src/scan.rs:380` 的 `version: "4.13.0"` | 只是测试输入字面量，不参与断言，可不动 |

---

## 三、风险

**R1（中）reqwest TLS 后端被上游换了。** workspace 默认从 `native-tls-vendored` 改为 `rustls-tls-native-roots`，同时给 tokscale-core 加了 `features = ["native-tls"]`（非 android target）。
后果：依赖图新增 `rustls` + `ring`。**`ring` 需要 C 编译器**（`D:\Rust\mingw64\bin` 有 gcc，理论上够）。
缓解：若 `ring` 在 `windows-gnu` 上编译失败，装 clang 或退回候选方案 C。

**R2（中）174 commits 带入大量非 dsh 数据源变化（228 文件）。** 其他客户端的数字可能变动（新增解析或修正口径）。这属于"顺带的正确性提升"，但**新旧记录的数字不完全可比**，多机对比时要知道这一点。

**R3（低）构建时间。** 新增依赖 + 现有 `lto + codegen-units=1` 配置，首构预计十几分钟起，属预期。

**R4（低）工具链调用方式。** 直接跑 `D:\Rust\cargo\bin\cargo.exe` 会报 `rustup could not choose a version of rustc`（实测）。可用路径是 toolchain 内那份：

```
D:\Rust\rustup\toolchains\stable-x86_64-pc-windows-gnu\bin\cargo.exe   (rustc 1.98.0)
```
或者设 `RUSTUP_TOOLCHAIN=stable-x86_64-pc-windows-gnu` 再用 rustup 代理。

---

## 四、验证步骤（每步都有明确通过/不通过判定）

| # | 步骤 | 通过标准 |
|---|---|---|
| 1 | `cargo test`（先快速验编译） | 全绿；P0-2 三处补齐后无 `missing field` 报错 |
| 2 | `cargo build --release` | 成功；R1 未触发 |
| 3 | **旧名回归**：伪造 `DSH_HOME` 放 `session.jsonl.zstd`（本机 `~/.dsh` 那份 v0 文件） | allTime 仍为 **12607**（v0 未被破坏） |
| 4 | **新名修复（核心断言）**：同一份字节改名 `session.v3.jsonl.zstd` | allTime **从 0 变为 12607** |
| 5 | **新行结构**：`assistant/attempt` + usage 只在 `data.stream` 的样本 | 贡献 **从 0 变为 >0** |
| 6 | 真机：X16 跑新版 | `vizzinix16-45ced2.json` 的 clients 里出现 `dsh` |
| 7 | 全量对账（沿用 PLAN.md M1 手法） | `collect --once` 与 `tokscale --json --today/--month/--since 2024-01-01` 三窗口一致 |

步骤 3/4/5 的复现命令（已验证可用）：

```powershell
D:\token-monitor\tokenmon.exe collect --once --clients dsh
```
配合伪造 `DSH_HOME` + `TOKENMON_DATA_DIR` 指向临时目录。
注意：`D:\token-monitor\release\tokenmon.exe` 是 Tauri 版，**不接子命令**；带 CLI 的是 egui 版 `D:\token-monitor\tokenmon.exe`。

---

## 五、候选方案对比（推荐 A）

| 方案 | 内容 | 评价 |
|---|---|---|
| **A（推荐）** | 升 pin 到 `09cf5471` + 补 3 处测试字段 | 一次性拿全 5 个 dsh 修复；上游已发布 release，可验证；改动共 2 文件 + lock |
| B | 只照抄 42 行 scanner 闸门 | **否决**。实测：v3 的 `assistant/attempt` / stream 内 usage 贡献仍为 0 → 从"看不见"变成"少算" |
| C | fork + 把 `dsh.rs`(1023 行) 与 `scanner.rs`(42 行) 置换成 main 版，其余维持 pin | 中间态，非 dsh 客户端零影响；但要维护 fork，且 dsh.rs 依赖的 `sessions/utils` 辅助函数若在这 174 commits 中变动会编译失败 |
| D | vendor + `[patch]` 手抄 | 同 C 的工作量 + 每次升级重放补丁；仓库会多出 3~4 MB（百度同步盘） |

---

## 六、执行后需要更新的文档

- `PLAN.md` §1 技术决策表里的 rev 字符串（保持文档与代码一致）
- 本仓库 `README.md` 的 "Semantics notes / M1 reconciliation" 段落如涉及版本可一并核对
