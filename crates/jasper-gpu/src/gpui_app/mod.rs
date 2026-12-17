//! Feature-gated (`--features gpui`) native GPU desktop shell powered by GPUI.
//!
//! Renders `DocumentIr` directly to Metal (macOS), Vulkan (Linux/FreeBSD), or
//! Direct3D 11 + DirectComposition (Windows) without HTML, CSS, DOM, or a WebView.

mod chrome;
mod navigation;
mod render_blocks;
mod render_inlines;
mod view;

use std::path::{Path, PathBuf};

use gpui::{
    px, size, App, AppContext as _, AsyncApp, Bounds, TitlebarOptions, WindowAppearance,
    WindowBounds, WindowOptions,
};
use jasper_core::security::FileNode;
use jasper_core::vault_io::{read_file_at, read_tree};

use crate::appearance::VaultAppearance;
use crate::theme::Rgba;

pub use view::JasperGpuView;

pub(super) struct SampleNote {
    pub path: &'static str,
    pub title: &'static str,
    pub body: &'static str,
}

const SAMPLE_WELCOME: &str = "\
---
title: Native GPU Shell
status: prototype
---
# Jasper Native GPU Shell

Built directly on **GPUI** with `#![forbid(unsafe_code)]`, zero DOM, and zero JS eval.

> [!tip] Speed + Visibility + Security
> Renders typed `DocumentIr` blocks within an **8.33 ms (120 Hz)** budget using WCAG-verified tokens and ==🟡 zero-HTML== pipelines.

- [x] Chunked UTF-8 line index & revision-cached IR
- [x] Strict URI policy: [Obsidian](https://obsidian.md), [Custom Scheme](obsidian://open?vault=demo), vs [Blocked](javascript:alert(1))
- [x] Virtualized `list()` + `InteractiveText` shaping (no flex-div word gaps)

```rust
let ir = jasper_gpu::markdown::parse_document(&buffer);
```

See [[Viewport Culling]] #jasper #native-gpu
";

const SAMPLE_BENCH: &str = "\
# Viewport Culling Demo

Only visible blocks enter the GPU layout & shaping pipeline via GPUI `list()`.

> Security boundary: `LinkPolicy::classify()` rejects obfuscated URIs (like `java\\tscript:` or BiDi overrides) before any action.

1. Theme palettes guarantee >= 4.5:1 AA contrast across `bg`, `sidebar`, and `panel` (`ContrastMode::High` >= 7.0:1 AAA).
2. Ring telemetry measures CPU-side render-to-prepaint (`layout_us`), prepaint-to-paint (`paint_us`, not GPU time), paint-to-paint `interval_us` (a GPU/vsync backpressure proxy), and visible line counts across 120 frames.
3. Click **Open Vault...** in the sidebar to browse any real Jasper/Obsidian vault on disk.

Return to [[Native GPU]] #performance #visibility
";

pub(super) const SAMPLES: &[SampleNote] = &[
    SampleNote {
        path: "Architecture/Native GPU.md",
        title: "Native GPU.md",
        body: SAMPLE_WELCOME,
    },
    SampleNote {
        path: "Notes/Viewport Culling.md",
        title: "Viewport Culling.md",
        body: SAMPLE_BENCH,
    },
];

pub(super) fn c(rgba: Rgba) -> gpui::Rgba {
    gpui::rgba(rgba.to_u32_rgba())
}

/// Result of walking a vault on the background executor.
pub(super) struct VaultListing {
    pub root: PathBuf,
    /// Markdown notes only (sidebar).
    pub notes: Vec<FileNode>,
    /// `.jasper/appearance.json` + `app.json` (accent, font size), validated.
    pub appearance: VaultAppearance,
    /// Every file's vault-relative path (link and embed resolution).
    pub all_paths: Vec<String>,
}

pub(super) fn load_vault_notes(root: &Path) -> Result<VaultListing, String> {
    let canonical = root
        .canonicalize()
        .map_err(|e| format!("failed to resolve vault path: {e}"))?;
    let nodes = read_tree(&canonical).map_err(|e| e.to_string())?;
    let files: Vec<FileNode> = nodes.into_iter().filter(|n| n.kind == "file").collect();
    let all_paths = files.iter().map(|n| n.rel_path.clone()).collect();
    let notes = files
        .into_iter()
        .filter(|n| n.rel_path.to_ascii_lowercase().ends_with(".md"))
        .collect();
    let appearance = crate::appearance::load_vault(&canonical);
    Ok(VaultListing {
        root: canonical,
        notes,
        all_paths,
        appearance,
    })
}

pub(super) fn load_vault_file(root: &Path, rel: &str) -> Result<String, String> {
    read_file_at(root, rel).map_err(|e| e.to_string())
}

pub fn run_native_app(initial_path: Option<PathBuf>) {
    let app = gpui_platform::application();
    app.on_open_urls(|urls| {
        for url in urls {
            eprintln!("[jasper-gpu] received open URL: {url}");
        }
    });

    app.run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1160.0), px(760.0)), cx);
        let init_path = initial_path.clone();
        let open = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Jasper (Native GPU)".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                let system_dark = matches!(
                    window.appearance(),
                    WindowAppearance::Dark | WindowAppearance::VibrantDark
                );
                cx.new(|cx| {
                    let mut view = JasperGpuView::new();
                    view.load_global_appearance(system_dark, cx);
                    if let Some(path) = init_path {
                        view.open_path_on_disk(path, cx);
                    }
                    view
                })
            },
        );
        // gpui 0.3 opens the window from a task. Quit when it fails rather
        // than leave a windowless process running (0.2 panicked here).
        cx.spawn(async move |cx: &mut AsyncApp| {
            if let Err(e) = open.await {
                eprintln!("[jasper-gpu] failed to open GPUI window: {e:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
}
