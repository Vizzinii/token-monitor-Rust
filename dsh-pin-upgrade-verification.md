# DSH pin 升级：执行与验证报告

**日期**：2026-09-18
**分支**：`pin-09cf5471`（从 `tauri-ui` @ `3d0a51a` 切出）
**结论**：改动完成，七层验证全部通过，release 产物已部署。dsh 探测在 v0/v3 两代格式上均正常。

---

## 1. 改动清单（共 4 个文件 + lock）

| 文件 | 改动 |
|---|---|
| `Cargo.toml:8` | rev `59712ada…` → `09cf5471e48064c04be5f81e2b766538caf55e04` |
| `src/scan.rs:398` | `unpriced_submission_exclusions: vec![]` → `unpriced_submission_usage: vec![]` + `incomplete_cost_dates: Default::default()` |
| `src/trae_local.rs:204` | 同上 |
| `src/continue_local.rs:382` | 同上 |
| `Cargo.lock` | 重新生成（+216 / −9；新增 `native-tls`/`schannel`/`hyper-tls`/`tokio-native-tls` 等） |

代码逻辑**零改动**——只动了 pin 和三处测试字面量。

### 为什么必须改这三处

上游把 `GraphResult` 的
`unpriced_submission_exclusions: Vec<String>`
换成了
`unpriced_submission_usage: Vec<UnpricedSubmissionUsage>`，并新增
`incomplete_cost_dates: BTreeSet<String>`。
该结构体只 derive `Debug, Clone, Serialize`，**没有 `Default`**，所以不能偷懒用 `..Default::default()`，必须显式补两个字段。

### API 面核对（pin vs 上游 main）

| 项 | 结果 |
|---|---|
| `ReportOptions` 9 个字段（名称+类型） | 完全一致 |
| `generate_local_graph_report` 签名 | 一致 |
| `GraphMeta` / `DataSummary` / `DailyContribution` / `DailyTotals` / `ClientContribution` / `TokenBreakdown` | 字段名与顺序全部一致 |
| `GroupBy::ClientModel`、`WorktreeRollup::default()` | 仍存在 |
| `GraphResult` | **唯一断裂点**（见上） |
| `pricing/custom.rs`、`paths.rs` | 与 pin 字节级相同 |
| `rusqlite` / `zstd` 版本 | 仍为 0.32 / 0.13 |

---

## 2. 验证证据（七层）

### L1 源码等价性 —— 密码学校验

沙箱与直连都无法完成 git 协议拉取（见 §3），因此改为**用 codeload 源码包离线重建 git 对象**，再用上游公布的对象哈希自校验：

| 对象层 | 结果 |
|---|---|
| blob | **761 / 761** 哈希一致 |
| tree | **177 / 177** 哈希一致（根 tree = `53a74ced76438391dcd7376c24486e544975175a` 精确命中） |
| commit | 重建后 = **`09cf5471e48064c04be5f81e2b766538caf55e04`** 精确命中 |

哈希一致 ⇒ 内容与上游字节等价。这比一次普通 fetch 更强：SHA-1 全链自证。

### L2 单元测试

```
cargo test   →  98 passed; 0 failed; 0 ignored
tests/golden.rs →  4 passed; 0 failed
```

### L3 受控实验（4 份素材，内容逐字节相同，仅文件名不同）

素材行取自上游 dsh.rs 内嵌测试（`session-retry` 用例）：一条 `assistant/attempt`（末次 usage = 10+2）＋ 一条 `assistant/message`（20+5）。新解析器应得 **37 tokens / 2 messages**。

| # | 文件名 | 改动前 | 改动后 |
|---|---|---|---|
| a | `session.jsonl` | 25 / 1 | **37 / 1** |
| b | `session.v3.jsonl` | **0 / 0** | **37 / 1** |
| c | `session.jsonl.zstd` | 25 / 1 | **37 / 1** |
| d | `session.v3.jsonl.zstd` | **0 / 0** | **37 / 1** |

两个独立缺陷被干净分离：

- **b / d**（0→37）：文件名闸门。旧版精确等值匹配 `session.jsonl[.zstd]`，对 `.v3.` 命名 0 命中。
- **a / c**（25→37）：行结构缺口。同样的 v3 数据，旧版只认 `assistant/message`，**整体丢掉 `assistant/attempt` 的 12**。

