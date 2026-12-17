# Wave 3 — Linux 原生 Escape、清单与焦点跟进

日期：**2026-12-16**。版本仍为 **0.1.1 / build 2**。

## 当前结论

**Escape 归属修复通过；清单读瞬态按窄分类恢复；Light/Dark 各七项核心键盘焦点检查通过。最后一次组合 driver 仍退出 1，完整 Golden / finishing / 媒体验收不能据此通过。**

最后一次组合记录：`target/wave3-current-native-focus-20261216-7f52a98546f4/verification.json`。两主题 `local_finishing` 均为 `completed-targeted-checks`；Light 原 Golden checks 全通过。**2026-12-17 只读核对纠正归属：Dark 同步最终 `scene_after_receipt` 实际通过，随后抛出的是已锁存的后台 700ms privacy-timer search 错误，不是该同步最终调用失败。**顶层仍为 `failed`，没有回填成成功。一次新建、未改动启动主题的只读定向 fixture 退出0，但没有重现拒绝；见 [只读隔离](../wave3-linux-20261217/README.md)。

这是用户授权的 **不录制** 本机修复。原 2026-12-15 八次电影失败、原 D 的 HOLD/closed 状态、旧组合 Dark 失败及缓存对照失败全部保持。没有新 commit/push/tag、SDK/tool 更新、媒体录制、发布或上传，W3.3 仍排除。

## 1. Escape：当前源码对照与修复

先构建未修复的当前 TSX，冻结源码和 source map，再运行真实 Desktop：

- 未修复 Light：菜单 Escape 保留 Inspector（1→1），结果 Escape 却关闭结果和 Inspector（2→0）。原 Golden 与 Receipt 通过，但目标检查失败、实际退出 1。记录：`target/wave3-current-native-baseline-20261216-ca597f000ba3/verification.json`。
- 修复：`HandoffResultDialog` 只在结果存在时挂载，在该 retained component 内注册结果自己的 Escape；关闭/卸载即释放绑定。结果 state 仍由 HandoffMenu 私有持有，不修改 Dashboard fallback、底层 Sheet 或 SDK，不发明 DOM propagation API。
- 修复后一次 `both` 调用：Light/Dark 都是 **菜单 1→1、结果 2→1、下一次面板 1→0**，exact proof 始终保留；原 Golden、Receipt 与 owned cleanup 全通过，实际退出 0。记录：`target/wave3-current-native-escape-20261216-1cea88948030/verification.json`。

两个新构建分别比对 40 个运行模块的 `sourcesContent`。使用复制到新目录的原 NSH 0.9 native host，加当前 bundle/config/assets；历史 frozen host 和资源没有改写。Escape bundle 为 `66beaeaea64e16833298572fa51a617eb0e269e3852992371fe4795bdefa7c40`。

## 2. 清单：有限诊断与 pre-dispatch 读重试

原 `matches:150` 是已收集节点数，不是 150 个目标匹配。旧 generic exception wrapper 没有保存具体查询/异常，不能用新源码行号或缓存实验补造其原因。

`scripts/demo-native.py` / `scripts/demo.mjs` 现在只投影有限 `inventory_query` / `inventory_cause` 枚举，保留 legacy 两字段和 paired 四字段格式、256 字节诊断上限。没有输出 exception text、任意节点正文、clipboard 或 secrets。

- 允许等待的只有缺失代理/状态，以及已安装 GI 中明确识别的 `GLib.Error`：**domain `atspi_error`、整数 code 1**，投影为 `atspi-query-error`。
- 任意 Python exception、其他 GLib domain/code 仍是诊断-only `query-error`，不转 ready/pending；PID 不符、child/depth/node bound、模态歧义和未知 scope 仍拒绝。
- 每次 admission 仍要求完整 fresh inventory、唯一目标、当前 native modal、exact captured PID 和最终 name/role/state/action refresh。应用≤64、节点≤600、深度≤24、每节点 children≤100 不变，geometry 只作诊断。
- `press` 只重试 dispatch **之前的读取**。同一 5 秒 deadline 在 retry 前、完整 refresh 后和 DoAction 前检查；两个 fresh selectors 保留，DoAction 在循环外只有一次。拒绝或未知 dispatch 结果不重试，也不换节点/动作或用 pointer fallback。

最新原生 core 检查实际恢复了 Light/Dark **3/2 次** `role / atspi-query-error` readiness 读；之后才发送已验证 owned/focused 的键。它证明新运行的窄分类恢复，不证明旧 150 的全部根因或所有 AT-SPI 稳定性。真实 `press` 的重试分支未据此宣称覆盖；其 deadline/单次 dispatch 由针对性协议 smoke 验证。

## 3. 焦点：真实键盘证明与应用层恢复

