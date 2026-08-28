tokenmon Slint GUI 重构执行计划（分会话交接版）
本文件是供另开会话逐步执行的详细施工单。本次批准后唯一动作：将全文写入仓库根目录 plan-slint-gui.md（不动任何代码、不做任何提交，与 PLAN.md / plan-gui-redesign.md 并列为第三份交接文档）。 关联文档：PLAN.md（总里程碑，§2 七条硬性规则继续有效）、plan-gui-redesign.md（egui 轮尝试，已被本轮取代的部分注明废弃）、C:\Users\vizzini\WorkBuddy\2026-08-27-20-45-44\tokenmon-pretty\（视觉规范权威源，只读参考）。

0. 全局约定（每个会话开工前必读）
纪律：每个里程碑完成 → 列改动清单+验证结果报给用户 → 批准后才 git add/commit；push 全程冻结，即使 push 也仅限 slint-gui 分支且需单独授权；main 在会话 0 之后永不修改。
环境：bash 需 export RUSTUP_HOME='D:\Rust\rustup' CARGO_HOME='D:\Rust\cargo' PATH="/d/Rust/cargo/bin:/d/Rust/mingw64/bin:$PATH"（dlltool 在 mingw64）；cargo target 目录全局在 D:\Rust\targets\tokenmon，不要去项目下找产物。
提交信息惯例：conventional 前缀 + 中文说明（如 feat(slint): …），≤72 字符，无 AI 署名 trailer。
功能锁定清单（所有会话共用的验收底线）：
无参数双击 exe 直接打开 GUI、不弹 cmd 黑窗；
tui / collect --once / pricing 子命令行为与现在完全一致；
collect --once 支持 --clients/--since，输出格式不变；
60s 自动扫描 + 「立即扫描」按钮 + 底部倒计时；
视图：主机 / 按客户端 / 按模型 × 今天 / 本月 / 全部；
趋势图四形态：柱状 / 折线 / 热力图 / 天际线（最近 30 天 & 近一年两档窗口）；
悬停显示日期+tokens 千分位+$成本两位；
深浅主题切换且重启记忆；图表形态选择记忆；
网盘镜像纳入聚合、过期主机置灰排除；
自定义价格配置生效规则不变（model-pricing.json 三级查找、managed snapshot、改价需重启提示）；
单实例互斥（跨新旧 GUI 共用一个命名互斥）；
schema v3 设备记录/golden 测试不得回退。

会话 0：收口与开分支（约 15 分钟）
#	动作
1	cargo test 确认现状全绿（预期 85 单测 + 4 golden）
2	把工作区两笔未提交视觉小修（统计带贯穿线修复 + 主题函数重构，位于 src/gui.rs 与 src/chart.rs）合成一笔收口提交到本地 main，建议信息：fix(gui): 统计带线条越界修复与整套主题函数落地
3	git switch -c slint-gui
4	将本文档 plan-slint-gui.md 作为下一笔提交候选留在分支（或在 main 上、见下方备注）
产物：main 定稿（HEAD 哈希记入附录 C）＋ slint-gui 分支 ＋ 干净工作区。 检查门 G0：git status 干净；git log 显示 main=定稿点、分支由其切出；git rev-parse origin/main 仍是 dcaeade（证明没推送）；构建可用。

会话 1（B0）：依赖与空窗口骨架
任务：

Cargo.toml 增加 slint = "1"（默认 features）与 [build-dependencies] slint-build = "1"；cargo update 后把解析到的具体版本号登记进附录 A。
新建 build.rs：fn main(){ slint_build::compile("ui/tokenmon.slint").unwrap(); }。
新建 ui/tokenmon.slint 最小窗口（尺寸 1120×720、min 960×640、标题 tokenmon、导出一个空白根组件 MainWindow）。
新建 src/slint_ui.rs：pub fn run(cfg: Config, interval_secs: u64) -> Result<(), String>——include_modules! 打开空窗口；先用临时子命令 dev-gui 从 main.rs 挂进去（B5 时摘除，避免开发期改变双击行为）；usage() 同步加一行。
许可核查：阅读 slint crate 的 LICENSE，确认个人 MIT 项目使用"免版税桌面许可"可行，结论写入附录 A。
产物：可编译、cargo run -- dev-gui 出空窗口的分支提交 feat(slint): 依赖落地与最小窗口骨架(dev-gui)。 检查门 G1：

 cargo test 全绿（85+4）且 egui/tui 编译不受影响；
 dev-gui 窗口可开、可关、退出码 0；
 附录 A 登记 slint/slint-build 版本与许可结论；
 经用户批准后该笔提交入库。
