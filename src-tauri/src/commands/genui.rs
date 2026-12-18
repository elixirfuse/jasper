//! Commands for ```openui note blocks (`crate::genui`). Stateless: no vault
//! access, no session. Rendering is CPU work bounded by genui's step budget,
//! so it runs off the main thread.

use crate::genui::{render_block, system_prompt, BlockRender};

use super::helpers;

/// Render one ```openui block's source text.
#[tauri::command]
pub async fn genui_render(source: String) -> BlockRender {
    helpers::blocking(move || render_block(&source)).await
}

/// The system prompt that teaches an agent Jasper's components.
#[tauri::command]
pub async fn genui_system_prompt() -> Result<String, String> {
    helpers::blocking(system_prompt).await
}