> 这直接证明：只补扫描器文件名匹配（此前评估的"候选 B"）是不够的，会从"不可见"变成"少算"。

### L4 上游 fixture 精确对账

上游在本次 rev 里带了 `dsh-served-model` 与 `dsh-seq-key` 两个 fixture 及其 `expected.json`。

| fixture | 期望值 | 实测 | 结果 |
|---|---|---|---|
| `dsh-served-model` | 621+65+6210+15 = 6911 | **6911** | ✅ |
| `dsh-seq-key` | 1177+132+11770+23 = 13102 | **13102** | ✅ |

模型归属同样精确命中：

| 归属 | `expected.json` 记录 | 实测 |
|---|---|---|
| 旧版 | `predecessors.3` = `{fixture-alias-model: 1147, fixture-model: 5764}` | **完全一致** |
| 新版 | `current` = `{fixture-model: 3415, fixture-served-model: 3496}` | **完全一致** |

即：旧二进制复现了上游文档化的「上一代行为」，新二进制复现了「当前行为」。

**`dsh-seq-key` 上 683 → 13102**：该 fixture 含 5 行 `compaction/summary`，旧版整体丢弃 → 真实 v3 数据下旧版少算约 **95%**。

### L5 `session/end-seed`（fork 边界）端到端

自建 seeded 子会话（父文件不可用）：父前缀 2000 tokens ＋ `{"type":"session/end-seed","data":{"inherited":true}}` ＋ 子调用 15 tokens。

| | 结果 |
|---|---|
| 旧版 | 0（文件名闸门） |
| 新版 | **15 / 1** ✅ 与上游单元测试断言 `tokens.total() == 15` 一致 |

父会话继承前缀被正确跳过，未重复计入。

### L6 真实数据回归（本机 v0 命名）

本机 `~/.dsh` 仍是 v0（`session.jsonl.zstd`）：

| | allTime |
|---|---|
| 改动前 | 12607 |
| 改动后 | 12607 |

**零退化**。老格式解析路径未受影响。

### L7 构建与部署

```
cargo build --release --workspace   →  exit 0  (4m22s)
```

| 产物 | 大小 | 已部署到 |
|---|---|---|
| `target/release/tokenmon.exe`（egui） | 21.58 MB | `D:\token-monitor\tokenmon.exe` |
| `target/release/tokenmon-tauri.exe` | 44.58 MB | `D:\token-monitor\release\tokenmon.exe` |

`cmp` 校验字节一致；已部署的 exe 重跑受控实验，结果不变。

**R1（TLS 依赖漂移）已兑现但无害**：上游给 `tokscale-core` 加了 per-target `reqwest` + `native-tls`。实测 `rustls` 与 `native-tls`/`schannel` 同时编译，构建与运行均正常。

唯一告警是既有的链接器提示 `.rsrc merge failure: multiple non-default manifests`，良性，与本次改动无关。

---

## 3. 离线构建是怎么做到的（重要）

沙箱代理对 GitHub 是**选择性放行**：

| 通路 | 结果 |
|---|---|
| `github.com/…/info/refs?service=git-upload-pack` | 间歇性 200，多数 502 |
| git smart 协议（`git fetch` / `cargo` / libgit2） | **10/10 全部 502** |
| `codeload.github.com` / `api.github.com` | **稳定可用**（20.7 MB 源码包下载成功） |
| 沙箱外直连 github.com:443 | 不通（本机无直连路由） |

git 需要多轮往返 + 大 packfile，在间歇性通路上必败。于是改走：

1. 从 `codeload.github.com` 取回 `09cf5471` 的完整源码包；
2. 从 `api.github.com` 取回该 commit 的元数据与**逐条 mode 清单**（938 条目）；
3. 本地按 git 对象格式重建 **761 个 blob + 177 个 tree + 1 个 commit**；
4. 逐层比对哈希自校验（全中）；
5. 把对象灌进 cargo 的 git db，并写 `refs/commit/<sha>`。

此后 `cargo` 的 `GitReference::resolve` 能在本地 db 里解析到该 rev，**不再触发网络**，checkout 与 `Cargo.lock` 生成正常完成。

