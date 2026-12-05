//! Native GPU desktop launcher for Jasper.

#![forbid(unsafe_code)]

use std::path::PathBuf;

fn main() {
    let initial_path = std::env::args_os().nth(1).map(PathBuf::from);
    jasper_gpu::gpui_app::run_native_app(initial_path);
}
