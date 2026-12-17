# Wave 3 — 只读 scene/search 与隐私定时器隔离

日期：**2026-12-17**。版本仍为 **0.1.1 / build 2**。

## 当前结论

**失败通路已定位到后台 privacy timer，但原生瞬时原因尚未确立。此前“最终 Dark 同步 scene 失败”的归属不准确：该同步调用实际通过，整次 driver 退出1是随后抛出了后台700ms检查已锁存的 search 错误。**

只运行了 **一个新建、未改动启动主题的私有 fixture**：4次 timer检查及同步最终检查通过，实际退出0；没有重现拒绝。没有重跑完整 Golden，也没有 Dark外观选择、键盘/鼠标输入、剪贴板读取、截图或录制。这个结果不改写原 Dark 的失败，不是完整 Golden / finishing / 媒体验收。

## 1. 原记录究竟在哪里失败

原记录：`target/wave3-current-native-focus-20261216-7f52a98546f4/verification.json`，SHA `88ad15d8570fd454576eff80f9bbd9fecc4e3d03514ef313c34c383078db93e2`，实际退出1，顶层仍为 `failed`。

- 两主题各七项核心焦点检查通过。Dark 保存了 **通过的 `scene_after_receipt`**。
- immutable core 的执行顺序是：`scene_after_receipt = await verifyPrivacy()` → `clearInterval(privacyTimer)` → `if (privacyFailure) throw privacyFailure`（`target/wave3-focus-driver-core-20261216.mjs:919–921`）。因此该记录抛出的是后台锁存错误，而不是这个同步最终调用失败。
- 后台检查每700ms一次，`privacyBusy`只串行化 timer自己的tick，不能阻止它与前台检查重叠（同文件833–838）。原记录没有具体失败poll的时间/阶段；`failed-redacted-receipt`只是当时保留的stage标签。
- `scripts/demo-native.py:320–328` 的唯一 search 是 `/usr/bin/xdotool search --onlyvisible --pid <captured-app-pid>`。这来自 immutable源码与已捕获身份的推导；不是原记录独立保存了每个子进程的argv/PID。
- 搜索前已通过 original root/parent FD、marker、app/terminal PID/birth/image和app窗口PID检查；搜索失败发生在该次调用的client geometry、active-window、stacking和最后privacy recheck之前。

原失败只保留 `xdotool / search / status-or-bound / return_code:1 / output_bound:false / source_origin:87`。helper固定路径、cwd `/`、`communicate(timeout=3)`，stdout上限65536B在通信后检查，stderr被丢弃。这能证明 **返回非零且stdout未超界**，不能证明空stdout、无可见窗口、PID丢失或某个WM/map根因。

随后独立observer显示owned app/window、geometry匹配、`WM_STATE=Normal`、not hidden且focused。它是较晚的新观察，不能还原失败瞬间的`IsViewable`/stacking状态。原进程已关闭、root已清空、原FD已关闭，不用旧pathname/PID重新构造操作权限。

## 2. 一次定向原生探测

记录：`target/wave3-current-native-scene-isolation-20261217-a8faf2deafca/{execution,verification}.json`。实际退出 **0**，总时长 **6.108s**。

新驱动只复用原有private environment、root/FD capture、daemon/terminal descendant/app身份、window/ROI setup和try/finally cleanup；没有调用原 `runAppearance()`/完整 `main()`。保留原120000ms fixture timer、8s helper-operation、3s inner tool、700ms privacy timer、固定ROI `[0,0,1012,711]`和native admission。为观察在途检查，定向实验在现有3s cleanup等待预算内drain后再判断锁存错误，不改生产driver。

使用当前source-mapped bundle `76a2fa02cb964df726874f9820a3e69931e7b12d47b32b7b1766801bf500a934` 与复制的新目录native host；没有重建/更新SDK或改写历史UI资源。原驱动的Dark依赖UI选择，所以本次明确标为 **startup-unmodified**，不宣称Dark重现。