一个关键细节：git tree 对象里目录 mode 写作 `40000`（五位），而 GitHub API 给的是 `040000`（六位补零）——不转换会导致 106/177 tree 命中、其余全错。

---

## 4. 回退方式

三层，全部低成本：

| 层 | 回退动作 |
|---|---|
| 代码 | `git checkout tauri-ui`（改动全部在 `pin-09cf5471` 分支，未提交到主线；或 `git revert`） |
| 依赖缓存 | 旧 rev 的 checkout 仍在 `D:\Rust\cargo\git\checkouts\tokscale-e39fe019c34a187c\59712ad\`，未删 |
| 二进制 | `D:\token-monitor\backup-20260918\`（egui 19.4 MB / Tauri 43.0 MB / 两版 Cargo.toml+lock） |

---

## 5. 未覆盖面（据实说明）

- **X16 真实 v3 会话文件未直接回归**。X16 的 `~/.dsh` 在另一台机器上，本报告用的是①上游内嵌测试行②上游官方 fixture——两者都出自上游，但毕竟不是 X16 的原始字节。**建议**：X16 换上新 exe 后，用 `tokenmon collect --once --clients dsh` 对一次数，看 dsh 通道是否从「无」变「有」。
- **GUI 未做运行时冒烟**。egui/Tauri 均只验证了 `collect` CLI 通道与构建产物，窗口渲染未启。
- 上游 5 处 dsh 修复中，`1425488c1b`（streamed attempts）与 `030d667039`（summaries）已由 L3/L4 覆盖；`8a93308b70`（v3 seed 边界）由 L5 覆盖；`eac9d7da90`（served model）由 L4 覆盖；`11d24ec58a`（文件名）由 L3 覆盖。**全覆盖。**

---

## 6. 验证过程产生的副作用（已清理）

本次验证在沙箱内多次跑 `collect`，副作用是留下一条**幽灵主机记录**，已清理：

- **成因**：沙箱拦 `reg.exe` → `read_machine_guid()` 失败 → 走兜底分支 `persisted_random_fingerprint()`，把随机 6-hex 写进 `%APPDATA%\tokenmon\fingerprint`（值为 `783eeb`，13:35 落盘）；同时主机名解析失败取 `unknown`。于是设备 id 变成 `unknown-783eeb`，`collect` 在 `%APPDATA%\tokenmon\devices\` 写下 `unknown-783eeb.json`（1300 B，`updatedAt` 14:40，`allTime` 是我的 37 tokens 实验值）→ GUI「主机明细」多出一台 unknown。
- **这是本机数据污染，不是代码缺陷。** 真实记录 `desktop-216tkhr-b8f119.json` 走的是 MachineGuid 哈希路径，未被影响。
- **清理**：备份至 `D:\token-monitor\backup-20260918\pollution\`，把 `unknown-783eeb.json` 移出 `devices/`。
- **已确认未扩散**：百度同步盘镜像 `D:\BaiduSyncdisk\个人\9_tokenmon-devices\` **从未被写入该文件**，所以没有同步给 X16 或其它机器；仓库、`D:\token-monitor`、`AppData\Local\com.vizzini.tokenmon` 均无残留。
- `fingerprint` 文件**保留**：它只是 `reg query` 失败时的兜底缓存，正常路径不读它；留着还能避免将来兜底时重新生成一个**不同**的随机 id（那会再冒一台幽灵主机）。

> 教训：**在沙箱里跑过 `collect` 之后，务必检查并清理 `%APPDATA%\tokenmon\devices\unknown-*.json`。**

---

## 7. 后续可选动作

1. 把 `pin-09cf5471` 合回 `tauri-ui`（`git merge --ff-only pin-09cf5471`）。
2. 推送到远端——**必须在您自己的终端里执行**（沙箱代理拦 git push）。
3. 在 X16 上替换 exe 后做真实数据对账。
4. 若要长期摆脱对 GitHub 的依赖，可考虑把 tokscale 源码 vendor 进仓库改用 path 依赖；但 `tokscale-core` 用了大量 `workspace = true` 继承，需连根 manifest 一起搬，属一次fork，建议缓议。