会话 2（B1a）：设计系统 token 落盘
任务：

在 ui/tokenmon.slint 建 global Theme {}：翻译 preview/styles.css 的全部变量——纸色三档（#FFFFFF/#FBFBFB/#F6F6F7↔paper/paper-2/paper-3）、墨色四档（#0A0A0A/#3A3A3A/#6B6B6B/#9A9A9A↔ink~ink-4）、hairline #E7E7EA、信号蓝 ACCENT #2E3BF0/DEEP #1D2BD1/SOFT #EEF0FF、费用绿 POSITIVE #147A4D、bar-track #EEF0F4、圆角档 4/8/14/18。
深色主题同构反色：炭底三档 + 白墨阶反转 + 蓝/绿 accent 保持同一色相（可微调亮度，附实验值）；以 Theme.dark: bool 属性驱动全部取色（组件内三元取色）。
字号阶常量：11/12/13/14/19/32px；数字一律等宽字体（Rust 侧注册 msyh.ttc 见附录 D 做法，tabular 效果用等宽近似）。
建「色值映射表」写入附录 B（css var ↔ Theme 属性名一一对应），供后续会话机械查阅。
产物：theme 完整、色值映射表填满、无任何 TBD。 检查门 G2：编译通过；dev-gui 里放一块临时示例卡（soft 蓝底 + hairline 圆角框）目检深浅两版；用户过目色卡截图或描述后通过。
会话 3（B1b）：数据管线抽取 fleet.rs（框架无关化）
任务：

新建 src/fleet.rs：把 gui.rs 中 run_scan_pass 及 ScanPayload 语义整体迁移为 pub fn scan_pass(cfg: &Config) -> Result<(Aggregate, String), String>（tokio RT 构造、store::persist、read_device_files_from 双目录聚合、中文状态文案原封不动）；lib.rs 注册模块。
gui.rs 改为 use crate::fleet::scan_pass，删除本地副本；不修改其它行为。
fleet.rs 新增单测 ≥3：成功路径文案含「已更新」；data_dir 指向普通文件（令写失败）时返回错误且不给半成品状态；netdisk 指向不存在目录时文案含「镜像失败」而 aggregate 仍然生成。
产物：fleet.rs + gui.rs 引用改造 diff + 单测。 检查门 G3：

 cargo test 全绿且总数 ≥88；
 cargo run -- collect --once 输出与会话开始前一致（抽查三窗口数值）；
 egui 版 cargo run -- egui-hidden-smoke? （此阶段旧 gui 仍挂在 gui，直接 cargo run -- gui 开 10 秒关闭自测）；
 批准后提交 refactor(fleet): 扫描管线抽成框架无关模块。
会话 4（B1c）：Slint 数据绑定闭环
任务：

slint_ui.rs 运行时结构：持有 cfg、interval、cache: Option<Aggregate>、scanning flag；std::thread 跑 fleet::scan_pass，完成后 slint::invoke_from_event_loop 把 Result 送回主线程刷新属性——这是 Slint 官方线程规范，禁止在工作线程直接碰组件句柄。
两个 slint::Timer：60s 触发扫描（scanning 时跳过）；1s 刷新倒计时属性。
属性绑定清单（MainWindow properties）：kpi_today/kpi_month/kpi_all 各 {tokens_str, cost_str}；hosts_model(VecModel: name,tokens_str,cost_str,age,expired)；clients_model/models_model(key,tokens_str,cost_opt,share)；status_text/status_error(bool)；next_scan_in(int)；scope(index)/show_cost 显隐等；视图切换仅改本地缓存过滤，绝不触发重新扫描。
「立即扫描」按钮回调；pill 两行选中态属性。
状态持久化 %APPDATA%\tokenmon\gui-state.json（struct GuiState{dark:bool} serde_json，缺文件容忍）：启动读取、变更即写。
中文警告与错误文案与 egui 版逐字一致（status_error=true 时红色显示）。
产物：具备全部非图表功能的 Slint 主界面（图表区暂置占位文本「图表实施中」）。 检查门 G4（核心功能对账，逐条打勾）：

 启动即自动首扫，KPI 三组与 collect --once 三窗口数值一致（允许秒级漂移）；
 主机表两台设备出现，过期置灰逻辑同 egui；
 断网/删网盘目录场景：状态行红字、界面存活、旧数据保留；
 立即扫描生效；60s 自动刷新至少一次成功；
 切视图不产生新扫描（状态栏时间戳不变化佐证）；
 深浅切换即时生效、重启记忆；
 第二个实例被 MessageBoxW 拦截；
 cargo test 全绿；
 用户验收后提交 feat(slint): 数据绑定与刷新闭环。