首次真实 Tab/Return 检查在两主题都证明菜单 Escape 能恢复 Hand off、直接 Enter 重开；但结果关闭后触发器失去 FOCUSED。记录保留为失败：`target/wave3-current-native-focus-20261216-25095e6370a6/verification.json`。

应用层修复通过已声明的 `ViewRef` callback 保存同一个 surviving trigger。结果关闭事件先清 result，再 `trigger.focus()`；重复关闭由 result guard 阻止。不在渲染时抢焦点，不使用 screen-reader focus 冒充 keyboard focus，不修改 SDK。

当前修复 bundle 为 `76a2fa02cb964df726874f9820a3e69931e7b12d47b32b7b1766801bf500a934`，构建身份在 `target/wave3-current-desktop-focus-20261216-58219ec90248/build-identity.json`，40 个运行模块与当前源码一致。

| 核心检查 | Light | Dark |
| --- | --- | --- |
| 真实 Tab 聚焦 Inspect，focused Return 打开 Inspector | 通过 | 通过 |
| 菜单 Escape 恢复 Hand off | 通过 | 通过 |
| 无 driver refocus，Return 重开菜单 | 通过 | 通过 |
| 结果 Escape 只关闭顶层并恢复 Hand off（2→1） | 通过 | 通过 |
| focused Return 显式 Close，再恢复 Hand off | 通过 | 通过 |
| 面板 Escape 恢复 Inspect（1→0） | 通过 | 通过 |
| 无 driver refocus，Return 重开 Inspector | 通过 | 通过 |

每主题 **38 次 foreground XTEST 键**。所有 Return 都先读取 exact admitted target 的 FOCUSED；菜单以 Down 找到 Copy LCP capsule 后才 Return，不盲选 Codex，不用 semantic activation 替代 keyboard reopen。所有键前后验证 exact captured app/window foreground。初始 semantic Close panel 仅是 setup，不冒充 restoration。两个主题各用独立 owned fixture，不是同一个 Desktop 会话切主题。

原生 Hand off / Inspect focus-ring PNG 已目视检查。Inspector 与 exact proof 可读；action row 仍接近 ROI 底边，不因此宣称所有控制/窗口尺寸完整验收。

公共 AT-SPI `Component.grab_focus()` 的独立诊断仍 unavailable：phase `component-focus`，GLib code 1，attempted true / accepted null。它在核心证明之后执行、没有用于恢复/重开；不能把 code 1 猜成某个具体 unsupported 根因。

## 4. 最终 driver 失败与保留的中间记录

**2026-12-17 更正失败归属，不改写原记录：**当前 immutable core 先保存通过的 Dark `scene_after_receipt`，清除 interval，然后抛出已有 `privacyFailure`。因此 `xdotool / search / status-or-bound / return_code:1 / output_bound:false` 来自后台 700ms 隐私检查锁存的错误；`failed-redacted-receipt` 不是失败 poll 的精确阶段。原记录没有 poll 时间/阶段、查询 argv 或 stdout 长度；stderr 原本被丢弃。只能确立非零返回且 stdout 没超过65536B，不能确立空 stdout 或具体 WM/map 根因。整次调用仍实际退出 **1**。

既有 bounded readiness 对同格式的只读 visible-search pending 在 Dark 核心输入前恢复过一次；**这不等于后台 guard 或旧组合 Dark 的原因已修复**。Light 原 Golden checks 全通过；Dark 的 Waiting/Jump/真实终端确认/Artifact/Handoff/Receipt 与同步最终 scene 通过，但整体 privacy-timer/owned-region 验收未通过。一次新的未改动启动主题 fixture 只做 read-only scene/search：4次 timer检查和同步最终检查通过，未重现拒绝；它不是 Dark或完整Golden验收。见 [独立隔离与完成时序协议](../wave3-linux-20261217/README.md)。

| 修复跟进记录（`target/` 下） | 保留结果 |
| --- | --- |
| `wave3-current-native-baseline-20261216-ca597f000ba3` | 当前未修复源码，Light 结果 Escape2→0，退出1 |
| `wave3-current-native-escape-20261216-1cea88948030` | 两主题 Escape 与原 Golden 通过，退出0 |
| `wave3-current-native-inventory-20261216-25a493eb0db9` | Dark 有限诊断/局部 finishing 完成，焦点仍未验证 |
| `wave3-current-native-focus-20261216-25095e6370a6` | 两主题菜单恢复通过，结果恢复失败，退出1 |
| `wave3-current-native-focus-20261216-9abee855de1c` | Light role 清单149拒绝、Dark visible-search 拒绝，退出1 |
| `wave3-current-native-focus-20261216-b35fb91c1d54` | Light 八项检查已有局部通过；附加重复 Receipt 流程后 captured terminal 已退出，身份读取失败，退出1 |
| `wave3-current-native-focus-20261216-7f52a98546f4` | 两主题七项 core 与 Dark 同步最终 scene 通过；抛出后台 privacy-timer 锁存拒绝，退出1 |

