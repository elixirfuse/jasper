# `jasper-gpu`

Native Rust GPU frontend core and optional **GPUI** (`gpui 0.3.0`) desktop shell for Jasper, built around three engineering pillars: **Speed**, **Visibility**, and **Security**.

See [ADR-0002](../../docs/adr/0002-native-rust-gpu-frontend.md) for the full architectural rationale, cross-OS build matrix, security model comparison against Tauri/WebView, and phased migration plan.

## Architecture

```mermaid
flowchart LR
    Core["crates/jasper-core<br/>vault_io, security, nav_policy,<br/>scanner, workspace, unicode_fold"] --> GPUCore["jasper-gpu Core"]
    Core --> Tauri["src-tauri (Tauri v2)"]
    GPUCore --> Buf["buffer/<br/>64-line chunked TextBuffer,<br/>byte-capped undo/redo"]
    GPUCore --> MD["markdown/<br/>O(N) zero-HTML DocumentIr"]
    GPUCore --> Theme["theme/<br/>Jasper/Slate/Obsidian/Shadcn<br/>WCAG AA/AAA palettes"]
    Buf --> Shell["gpui_app/ (--features gpui)<br/>Metal / Vulkan / Direct3D 11"]
    MD --> Shell
    Theme --> Shell
    Shell --> Tel["telemetry.rs<br/>120-frame ring & Hz120 probe"]
```

## Module Map

| Module | Pillar(s) | Responsibility |
|---|---|---|
| [`src/lib.rs`](src/lib.rs) | Security, Core | `#![forbid(unsafe_code)]`, `DocumentSession` tying revision-cached IR, theme, and telemetry together. |
| [`src/buffer/`](src/buffer/mod.rs) | Speed, Security | Chunked line-indexed `TextBuffer` (O(N/64) offset lookup), in-place single-line edit fast path, line-merge `MAX_LINE_BYTES` enforcement, and `256` / `16 MiB` bounded undo/redo. |
| [`src/markdown/`](src/markdown/mod.rs) | Speed, Security | Zero-HTML linear-time block (precomputed fence-close index) & inline parser producing `DocumentIr` (`Heading`, `Callout`, `CodeFence`, `TaskItem`, `ListItem`, `Embed`, `Wikilink`, `Image`, `Link`, `Highlight`, `Tag`) with frontmatter skip and unclosed-fence isolation. |
| [`src/links.rs`](src/links.rs) | Correctness | Headless link policy: wikilinks/embeds via the shared `jasper_core::link_resolver` (same resolver as the Tauri app), folder-relative + percent-decoded Markdown links, `#heading` targets, attachments vs. notes. |
| [`src/security.rs`](src/security.rs) | Security, Visibility | Delegates path containment, URI classification (`ExternalHttp`, `ExternalContact`, `ConfirmScheme`, `Blocked`), and BiDi sanitization (preserving RTL prose marks while stripping overrides) to `jasper-core`. |
| [`src/theme/`](src/theme/mod.rs) | Visibility | All 8 Jasper palettes (`Jasper`, `Slate`, `Obsidian`, `Shadcn` × Light/Dark), alpha tokens, dynamic `with_accent()`, `ContrastMode::High` (WCAG AAA `>= 7.0:1`), and CSS-sync tests against `src/styles/themes.css`. |
| [`src/telemetry.rs`](src/telemetry.rs) | Speed, Visibility | Fixed 120-frame stack ring buffer (`FrameTelemetry`) tracking `parse_us`, CPU-side `layout_us`/`paint_us` (not GPU execution time), `p95_total_us()`, and `FrameBudget::Hz120` (`8,333 µs`) misses. `interval_us` (paint-to-paint, idle gaps > 4x the 60 Hz budget zeroed) is a proxy for GPU/compositor/vsync backpressure; gpui 0.3.0 exposes no GPU timestamps. For exact GPU time use Xcode Instruments (Metal System Trace) on macOS, RenderDoc on Linux, PIX or Nsight on Windows. |
| [`src/gpui_app/`](src/gpui_app/mod.rs) | Speed, Visibility | Feature-gated (`gpui`) native GPU window with virtualized `list()` / `uniform_list()`, `StyledText`/`InteractiveText` shaping, local vault picker (`Open Vault...`), scheme confirmation banners, and `canvas()` prepaint/paint frame telemetry probe, status-bar GPU adapter label (Linux only; gpui reports none on macOS/Windows). |

## Platform Prerequisites (`--features gpui`)

`gpui 0.3.0` uses Rust `edition = "2024"` and declares no MSRV (it tracks the latest stable Rust), so build `--features gpui` with a current stable toolchain:

- **macOS (Metal):** Full Xcode (`xcrun -sdk macosx metal` & `metallib`). If `bindgen` cannot locate `<dispatch/dispatch.h>`, set `SDKROOT=$(xcrun --show-sdk-path)` and `BINDGEN_EXTRA_CLANG_ARGS="-isysroot $SDKROOT"`.
- **Linux / FreeBSD (Vulkan + Wayland/X11):** `libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libxcb1-dev libvulkan-dev libfontconfig1-dev pkg-config` (plus a Vulkan ICD or Mesa `lavapipe` at runtime).
- **Windows (Direct3D 11 + DirectComposition):** Windows 10/11 SDK (`fxc.exe` required for `--release` shader compilation, configurable via `GPUI_FXC_PATH`).

## Build & Test Commands

Run from the **repository root** (unified workspace):

```bash
# Headless workspace tests & lints (fast, no GPU SDK required)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p jasper-core -p jasper-gpu

# Native GPU desktop shell (requires platform GPU toolchain above)
# On macOS:
# SDK_PATH=$(xcrun --show-sdk-path)
# BINDGEN_EXTRA_CLANG_ARGS="-isysroot $SDK_PATH" SDKROOT="$SDK_PATH" \
cargo clippy -p jasper-gpu --features gpui --all-targets -- -D warnings
cargo test -p jasper-gpu --features gpui --lib
cargo run -p jasper-gpu --features gpui --bin jasper-gpu -- /path/to/vault
```