会话 5（B3 上）：柱状图 + 热力图
任务：

把 chart.rs 中 TrendData::collect / build_grid 提为 pub(crate)（或迁至 src/chart_data.rs），供 egui 与 Slint 共用——不许复制粘贴第二份；slint_ui 增 ChartData 缓存（随扫描结果/形态切换/主题变化重建）。
.slint 柱状：for bar[i] in bars-model : Rectangle{ track 全高淡底 + 内部 fill 高度按 peak 归一 }，峰值柱 DEEP 蓝，底部首末日 Text（MM-DD）；形态/周期属性行联动。
热力图：366 天、周日对齐 col/row→像素 x,y 预计算的扁平 cells model（{x,y,size,color_index}）；for c in cells : Rectangle{x:..,y:..}；月份顶部小标签照预览；颜色 = Theme 蓝梯度五档（复用现有 heat_level 分桶阈值 25%/50%/75%）。
产物：两种形态真实数据渲染 + 静态 hover 暂缓说明。 检查门 G5：

 柱状某天数值 vs collect --once 对应日期 round-trip 相符；
 深浅主题切换图表配色同步翻转；
 拉伸窗口布局不破；
 全测绿；批准后提交 feat(slint): 柱状与热力图接入实时数据。
会话 6（B3 下）：天际线 + 折线 + 悬停体系
任务：

天际线：Rust 为每格生成三个 svg path 字符串（顶面菱形/左面/右面，M…Z 命令，坐标按 tw/th/max_h 等轴投影公式算好）→ .slint 用 Path { commands/pathcommands } for 循环绘制，模型顺序即深度顺序（col+row 升序靠 Rust 排好）实现画家算法遮挡；三面明暗 = ACCENT 不同明度；空日用 ground 淡色平铺。
折线：一条 polyline Path（M/L 串）+ 数据点小圆 Rectangles + 基线。
统一悬停机制：图表容器 TouchArea 的 moved 回调把 pointer(x,y) 写入属性；Rust 端按各形态几何反查命中目标（bars=槽位区间、heat=cell 矩形、skyline=从前向后首个命中面）→ tooltip 属性（date/tokens_str/cost_str）→ 浮层 Rectangle 显示于指针附近（越界翻边逻辑放 Rust）。
view_mode 四选一切换零延迟：四种 cells/bars 模型在数据或 kind 变化时才重建。
产物：四形态完整的图表卡 + 悬停全覆盖。 检查门 G6（视觉核心节点，须用户亲自验收）：

四形态互相切换流畅无残影；
 hover 文本字段与数值格式和 egui 版一致；
 366 天规模滑动/缩放不掉帧（若 femtovg 吃力：先把 renderer 改 skia 尝试并登记；仍未达标则记录优化备忘，不阻塞后续会话）；
 全测绿；批准后提交 feat(slint): 天际线/折线与统一悬停。
会话 7（B5/B6）：入口切换 + 全面回归 + 部署
任务：

main.rs 入口终态：无参数与 gui → slint_ui::run；原 eframe 实现改名 run_egui_gui 挂隐藏子命令 egui（usage 注明"旧版界面后备"）；临时 dev-gui 移除；usage() 其它文案保持原语义。
互斥核查：新旧共用 Local\\tokenmon-single-instance；双开测试。
回归矩阵（每项留痕）：collect --once [--clients/--since]；tui 起停；pricing 只读输出格式；egui 后备启动；KPI 与 collect 三窗口对账；<断网镜像失败> 场景。
release 构建；部署：taskkill 现存进程 → cp /d/token-monitor/tokenmon.exe /d/token-monitor/tokenmon.exe.bak-YYYYMMDD → 覆盖新版 → 双击验收功能锁定清单 12 条逐项 ✅（用户当面确认）。
满意后：经批准把分支剩余里程碑按既定信息提交完毕；README 的运行/构建段落更新（GUI 介绍换成 Slint 版、egui 保留说明）；LICENSE 不变；附录 A/C 补完。
推送依旧冻结；push 仅在用户明确点名授权时针对 slint-gui 分支执行。
检查门 G7/G8：

 双击启动=Slint 直开、无黑窗、旧版可用 tokenmon egui 进入；
 回归矩阵全部通过且有记录；
 备份 exe 存在；
 全测绿 + 功能锁定 12/12 ✅；
 文档/提交收尾干净。

