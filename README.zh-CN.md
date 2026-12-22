# Lian 涟

[English](README.md) | **简体中文**

本地优先的编程智能体（Coding Agents）控制平面：集中审阅已交付的成果与阻塞决策、自由 Remix 可分享的 Space 工作台，并在 Claude Code、Codex、OpenCode 与 Gemini CLI 之间无缝交接上下文。

[界面截图](#实际界面截图) · [使用场景](#典型使用场景) · [安装](#安装) · [实测基准](docs/benchmarks.md) · [Spaces 与 AI Remix](#spaces-与-ai-remix) · [跨 Agent 上下文交接 (LCP)](#跨-agent-上下文交接-lcp) · [安装与运维手册](docs/agent-install.md) · [架构文档](docs/v2-architecture.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/wave3/dark-artifact.png">
  <img src="docs/media/wave3/light-artifact.png" alt="Lian 原生桌面展示合成鉴权审阅任务的已交付成果" width="1012">
</picture>

*真实 Linux 桌面，Agent 任务与 proof 为明确标注的合成输入；Docker/sysinfo 为沙箱实测读数。见[明暗图片集、显式遮罩与来源清单](docs/media/wave3/README.md)。当前素材采用图片，视频留作后续扩展；预览不代表完整原生/跨平台验收或发布。*

## 快速开始

| 平台 | 推荐完整归档 |
| :--- | :--- |
| Linux / macOS | `curl -fsSL https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.sh \| sh` |
| Windows PowerShell | `irm https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.ps1 \| iex` |

纯本地使用无需账号。执行下载的脚本前请先审阅，并遵守[安装选项与信任边界](docs/agent-install.md)。[包管理器与无头安装](#安装)是独立可选方式，不是额外前置条件。

## 实际界面截图

上方为交付成果画廊，以下展示另外三个真实 Linux 桌面场景。任务与 proof 使用合成示例；沙箱节点名和临时路径已做显式遮罩。**完整交互链路 demo 留到后续视频方案实现。**

### 等待决策

查看阻塞问题与证据，再导航到原终端；Jump 是导航，不是自动批准权限。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/wave3/dark-waiting.png">
  <img src="docs/media/wave3/light-waiting.png" alt="原生 Inbox 中的阻塞决策与 Jump to terminal 按钮" width="1012">
</picture>

### 查看已交付任务

在 Inspector 中核对 verdict、报告与上下文交接入口。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/wave3/dark-inspector.png">
  <img src="docs/media/wave3/light-inspector.png" alt="原生 Inspector 展示成功任务、结论和报告" width="1012">
</picture>

### 准备 LCP 上下文交接

结果弹层展示已准备的上下文包、空命令和**未启动进程**的状态。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/wave3/dark-handoff.png">
  <img src="docs/media/wave3/light-handoff.png" alt="原生 LCP 交接结果弹层，未启动其他进程" width="1012">
</picture>

[全部明暗图片与来源说明](docs/media/wave3/README.md)。这些是独立场景截图，不代表完整交互链路或跨平台验收。

## 典型使用场景

### 1. 四个 Agent 并行开工，再也不用挨个切窗“找卡住的终端”
你同时开了 4 个活：**Claude Code** 在重构鉴权模块、**Codex** 在写数据库迁移、**OpenCode** 在跑前端测试、还有一个耗时的 Rust release 编译在后台跑着——然后你去读设计文档了。10 分钟后，其中一个 Agent 其实已经卡在权限确认提示上干等了 6 分钟，另外两个早已交付了 diff。

```text
┌─ 悬浮胶囊 Floating HUD (Ctrl+Alt+L) ─────────────────────────┐
│  ● 1 等待决策 · 2 已交付成果 · 1 运行中    [Ctrl+Alt+N 瞬移]  │
└──────────────────────────────────────────────────────────────┘
```

- **有了 Lian：** 后台安静运转时不打扰；一旦有阻塞决策或新交付物，悬浮胶囊与托盘立即浮现提示。按 **Ctrl+Alt+N**（**Deep Focus**）直接瞬移聚焦到等待最久的那个终端窗口，放行后切回 **Contact Lightbox** 画廊，把多个分支的 diff 并排对比，在 `multi-branch-compare` Space 里一键 **Pick** 胜出方案。

```sh
lian ui                                         # 桌面端：系统托盘、Contact Lightbox 画廊、悬浮 HUD
lian wrap -- cargo build --release --workspace  # 自动捕捉耗时 >10s 或任何失败的命令
```

### 2. 上下文 85% 告急接力：Claude 负责摸排设计，Codex 接棒写完上线
Claude Code 花了 40 分钟跨越十几个文件查清了一个棘手 Bug，上下文水位冲到了 **88%**。你不想手动复制粘贴一大堆背景，也不想让新开的 Codex 从零再猜一遍架构约束。

- **有了 Lian：** **Context Watermark** 护栏在上下文达到 **≥85%** 时自动弹出蒸馏动作。一条命令即可将任务确定性地蒸馏为 `lian.lcp/v1` **上下文胶囊（Context Capsule）**——包含任务目标、已验证事实、关键决策、改动文件和未决问题（基础蒸馏**不消耗任何额外大模型 Token**）——直接交接给 Codex 继续干活。两个 Agent 还能通过 `lian mcp` 读写共享记忆并声明协作文件租约。

```sh
lian context distill "$TASK_ID" --markdown
lian handoff "$TASK_ID" --to codex
lian mcp                                        # 向智能体暴露本地 Stdio MCP 共享大脑
```

### 3. 在 Agent 陷入死循环烧光预算前及时拉闸
你让一个 Agent 在本地修集成测试，结果测试库环境变量漏配了。你在开站会的工夫，它在两分钟内连续重试了四次一模一样的报错命令，Token 哗哗往外流。

- **有了 Lian：** 将 Agent 的 OTLP GenAI 遥测接入本地守护进程，并设好每日 USD 预算上限。只要 **3 分钟内连续触发 4 次同类工具失败**，**Doom-Loop 死循环熔断器**就会立刻在托盘、TUI 和 `agent-inbox-calm` Space 置顶一条高优先级决策卡，提醒你第一时间介入。

```sh
lian setup otlp                                 # 输出带本地认证的 OTLP 环境变量
lian guardrails config --daily-cost-limit 15    # 可选：设置每日 USD 预算红线
lian guardrails status --json
```

### 4. SSH 远程 GPU 炼丹机：无头服务器与全键盘 TUI
你 SSH 连在一台远程 Linux GPU 工作站上，一边跑通宵训练任务，一边让终端里的 Agent 排查数据加载器问题。服务器没有桌面环境，你也不希望监控工具白白吃掉内存或在空闲时不停写盘。

- **有了 Lian：** 安装**无头服务器归档包（Headless Server）**（含 `liand`、`lian`、内置插件与 8 个起步 Space）；[实测基准](#实测基准)记录归档精确字节数、daemon RSS 与有限的空闲观测窗口，而非承诺所有机器永远零写盘。用 `lian wrap` 包裹长耗时训练脚本、用 `lian watch --ndjson` 接入自动化流水线、用 `lian node` 通过 Ed25519 Mesh 组网回传状态；如果安装完整发行版，还能直接在 SSH 里打开全键盘驱动的 **Cell-Native TUI**（`lian ui --tui`，`j/k/Enter/Space`）。

```sh
lian daemon install
lian wrap --title "Train v3" -- python train.py --epochs 20
lian watch --ndjson                             # 无头服务器上的实时 NDJSON 事件流
lian ui --tui                                   # 终端原生 TUI（随完整发行版提供）
```

### 5. 发布日一句话定制专属工作台：本地 AI Remix
到了发布日下午，你想在一个安静的面板里同时盯住发布分支、Git Tag、阻塞中的 Agent 决策以及生成的 Changelog diff——但不想手写一堆前端仪表盘代码。

- **有了 Lian：** 从 **Lian Explore** 目录里 Fork 一个内置起步 Space（如 `release-day-desk`），直接用自然语言让本机已安装的 Agent 通过 `ai-remix` 改写 `space.toml`，离线校验通过后，审查精确到 argv 数组的命令权限变更（默认拒绝执行），只放行你信任的命令，热重载立即生效。

```sh
lian space explore --category ship
lian space remix release-day-desk --slug my-release-desk
lian space ai-remix my-release-desk "突出展示发布 Tag、阻塞决策与 Changelog diff" --agent codex
lian space validate ~/.lian/spaces/my-release-desk --json
```

## 安装

请使用[快速开始](#快速开始)中对应平台的推荐完整归档命令。[安装手册](docs/agent-install.md)另有独立无头服务器归档与源码安装说明。

**当前源码的 Linux 要求：** 默认 GNU release CLI/daemon 构建使用无损相对重定位打包，要求 **glibc 2.36+**；Windows/macOS 不变。旧 GNU 环境的显式未打包源码构建选项及独立 UI 依赖见[源码安装手册](docs/agent-install.md#4-install-from-a-local-source-checkout)；这不是对已发布归档的认证。

以下为可选方式，需要先完成对应的本地清单或源码准备：

| 安装方式 | 命令 |
| :--- | :--- |
| Homebrew（已配置的本地 tap） | `brew install lian/local/lian` |
| Winget（已下载的 release 清单） | `winget install --manifest .\winget` |
| Scoop（已下载的 release 清单） | `scoop install .\lian.json` |
| cargo-binstall（在源码目录执行，仅安装 CLI） | `cargo binstall --manifest-path crates/lian-cli/Cargo.toml lian-cli` |
| Docker（在源码目录自托管 Cloud Web） | `docker build -f deploy/Dockerfile -t lian-cloud-web . && docker run --rm -p 127.0.0.1:8080:8080 -e LIAN_SUPABASE_URL -e LIAN_SUPABASE_ANON_KEY lian-cloud-web` |

Shell 安装脚本会下载完整发行版：包含 `liand`、`lian`、内置插件、起步 Spaces、桌面端、Local Web 与 TUI。纯本地使用**无需注册账号**。安装完成后请刷新终端 `PATH`。

**包管理器状态说明：** 仓库内提交的打包清单是发行模板，并不代表已上架官方 tap、bucket 或软件源。上述 Homebrew / Winget / Scoop 命令需要先完成 [发布清单配置](docs/agent-install.md#package-managers)；`cargo-binstall` 需要对应版本的无头发行包且仅安装 `lian`（不含 `liand`）。[AUR 与 Nix 说明](docs/agent-install.md#package-managers)同样位于安装手册中。

Docker 镜像仅托管 **Cloud Web 前端静态站点，不包含守护进程或同步后端**。请通过环境变量传入你的 Supabase URL 与 publishable/anon key，完成项目配置并登录后即可使用云同步；云同步完全可选。执行下载的安装脚本前请先审阅内容；命令行参数、校验和、签名与 Agent 授权细节详见 [安装与运维手册](docs/agent-install.md)。

## 实测基准

**基于 `6d7fe92` 的 Wave 3 本地工作树，尚未发布：** Linux `x86_64`，正常裁剪的 release 二进制，记录日期 **2026-12-15**，版本 **0.1.1 / build 2**。全部八次原生尝试结束后的一次最终静默运行：空闲观测 60 秒、默认静置 6 秒、Python subprocess 计时，每条 Hook 路径各预热 5 次、实测 50 次。完整普通 CLI 热启动调用中位数要求 **<1.00 ms**（用户批准修订，2026-12-22；此前为 <0.80 ms）；原始 UDS IPC 单独计量，仍要求 **<0.5 ms**。门禁使用未四舍五入的中位数，下表显示报告中的舍入值。

| 指标 | 实测结果 | 目标门禁 | 状态 |
| :--- | :--- | :--- | :--- |
| 未压缩 `liand` 二进制体积 | **6,045,360 B** | < 6,291,456 B | PASS |
| 未压缩 `lian` 二进制体积 | **3,634,888 B** | < 3,670,016 B | PASS |
| `liand` 空闲内存 RSS | **9.14 MiB**（9,356 KiB） | < 10 MiB | PASS |
| Hook 原始 UDS IPC 延迟 | **0.050 ms 中位 / 0.087 ms p95** | 中位 < 0.50 ms | PASS |
| Hook 完整 CLI 启动 + UDS IPC 延迟 | **0.63 ms 中位 / 0.86 ms p95** | 中位 < 1.00 ms | PASS |
| 空闲期 SQLite 元数据变动 / WebSocket 应用消息 | 60 秒内 **0 / 0** | 0 / 0 | PASS |
| 未鉴权访问 `/v1/tasks` | **HTTP 401**，无通配符 CORS 头 | 401，严格 CORS | PASS |
| 鉴权 CLI 状态查询 | 退出码 0，返回 JSON 任务列表 | 退出码 0 | PASS |
| 无头服务器归档包（Headless Server） | **4,747,208 B**（含 `liand`、`lian`、插件、8 个起步 Spaces） | < 9 MiB | PASS |

```sh
cargo build --release --workspace && ./scripts/bench.sh --idle-secs 60
```

这次当前 binary 的最终 Linux 本机运行**全部 9/9 项基准门禁通过**，受控清理、源码／binary 哈希及空 fixture 独立核验通过；无头归档体积是独立的打包测量。先前的独立运行另行保留，没有覆盖记录或择优拼接。默认 GNU release 要求 **glibc 2.36+**。不能把不同运行之间的时间差宣称为代码优化。空闲写入使用 DB/WAL 元数据代理，WebSocket 计数排除初始快照与控制帧，RSS 仅计 daemon。**原 2026-12-15 八次视频尝试均失败且未产生媒体，原记录保持关闭。当前 README 场景截图已独立核对；完整交互链路 demo 与视频留到后续实现。** 宿主加载／卸载、Windows/WSL2/Wayland/macOS 焦点与完整 UI finishing 也仍未验证。详见[方法与历次实测](docs/benchmarks.md)、[最终输出及范围](docs/verification/wave3-linux-20261215/benchmark-final.json)和 [Wave 3 本机记录](docs/verification/wave3-linux-20261215/README.md)。

## Contact Lightbox 画廊与 Deep Focus 瞬移

在“交付成果画廊（Contact Lightbox）”中集中审阅截图、diff、报告与链接。阻塞决策置顶呈现，运行中的 Agent 收纳在底部的显影条（Developing Strip）里。选中多个成果即可并排对比、标记 Pick 或归档。

```sh
lian daemon start
lian doctor --json
lian ui          # 桌面端：系统托盘、Contact Lightbox 画廊、悬浮 HUD
lian ui --web    # Local Web：浏览器直连本地守护进程
lian ui --tui    # Cell-Native TUI：在当前终端前台打开
```

在桌面端，**Ctrl+Alt+N** 触发 Deep Focus，直接跳转聚焦到等待时间最长的 Agent 终端窗口；**Ctrl+Alt+L** 开关悬浮 HUD。Deep Focus 需要本地守护进程以及受支持的终端/窗口适配器。如果操作系统策略拦截了全局快捷键，可通过命令面板（Command Palette）或系统托盘触发。Cloud Web 与 Android/iOS 伴侣端在配置云同步并登录后可查看同步状态，但无法跨机器聚焦远程电脑上的终端窗口。

## Spaces 与 AI Remix

Space 是一个可分享的 `space.toml` 配置包，包含数据源、成果提取器、操作动作、权限声明与布局。**Lian Explore** 展示内置目录，[8 个官方起步 Space](spaces/) 覆盖 PR 审阅、发布日看板、每日研究简报、多分支对比、Agent 决策收件箱、GPU 训练监控、本地开发端口巡检与多仓库 Git 状态。

```sh
lian space list
lian space explore --category coding
lian space remix pr-review-studio --slug my-pr-review
lian space ai-remix my-pr-review "Show blocking decisions and delivered diffs" --agent codex
```

AI Remix 会在隔离暂存目录中复制 Space、调用本机已安装的智能体修改、执行确定性校验，并在确认后热重载生效。**“10 秒本地 AI Remix”** 描述的是工作流体验目标，而非实测耗时保证；实际执行时间、鉴权方式与模型费用取决于你的本地 Agent 配置。

在源码目录中离线校验一个 Space 包：

```sh
lian space validate spaces/pr-review-studio --json
# {"valid": true, "errors": [], "warnings": [], "requested_exec": [], "new_exec": []}
```

经 Remix 产生或修改的 `exec` 命令全部遵循**默认拒绝（default-deny）**原则，必须经过人工显式批准才可运行。批准前请先核对精确的 argv 参数数组，例如：`lian space approve multi-repo-git --exec '["git","status","-sb"]'`。请注意，这是**应用层的 argv 能力白名单，而不是操作系统级容器沙箱**；被批准的可执行文件将以你当前用户的系统权限运行。

## 跨 Agent 上下文交接 (LCP)

LCP 将任务沉淀为 `lian.lcp/v1` 格式的上下文胶囊（Context Capsule），记录任务目标、已验证事实、关键决策、已修改文件、成果引用、未决问题与仓库上下文。基础蒸馏完全基于本地结构化信息，不调用外部大模型。

先通过 `lian status --json` 获取真实的任务 ID 作为 `TASK_ID`：

```sh
lian context distill "$TASK_ID" --markdown
lian handoff "$TASK_ID" --to codex
lian mcp
```

`handoff` 会生成 Markdown 交接文件与目标启动命令；只有在你确实希望立即拉起目标智能体时，才需要追加 `--launch`。内置直达目标支持 `codex`、`claude-code`、`opencode` 与 `clipboard`。对于 Gemini CLI 或其他智能体，可将蒸馏出的 Markdown 直接传入或使用剪贴板投影（当前没有 `--to gemini` 启动器）。

本地 stdio **MCP 共享大脑（MCP Shared Brain）** 暴露同一份本地状态：

| MCP 工具 | 功能说明 |
| :--- | :--- |
| `lian_artifact_publish` | 向画廊发布结构化交付成果 |
| `lian_context_read` | 读取 Space 共享记忆与上下文胶囊 |
| `lian_context_pin` | 将已验证结论或决策钉选到共享记忆 |
| `lian_files_claim` | 声明协作式文件编辑租约（建议性提示，非文件系统强锁） |

## Agent 内嵌插件

源码目录提供两个轻量本地适配器，**不是已发布的插件包**：

| 宿主契约 | 适配器 | 所有权与范围 |
| :--- | :--- | :--- |
| Claude Code **2.1.288** | [Lian Inbox](tooling/lian-inbox/README.md) | 显式执行 `lian setup claude-code --plugin-hooks` 交接；原生权限保留直接 Hook 所有者。不交接时，插件仅提供 MCP。 |
| OpenCode **1.19.5**，V1 | [OpenCode → Lian](tooling/opencode-lian/README.md) | 仅转发有界会话元数据，保留待处理状态并清理自身 CLI 子进程；不自动批准权限、不调用模型。 |

使用已安装的 `lian`，并让宿主与 CLI 选择同一数据目录。停用适配器不意味着可以删除无关 Hook 或另一安装的配置。本地 daemon/适配器检查及 Claude Code 严格清单校验不等于原生宿主加载/卸载验收：**原生加载仍未验证**；固定版本 OpenCode 宿主会安装 SDK 的路径没有运行。

## 静默协议中枢、`lian wrap` 与安全护栏

通过 Hook 与被动适配器，Lian 可汇聚 Claude Code、Codex、Orca、OpenCode、Gemini CLI、Cursor 与 Aider 的状态。内置本地 **OTLP GenAI** 接收端在 `/v1/otlp/traces` 与 `/v1/otlp/metrics` 接收经鉴权的 JSON 格式 OTLP 数据（并非通用 Protobuf OTLP 收集器）。

```sh
lian setup otlp                 # 输出带本地 Token 的 OTLP 环境变量
lian wrap -- cargo check --workspace
lian guardrails status --json
```

请妥善保管 `lian setup otlp` 输出的环境变量，其中包含本地守护进程鉴权 Token。`lian wrap -- <cmd>` 会完整透传命令的标准输入输出与退出码，自动将耗时超过 10 秒的命令浮现到面板中，并在任意失败发生时（即便短于 10 秒）保留失败记录。

- **死循环熔断器（Doom-Loop Circuit Breaker）：** 3 分钟内检测到 4 次匹配的工具失败时，自动抛出阻塞决策提示。
- **上下文水位线（Context Watermark）：** 默认在上下文占用 **≥85%** 时触发蒸馏交接动作。
- **每日预算护栏：** 可通过 `lian guardrails config --daily-cost-limit "$DAILY_USD_LIMIT"` 设置可选的每日 USD 告警阈值。

以上护栏依据上报遥测数据触发决策提醒，不保证强制终止外部进程，也不能替代云端模型服务商的账单硬限额。

## 原生系统服务管理与签名升级

开机/登录自启动完全由你自主选择。只有在希望注册用户级后台服务时才运行 `install`（除非传入 `--no-start`，否则会同时启动守护进程）。

```sh
lian daemon install
lian daemon status --json
lian daemon restart
lian daemon logs --follow
lian upgrade --check
lian upgrade
lian doctor --json
# 停止并移除登录自启服务（保留所有本地数据）：
lian daemon uninstall
```

对于有安装收据的源码／Release 安装，先预览再确认移除：

```sh
lian uninstall --json       # 只读预览，不更改文件或服务
lian uninstall --yes --json # 仅移除收据记录且未被修改的安装资产
```

用户数据、不相关 Hooks 和其他安装副本会保留；被修改或未归属的文件不会被收编或删除。包管理器安装需通过对应管理器移除。`lian upgrade --reinstall` 显式重装所选的当前版本，不绕过签名、所有权或原生镜像检查。恢复与保留文件的边界详见[安装／卸载手册](docs/agent-install.md)。

各平台原生服务后端分别为：Linux `systemd --user`、macOS LaunchAgent（`bootstrap`/`bootout`）与 Windows 任务计划程序（Task Scheduler）。`lian upgrade` 通过 Ed25519 签名与 SHA-256 校验验证发布清单，并与系统服务管理器协同启停。替换桌面端或 TUI 应用包前请先手动退出对应窗口，升级完成后重新打开即可。详见 [原生服务运维](docs/agent-install.md#native-service-lifecycle)、[完整版升级与共存说明](docs/agent-install.md#updating-a-combined-installation) 以及 [移动端签名](docs/agent-install.md#6-mobile-release-signing)。

## 开发与文档

Rust 负责守护进程、SQLite 存储、采集器、IPC 与 CLI；[Native Shell (`nsh.dev`)](https://nsh.dev) 负责轻薄的响应式界面层。Windows 与 Linux 为首要支持平台，无头包与完整发行包同时覆盖 macOS。移动端安装包为独立下载产物，可用性以正式发布的 Release 为准。

- [贡献指南](CONTRIBUTING.md) — 构建命令、Space 编写规范、UI 门禁与 PR 检查
- [V2 架构文档](docs/v2-architecture.md) · [UI 设计与文案契约](docs/v2-ui-design.md)
- [集成与部署架构](docs/architecture.md) · [路线图](docs/roadmap.md)
- [安装与运维手册](docs/agent-install.md) · [GitHub Releases](https://github.com/junjiepro/lian/releases)