| 只读观察 | 结果 |
| --- | --- |
| native `verify-scene` | 7次通过：setup1、initial1、timer4、synchronous-final1 |
| timer与同步final的调用区间 | 实际重叠；没有锁存错误 |
| finite query sidecars | 8份，11次search；primary路径/timeout/stderr和guard不变 |
| App visible/all PID search | 1/2个窗口；captured window均在；Normal、not hidden、focused |
| Terminal visible/all PID search | 1/2个窗口；captured window均在；Normal、not hidden |
| search返回 | 均0；visible stdout9B、all stdout18B，只保存长度/计数，不保存正文/窗口名 |
| Golden动作 / keyboard / pointer / clipboard / screenshots | 均0 |
| owned cleanup | 通过；原私有root保留为空，不移除外层root |

只做了owned窗口fit/activation的setup，不修改真实profile、全局desktop设置或服务。query snapshot是diagnostic-only，不替代scene admission。原生探测没有重现return1，不因此说原失败已修复或所有AT-SPI/X11状态稳定。

## 3. 工具负对照与独立完成时序问题

本机xdotool版本为 `3.20160805.1`。两个只读负对照针对高于kernel pid_max且前后均确认不存在的PID：visible/all search都返回1、stdout/stderr均0B。它证明无匹配行为与原tuple兼容，但 **原stdout未保留、stderr丢弃**，不能把该负对照当作原查询的原因。

另一个问题由immutable timer/acceptance代码切片的三个确定性协议调度确认：

| 调度 | 结果 |
| --- | --- |
| final通过，但timer错误已锁存 | 原代码拒绝 |
| final通过，timer在验收后才锁存错误 | 原代码可以先通过；随后cleanup drain不会重新判断该错误 |
| 定向实验先join在途timer，再判断锁存 | 拒绝过晚错误 |

这是 **driver完成时序的独立缺陷**：`clearInterval`不join在途callback，原finally drain后不重读`privacyFailure`。原Dark记录已经锁存并正确失败，**不是这个“过晚错误漏过验收”调度，也不是WM/map根因证据**。生产 `scripts/demo.mjs` 与immutable core均未修改。

协议本身不启动fixture、不发信号、不是native acceptance。首次纯协议harness因没有明确等待“已锁存”调度而退出1；修正fake read的同步门控后，三个调度通过。失败和修正记录见 `target/wave3-scene-latch-protocol-20261217.json`，没有把它当作产品原生失败。

## 4. 证据与只读审计

有限身份、SHA与结果见 [`scene-search-current.json`](scene-search-current.json)。ignored `target/` 保留独立driver/probe/manifest、原始execution/verification与8份sidecar；正常recording main仍未调用。

`target/wave3-scene-isolation-audit-20261217.json` 核对：

- 一个原私有root的parent/device/inode/UID0700与empty状态；4个captured PID和1个driver PID absence；original descendant/direct-child exit和FD-relative cleanup通过。
- 8份sidecar的hash/bytes与完整有限结果；timer/final区间实际重叠；没有丢弃或改写失败。
- 原7次repair的verification/execution hash、三个历史UI完整parent inventories、64份Rust/lifecycle输入、六份benchmark artifacts一致。之前的112-PNG/11-root/44-PID审计仍是独立2026-12-16记录，不合并成此次探测的统计。
- 本次production app/driver源码不变；原失败记录、checkpoint `accepted:false`与full-Golden/media未验收状态保持。
- 审计只读，没有启动actor、发额外信号、删除内容或移除外层root。fixture只通过原有捕获身份/pidfd/graceful路径清理，不使用force kill。

## 未验收与下一步

原Dark后台search的瞬时原因、实际Dark定向重现、normal driver完成时序修复、完整Golden/finishing/media及其他平台仍未通过/未验证。没有commit/push、SDK/tool安装、录制、上传、签名/发布或W3.3工作。

可先小范围修复driver **停止timer → 等待在途检查 → 检查锁存错误** 的完成顺序，并保留每次poll的有限phase/time/query元数据；不把return1改成ready，不放宽PID/ROI/privacy，不扩大预算，也不循环重跑整条Golden。旧失败瞬间无法恢复，新增成功不得回填原证据。
