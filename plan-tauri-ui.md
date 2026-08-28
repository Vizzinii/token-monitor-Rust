# tokenmon Tauri 前端 PoC 执行计划（分会话交接版）

本文件是 Tauri 前端探索的可执行施工单。背景：用户看过 Slint 版（slint-gui 分支，已提交并推送「用Slint重写UI，保留版」）后决定保留 Slint 版；同时想探索"真正的前端语言"（原生 HTML/CSS/JS）路线，方向定为 Tauri 2（Rust 后端原封不动 + WebView2 嵌静态前端）。本分支从 main 切出（8e18e94，纯 egui 版基线），与 slint-gui 完全隔离、互不影响。

## 0. 全局约定

- 纪律：PoC 可随时弃置；slint-gui（保留版）与 main 不受任何影响；main 永不修改。
- 环境：bash 需 `export PATH="/d/Rust/w64devkit/w64devkit/bin:$PATH"`（GNU 链接器）；cargo target 目录全局外迁 D:\Rust\targets\tokenmon（.cargo/config.toml，对 src-tauri 子 crate 同样生效）。
- 提交信息惯例：conventional 前缀 + 中文说明，≤72 字符；push 全程冻结（slint-gui 的推送是用户单独授权的例外）。
- 视觉归因：设计语言参考 github.com/Javis603/token-monitor（MIT）——tokens 体系、玻璃面板、大数字排版、手写 SVG 图表几何；复用其思路的代码文件头保留归因说明，不整文件照搬其 app.js。

## 1. PoC 范围（本次会话交付）

- 技术栈：Tauri 2（tauri crate）+ 根 Cargo.toml workspace 挂 src-tauri 子 crate；前端 ui-web/ 原生 HTML/CSS/JS 零构建，构建期内嵌进 exe。
- 数据流：前端轮询 `#[tauri::command] refresh_dashboard` → Rust 侧 `fleet::scan_pass(&cfg)`（框架无关扫描管线，从 slint-gui 带入）→ `chart::TrendData::collect` 出 30/366 天序列 → DTO 序列化返回 JSON。常量与聚合逻辑全留 Rust 侧。
- 页面：暗色玻璃风；KPI 卡×3（今日/本月/全部：tokens 千分位 + $成本两位）；30 天柱状 SVG；366 天 GitHub 式热力 SVG；主机 pill 列表；状态行（已更新 HH:MM:SS · 已镜像/镜像失败 红字）；「立即扫描」按钮 + 60s 自动轮询；SVG 悬停 tooltip。
- 产物：`D:\tokenmon\debug\tokenmon-tauri.exe`（debug 构建，与 Slint 版并存不覆盖）。

## 2. 目录结构（本次落地）

```
src-tauri/                  # Tauri 2 应用 crate（workspace member）
  Cargo.toml                # tauri="2"、tokenmon={path=".."}、serde、serde_json
  build.rs                  # tauri_build::build()
  tauri.conf.json           # identifier、窗口 1120×720、frontendDist "../ui-web"、withGlobalTauri
  capabilities/default.json # core:default
  icons/                    # npx @tauri-apps/cli icon 生成
  src/{main,lib}.rs         # refresh_dashboard 命令 + Builder
ui-web/                     # 前端（零构建）
  index.html
  tokens.css
  app.js
```

## 3. 执行步骤

1. 根 Cargo.toml 追加 `[workspace] members = ["src-tauri"]`。
2. src-tauri 三件套 + 图标（PowerShell System.Drawing 生成 1024 源 PNG → npx tauri icon）。
3. `cargo build -p tokenmon-tauri` 骨架冒烟——**前置暴露 GNU 工具链构建 Tauri 的风险**；失败则停在骨架向用户汇报（装 VS Build Tools + MSVC target / 换思路），不擅自改工具链。
4. ui-web 三件套（tokens.css 玻璃 token + app.js 图表/轮询）。
5. 完整构建 → 拷贝 exe 到 D:\tokenmon\debug → 启动冒烟（进程存活 10s）→ 提交 tauri-ui（不推送）→ 汇报。

## 4. 已知风险与回退

- GNU 工具链构建 Tauri（最大未知）：官方主推 MSVC；wry/webview2-com 为纯 Rust COM 绑定理论上可链，但需实测。失败即停。
- WebView2 运行时：本机已装（C:\Program Files (x86)\Microsoft\EdgeWebView\Application\151.0.4129.107）。
- 前端/后端 DTO 契约：字段以 Rust 侧 serde 序列化结果为准。
- 回退：tauri-ui 分支整体可弃；数据层零损失（全部仍走 slint/main 分支）。

## 5. 交接登记

2026-08-28｜建分支 tauri-ui（=main 8e18e94 + fleet.rs 带入 + lib.rs 注册）｜cargo check 通过｜工作区含未提交改动｜遗留：脚手架与前端（见步骤 3）