过长调用的实际时长为 121.089s，terminal descendant 的 pidfd/新鲜 absence exit proof 已保存。后续 core 删除的是新增的重复 keyboard Receipt 流程，**不增加原 120000ms fixture timer、8s helper-operation、3s inner tool 或 5s readiness/refresh budget**，不删除原 Golden/Receipt/privacy/cleanup 检查。

## 5. 先前 Golden 与旧 finishing 历史

- 先前完整 `both` Golden：`target/wave3-golden-sequence-20261216-f3fb33bf627f/verification.json`，退出0；每主题14/14 `nsh.activate`，Waiting→Jump→真实 XTEST Enter→Artifact→grounded no-launch Handoff→redacted Receipt。Receipt1182/1181字节、各3次脱敏、同 capsule/grounded goal/credential absence 均通过，正文没有打印或保存。
- 更早组合 Dark 失败：`target/wave3-golden-unrecorded-20261216-5ea273c0/verification.json` 顶层仍是 failed；新成功不补造其未记录的 WM/map 证据。
- 首次 finishing：`target/wave3-native-finishing-20261216-ba090ecc71eb/verification.json`。两主题原 Golden 通过，但 local finishing 失败；Light Close panel / Dark Inspect 被 `incomplete-scope,matches150,origin412` 拒绝，未发送 finishing keys。原 helper57602…快照保留。
- 缓存对照：`target/wave3-native-finishing-cache-20261216-98ecb82750fe/verification.json`。`app.clear_cache()` 没解决 Dark；Light menu1→1、LCP2→0。实验已撤销，7d9de…快照与失败不改写。

此前三次跟进的41-PNG/六-root/24-PID审计属于那个阶段。当前修复的独立审计不能替换它，也不改变原八次 movie 的失败状态。

## 6. 验证与只读审计

- 当前 `nsh check` / `nsh build` 与 source-map 比对通过；单个 Escape binding lifecycle regression **1 passed / 0 failed**。Headless test 不代替上述真实 Desktop 键盘与 PNG。
- Python：12 个 deadline/拒绝/单次 dispatch 协议 case，以及4个已安装 GLib/error分类 case通过。Node：legacy/paired有限诊断、未知字段拒绝与 readiness case通过。协议 smoke 本身明确不是 native acceptance。
- 当前 Python AST、Node syntax、`git diff --check` 通过；没有新增 bloated suite 或重跑 Rust benchmark。
- `target/wave3-escape-focus-final-audit-20261216.json`：**7次调用、11个 appearance、112张原生 PNG、11个保留空 root、44个 captured PID和7个 driver PID absence**核对通过。审计没有启动 app、发信号、删除内容或移除外层 root。
- 原 checkpoint SHA/accepted:false、64份 **Rust/lifecycle** 源输入、三个冻结二进制、Desktop/TUI/Web完整父目录清单、31份历史 native records（197085B，393cbb…）及六份 benchmark artifacts一致。UI修复使用独立当前源码/bytecode身份，不把 Rust checkpoint 当作 UI映射证明。
- 26个 Python 顶层定义与修复前执行快照一致；root/FD/PID/birth/image/ROI/privacy/Receipt/cleanup/reap/failure projection保护未变。Node在 nativeFailure/press之外源码一致。

有限身份和 SHA-256 见 [`native-interaction-current.json`](native-interaction-current.json)。ignored `target/` 保留原始 execution/verification/PNG/执行源码快照；本记录不覆盖它们。

## 未验收与下一步

仍未通过/未验证：历史 Dark 后台 privacy-timer search 的瞬时原因、driver过晚检查锁存的完成时序修复、实际Dark定向重现、完整 finishing、Toast Dismiss键盘路径、active Inspector上的 Receipt反馈可感知性、hover/pressed/motion/reduced-motion、screen reader、其他窗口尺寸/wide docked layout、Windows/Wayland/macOS runtime、native embedded-host load/unload、Golden媒体时长/fps、hosting/signing/publication/remote CI。

2026-12-17 已完成一次 **只读** scene/search 隔离，未重跑 Golden；四次 timer与同步最终检查通过，但旧拒绝未重现。后续可先修复“停止timer→等待在途检查→判断锁存”的完成顺序并保留有限poll元数据，原 PID/ROI/privacy与时间预算不变。不要把已有core或独立只读通过当作整次Golden成功，也不要盲目循环重跑或录制。见 [隔离证据](../wave3-linux-20261217/README.md)。当前没有发布、录制或提交授权。
