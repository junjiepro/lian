# Wave 2 Linux verification records — 2026-12-15

These compact records accompany the Wave 2 implementation and user-approved latency amendment. They are local Linux x86_64 evidence, not a published release, cross-platform guarantee, or full security/UI audit.

- `latency-amendment-benchmark.txt`: one real `scripts/bench.sh --idle-secs 60` run after changing the full ordinary CLI median gate to **<0.7 ms** in both timing backends. Raw UDS remains **<0.5 ms**. This run used Python subprocess timing, five CLI warmups and 50 measured samples, default six-second settle, and exited 0 with **9/9 gates passed**.
- `pre-amendment-benchmark.txt`: the earlier 60-second run with **0.66 ms** full CLI median and the old **<5 ms script gate**. Its output is preserved unchanged; it is not relabeled as an execution of the amended script.
- `combined-archive-smoke.txt`: actual combined-archive checksum/safe-extraction/layout/Web-security/launcher smoke plus 16-color TUI interaction at 80×24 and 120×36, with clean exit and terminal restoration.
- `headless-archive-proof.json`: real checksum-verified private extraction, direct owned archived daemon, archived CLI emit/status/doctor, no-Web and HTTP 401 checks; private state removed and children reaped.
- `native-receipt-proof.json`: 811-byte native X11 clipboard readback from an owned synthetic Receipt, same-capsule reconstruction comparison except export timestamp, two redactions, and explicit native motion/focus limits. No clipboard contents are stored.
- `web-verification-scope.json`: fresh headed Chromium live task/artifact/Receipt interaction and **Web-only Menu** reduced-motion comparison; clipboard readback, native reduced-motion and full finishing checks are explicitly outside its verified scope.

Accepted Rust release identities remain:

| Binary | Bytes | SHA-256 |
| :--- | ---: | :--- |
| `liand` | 6,286,600 | `17b7d732eff9076bbc7b3c19883bc3328e1773b6ddb0cbe52af07d3109459f0c` |
| `lian` | 3,628,976 | `ad78e9446b013d3eb80c69bb06c53ad57f9e76386fd26737792b870d78faba3b` |

Generated packages, full archives, screenshots and native recording remain local under `dist/wave2-local-20261215/`; `/dist/` is intentionally ignored, not deleted. No generated executable/bytecode archive is committed here.

Windows/WSL2, GNOME/KDE Wayland, macOS native focus, native reduced-motion, automatic Menu trigger-focus restoration, screen-reader acceptance and desktop-portal shortcuts remain unverified. Passing the amended latency gate does not complete the overall Wave 2 checklist. See [the benchmark journal](../../benchmarks.md) for methodology, historical checkpoints and remaining limits.
