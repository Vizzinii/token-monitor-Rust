# dsh（DeepSeek Harness）探测不到用量 —— 根因定位

排查日期：2026-09-18 · 现场机器：VIZZINIX16（记录文件 `vizzinix16-45ced2.json`）

## 一句话结论

**不是采集链路坏了，是 dsh 的会话日志文件名随格式代际升级改了（`session.jsonl.zstd` → `session.v3.jsonl.zstd`），而 tokenmon 钉住的 tokscale-core 版本只做精确等值匹配，0 命中，于是 dsh 通道整体消失。**

并且：**只放开文件名还不够** —— 当前格式的行结构也变了，需要一并升级解析器，所以正解是升级 pin，不是打单个补丁。

## 实地证据

| 证据 | 内容 |
|---|---|
| X16 设备记录 | `vizzinix16-45ced2.json`：today/month/allTime 的 `clients` 里**没有 `dsh`**（allTime 只有 `continue`、`workbuddy`），即 dsh 不是"少算"而是"完全没进通道" |
| X16 磁盘现场 | `%USERPROFILE%\.dsh\sessions\...\<session-id>\session.v3.jsonl.zstd`（带 v3 版本段） |
| 对照机器 | DESKTOP-216TKHR 的 `~/.dsh/sessions/.../session.jsonl.zstd`（v0 旧名）→ 正常识别 12607 tokens |
| 钉住的依赖 | `tokscale-core` rev `59712ada`（2026-08-14，`feat(clients): add DeepSeek Harness support #1126`）= **DSH 支持的第一版** |

### 受控实验（同一份字节，只改文件名）

用已发布的 egui 版 `tokenmon collect --once --clients dsh` 跑伪造的 `DSH_HOME`：

| 文件名 | allTime tokens | clients |
|---|---|---|
| `session.jsonl.zstd` | 12607 | 1（识别） |
| `session.v3.jsonl.zstd` | **0** | **0（不识别）** |

→ 文件名就是唯一开关，与文件内容无关。

### 第二处断点（即便放开文件名也读不对）

同一手法，文件名用可被认的 `session.jsonl`（明文，解析器按 zstd 魔数嗅探），喂当前格式的行：

| 行类型 | 钉住版解析器贡献 |
|---|---|
| `assistant/attempt` + usage 只在 `data.stream` 里 | **0** |
| 同文件内一条旧形 `assistant/message`（带 `data.usage`） | 150 |

→ 文件被读到了（非空证明），但新事件类型与 stream 内 usage 被整条丢弃。

## 上游侧事实（dsh 为什么变）

- master `packages/core/session/src/types.ts`：`SESSION_FORMAT_VERSION = 3`；本地 checkout（0.1.0-rc.5，8/13）是 `0`。
- master `docs/session-format-status.md`：`latestReleasedVersion: 3`，evidence tag `dsh-v0.1.5-alpha.1`。
- master `packages/session/session-format/src/filename.ts`：v0 = `session.jsonl`；vN = `session.vN.jsonl`；压缩后缀 `.zstd` 或无。
- 会话根目录**没变**（仍 `<DSH_HOME>/sessions/<encoded-cwd>/<session-id>/`）；**也没换成 sqlite 后端**（master 里 `session-persistence-sqlite` 已移除，sqlite 只剩 session-query 用途）。

## 上游侧事实（tokscale 已修）

`Javis603/tokscale` main = `09cf5471e48064c04be5f81e2b766538caf55e04`，当前 pin 落后 **174 commits**。关键 dsh 提交（均已在 main）：

| 提交 | 日期 | 修什么 |
|---|---|---|
| `11d24ec58a` | 09-14 | **读带版本段的 `session.v<N>.jsonl` 转写**（本问题的主因） |
| `1425488c1b` | 09-11 | 计入 streamed `assistant/attempt` 用量 |
| `8a93308b70` | 09-11 | 尊重 v3 的 `session/end-seed` 继承边界（防 fork 双算） |
| `030d667039` | 08-30 | summary 按 compaction id 归并 |
| `eac9d7da90` | 08-28 | 归属到 provider 实际服务的模型（`responseModel`） |

上游 scanner 的新判定（对照当前 pin 的等值匹配）：

```rust
let base = file_name.strip_suffix(".zstd").unwrap_or(file_name);
base == "session.jsonl"
    || base.strip_prefix("session.v")
        .and_then(|rest| rest.strip_suffix(".jsonl"))
        .map(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or(false)
```

## 排除项

- 不是客户端白名单：`src/config.rs` 的 `clients` 只来自 CLI 参数，无环境变量覆盖；X16 是 GUI/无参运行 → 全客户端。
- 不是 DSH_HOME 解析问题：同机 `continue`/`workbuddy` 都能采到，且 dsh 过去采得到。
- 不是根目录搬家、不是 sqlite 后端（见上）。

## 建议修法

**升 pin**：`Cargo.toml` 里 `tokscale-core` 换到 main HEAD `09cf5471e48064c04be5f81e2b766538caf55e04`（或 >= `11d24ec58a` 且含后续 dsh 提交的任一点）。只抄 42 行 scanner 补丁**不可行**——那样会从"完全看不见"变成"看得见但少算"（`assistant/attempt`、`compaction/summary`、stream 内 usage 全丢）。

升 pin 的连带成本：带入 8/14→9/14 一整月的上游提交与新数据源；`crates/tokscale-core/src/sessions/` 53 个文件约 2.4 MB（若走 vendor 路线会进百度同步盘）。

## X16 上的一条验证命令

```powershell
dir /s /b %USERPROFILE%\.dsh\sessions\*.jsonl*
```

出现 `session.v3.jsonl.zstd`（而非 `session.jsonl.zstd`）即复现本结论。

## 修复后仍会看到的"缺口"

dsh 从不落盘 cost，价格只来自定价表。若某会话模型不在 `managed-pricing.json` 里，用量会出来但金额为 0 —— 属预期，不是第二个 bug。
