# Wave 3 — Native image materials / 原生图片素材

**2026-12-17 · 0.1.1 / build 2 · Linux X11**

Images are the current W3.2B material; video is a **deferred, non-blocking extension**. These eight final PNGs were individually inspected for actual content, legibility, appearance and privacy. They show the real Native Shell Desktop, not a composed mockup. Agent tasks/transcripts/proofs are labelled synthetic; Docker/sysinfo show real sandbox readings. No model or external Agent was invoked by the fixture.

当前交付为 **明暗两套、每套四张原生 PNG**。以下图片已逐张核对画面、说明、可读性与隐私；不是拼造 UI，也不代表完整 Golden、finishing、跨平台或发布验收。

## Gallery / 图片集

| View / 画面 | Light | Dark |
| --- | --- | --- |
| **Waiting decision / 等待决策** — synthetic blocker and Jump navigation, not approval | ![Light Inbox with a synthetic blocking decision](light-waiting.png) | ![Dark Inbox with a synthetic blocking decision](dark-waiting.png) |
| **Delivered Artifact / 交付成果** — auth-review proof and real action controls; README hero | ![Light Delivered gallery with synthetic auth-review proof](light-artifact.png) | ![Dark Delivered gallery with synthetic auth-review proof](dark-artifact.png) |
| **Inspector / 任务详情** — succeeded task, verdict, report and handoff actions | ![Light Inspector showing the succeeded task and report, with explicit privacy masks](light-inspector.png) | ![Dark Inspector showing the succeeded task and report, with explicit privacy masks](dark-inspector.png) |
| **LCP result / 交接结果** — packet prepared, exact command `[]`, process not launched, Close focused | ![Light no-launch LCP result, with explicit privacy masks](light-handoff.png) | ![Dark no-launch LCP result, with explicit privacy masks](dark-handoff.png) |

All PNGs are **1012×711**, using the original owned client/popup ROI `[0,0,1012,711]`; total image payload **744,554 B (~727 KiB)**. Light/Dark Artifact images are the theme-aware README hero; the other six are supplementary material.

## Privacy and source / 隐私与来源

- Waiting/Artifact files are byte-identical copies of the reviewed native captures. Inspector/LCP-result files have **explicit opaque masks** over sandbox node aliases and temporary fixture/report/packet paths. No labels, statuses, controls or other pixels were changed. The manifest records every mask rectangle and both original/output SHA-256 values.
- 原节点名和临时路径使用明显的不透明遮罩；遮罩外像素与原图一致。图中的 Setup/Focused-terminal 提示以及 Docker/sysinfo 读数均保持原样，不伪装成纯合成数据或最新实时读数。
- [Manifest](manifest.json): eight image hashes/bytes/dimensions, appearance/caption, native before/after privacy evidence, source execution/build pins, transformations, review status and explicit acceptance limits.
- Source: `target/wave3-current-native-focus-20261216-7f52a98546f4`, current-source UI bundle `76a2fa02cb964df726874f9820a3e69931e7b12d47b32b7b1766801bf500a934`. That source run **still failed with actual exit1**: a background privacy-timer search error was thrown after the synchronous final Dark scene passed. Individual image review does **not** reclassify the run. [Repair evidence](../../verification/wave3-linux-20261216/README.md) / [read-only isolation](../../verification/wave3-linux-20261217/README.md).
- Two initial Inspector candidates were rejected: their actual pixels still contained an LCP modal, and their masks were misaligned. They were retained privately under ignored `target/` before replacement. The final Inspector images use the later **Inspector-reopened** captures; the LCP images use **focused-result-Close** captures. Selection follows the pixels, not filename assumptions.
- No Receipt-feedback preview is accepted: the Receipt diagnostic images show Inspector, without clearly visible redacted-Receipt feedback. Functional grounded/redacted clipboard checks and visual feedback acceptance are distinct. No clipboard/Receipt body is included here.

## Current scope / 当前范围

The task is **actual scenario screenshots directly in both READMEs**. These were curated from existing native captures; no new full interaction run, screenshot driver, recorder, duration/fps gate or tool installation is required. The extra PNG full-chain prototype was withdrawn, restoring `scripts/demo.mjs` exactly to its pre-task identity while retaining the earlier interaction repairs. Existing Terminal/Receipt PNGs remain diagnostics, not accepted materials.

当前只交付 README 场景截图。**完整交互链路 demo 留到后续视频方案实现**；现有实验驱动不是本次截图交付的前置条件，也没有重跑。图片来源、尺寸、哈希和显式遮罩已核对；原诊断失败记录保持不变。

## Deferred and unverified / 后续与未验证

The complete Waiting → Jump → Artifact → grounded Handoff/redacted Receipt demo belongs to a later, separately authorized video slice. Address continuous owned-region/privacy monitoring with joined in-flight checks and finite poll provenance before recording, then inspect actual motion/frames/redaction, approximately20s duration and encoded60fps. Encoded fps is not UI-render performance. Existing experimental scripts do not certify a usable video mode or accepted movie.

Complete finishing, motion/reduced-motion, screen reader, active-Inspector Receipt feedback, other sizes/native platforms and actual embedded-host load/unload remain unverified where noted. Local image assets do not authorize upload, hosting, signing, publication, remote CI or a new commit; W3.3 remains excluded.
