//! ```openui note blocks (the off-by-default `genui` core plugin).
//!
//! A fenced block tagged `openui` holds an OpenUI Lang program, usually
//! written into the vault by an outside agent. `genui-lang` parses and
//! evaluates it against [`library.json`] (Jasper's component set) and returns
//! a `{ type, props }` tree that `src/js/postprocessors/genui.js` draws with
//! DOM calls only.
//!
//! The block is untrusted vault input. genui does no I/O and bounds every
//! input itself (source size, statements, nesting, evaluation steps). The
//! library is display-only on purpose: no component takes an action, a
//! binding or a tool, so a block cannot ask Jasper to do anything. A
//! `Query`/`Mutation` in the source only lists tool calls, which we drop.

use std::sync::OnceLock;

use genui_lang::{render, Library, NoHost};
use serde::Serialize;
use serde_json::Value as Json;

/// The component library: the same file drives validation and the prompt,
/// so the two cannot drift apart.
const LIBRARY_JSON: &str = include_str!("library.json");

/// Our own cap on one block, well under genui's 512 KiB: a note block is a
/// small widget, and every block costs an IPC round trip and a full parse.
pub const MAX_BLOCK_BYTES: usize = 64 * 1024;

/// Error code for a block over [`MAX_BLOCK_BYTES`]. Same code genui uses for
/// its own limits, so the frontend has one case to handle.
const LIMIT_CODE: &str = "limit-exceeded";

struct Loaded {
    lib: Library,
    spec: Json,
}

fn loaded() -> &'static Loaded {
    static LOADED: OnceLock<Loaded> = OnceLock::new();
    LOADED.get_or_init(|| {
        // Bundled at compile time and pinned by `bundled_library_loads`, so a
        // failure here is a build defect, not user input.
        let spec: Json =
            serde_json::from_str(LIBRARY_JSON).expect("genui library.json is valid JSON");
        let lib = Library::from_value(&spec).expect("genui library.json is a valid library");
        Loaded { lib, spec }
    })
}

/// What the webview gets for one block.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BlockRender {
    /// The summary tree, or `None` when nothing renders.
    pub root: Option<Json>,
    /// genui error codes (spec section 8.3), deduplicated, in order. Only the
    /// codes: `message`/`hint` are written for a model, not for the user.
    pub error_codes: Vec<String>,
}

/// Render one ```openui block. The block is complete (`final_ = true`): a
/// note is not a stream.
pub fn render_block(source: &str) -> BlockRender {
    if source.len() > MAX_BLOCK_BYTES {
        return BlockRender {
            root: None,
            error_codes: vec![LIMIT_CODE.to_owned()],
        };
    }
    let l = loaded();
    let (r, _state) = render(source, &l.lib, true, &NoHost);
    let mut error_codes: Vec<String> = Vec::new();
    for e in &r.errors {
        if !error_codes.contains(&e.code) {
            error_codes.push(e.code.clone());
        }
    }
    BlockRender {
        root: (!r.root.is_null()).then_some(r.root),
        error_codes,
    }
}

/// Jasper-specific framing for the generated prompt. genui's default preamble
/// asks for a reply that is nothing but code; here the program goes into a
/// fenced block inside a Markdown note.
const PREAMBLE: &str = "You write openui-lang, a declarative UI language, into Markdown notes in a Jasper vault. Put each program in its own fenced code block whose info string is `openui` (```openui ... ```). Jasper draws the block as native cards, tables and labels in reading view. The block is display-only: there are no buttons, inputs, actions or tool calls.";

const RULES: &[&str] = &[
    "Keep one block under 64 KiB. Write several small blocks rather than one large one.",
    "Text is plain text. Markdown inside a string is shown literally.",
    "Use NoteLink for links to other notes; there is no component for web links.",
];

const EXAMPLE: &str = r#"root = Stack([summary, tasks])
summary = Card("Sprint 14", [Stack([Metric("Done", 18), Metric("Open", 5, "2 blocked")], "row"), Progress("Complete", 78)])
tasks = Table([Col("Task", ["Parser", "Docs"]), Col("Status", [Tag("done", "green"), Tag("blocked", "red")])])"#;

/// The system prompt that teaches an agent Jasper's components.
pub fn system_prompt() -> Result<String, String> {
    let options = serde_json::json!({
        "toolCalls": false,
        "bindings": false,
        "builtinActions": [],
        "preamble": PREAMBLE,
        "examples": [EXAMPLE],
        "additionalRules": RULES,
    });
    genui_lang::system_prompt(&loaded().spec, &options).map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