附录 A：版本登记（会话 1 填写）
slint = "1" → 解析 1.14.1；slint-build = "1" → 1.14.1；renderer 特性：默认 features = backend-winit + renderer-femtovg（i-slint-renderer-femtovg 1.14.1，无 Qt / software / skia）。
许可核查结论：个人 MIT 桌面项目采用 Slint 的「Royalty-free Desktop, Mobile, and Web Applications License v2.0」可行——tokenmon 是本地安装运行的一般用途桌面应用（非嵌入式、不单独分发 Slint、不暴露其 API），与项目自身 MIT 许可不冲突；与 GPLv3 相比，免版税许可不使整个应用连带 GPL，故取免版税许可。须履行归因条件：在顶部菜单可达的「关于」界面显示 AboutSlint（无公开下载网页，走 License §2(a)），后续会话做 About 入口时落。
附录 B：色彩 token 映射表（会话 2 填写）
| css 变量 | 值 | Theme 属性名 | 深色对应值 |
| --- | --- | --- | --- |
| --paper | #ffffff | Theme.paper | #16161c |
| --paper-2 | #fbfbfb | Theme.paper2 | #1e1e26 |
| --paper-3 | #f6f6f7 | Theme.paper3 | #262631 |
| body 背景（非变量，补充） | #f3f3f5 | Theme.frame | #101015 |
| --ink | #0a0a0a | Theme.ink | #f2f2f6 |
| --ink-2 | #3a3a3a | Theme.ink2 | #c9c9d2 |
| --ink-3 | #6b6b6b | Theme.ink3 | #8e8e99 |
| --ink-4 | #9a9a9a | Theme.ink4 | #61616c |
| --hairline | #e7e7ea | Theme.hairline | #2c2c37 |
| --accent | #2e3bf0 | Theme.accent | #5a66ff |
| --accent-deep | #1d2bd1 | Theme.accentDeep | #3d49e8 |
| --accent-soft | #eef0ff | Theme.accentSoft | #232950 |
| --positive | #147a4d | Theme.positive | #3ecf8e |
| --bar-track | #eef0f4 | Theme.barTrack | #23232d |

深色取值为首版实验值（炭底三档 #16161c/#1e1e26/#262631、白墨阶反转、蓝/绿保持色相提亮），经会话 2 截图目检通过后定稿；后续仅微调亮度时更新本表。
字体与字号：中文 = 微软雅黑（.slint 内 `import "C:/Windows/Fonts/msyh.ttc"` 自动注册）；数字 = Consolas 等宽（`import "C:/Windows/Fonts/consola.ttf"`）；字号阶 11/12/13/14/18/32px（施工单所写 19px 与权威 CSS 的 18px 不符，以 styles.css 为准）；圆角档 r4/r8/r10/r14/r18/rPill(999px)。
附录 C：会话间交接登记（滚动维护）
main 定稿哈希：8e18e94（docs(plan): 落盘 Slint GUI 重构执行计划）；分支名 slint-gui；
每会话结束追加一行：日期｜里程碑｜已过检查门｜工作区是否干净｜遗留事项。

2026-08-27｜会话0-1｜G0/G1｜干净（main=8e18e94，分支提交 113041d feat(slint)）｜无
2026-08-27｜会话2｜G2（色卡截图+像素验证过）｜干净（已提交）｜无
2026-08-28｜会话3-7 一次执行（fleet 抽取/数据绑定/柱状+热力/天际线+折线+悬停/入口切换）｜G3-G8 自动化验证过（88+4 测试、collect/pricing 对账、深浅 token 逐字节命中、四形态渲染、egui 后备、MessageBoxW 互斥）｜不干净：用户明确要求全程不提交不推送｜待用户试 D:\Rust\targets\tokenmon\debug\tokenmon.exe 后再定提交；About 入口已实现（AboutSlint 归因义务 discharged）
附录 D：已知坑速查
中文缺字：初始化时读 C:\Windows\Fonts\msyh.ttc 以 slint API 注册自定义字体族（femtovg 不吃系统回退时的标准解法）；
工作线程碰 UI 必须走 invoke_from_event_loop，否则 panic；
Path/svg 命令坐标是组件局部坐标系，缩放窗口需要把像素预计算改为按宽度比例在 Rust 重排（ChartData 结构预留 scale 参数）；
若天际线斜面效果不佳，允许降级为「矩形双明度拼接」伪 3D，不算违背功能锁定（形态存在、数据正确即可），先征求用户意见。
风险与回退
每 G 门不过就停在当前会话内修，不带病推进；分支出问题随时 git switch main 用 egui 定稿版重新部署，数据层零损失。
大爆炸式改 UI 的一切教训都沉淀在检查门里：数值对账（G4）、几何归属（G5/G6 hover）、启动方式（G7）分别防住过去踩过的三类坑。