//! Turn the import modal's options into engine [`ImportOptions`].
//!
//! Everything here is untrusted webview input: format options are checked
//! against the engine's declared spec, folders must be vault-relative with
//! no hidden component, and templates are length-capped. API tokens never
//! come from JS; the host looks them up and injects them here.

use jasper_import::{
    spec_for, validate_format_options, DuplicateHandling, FormatId, ImportOptions,
};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::VaultError;

/// Longest note or title template accepted from the UI.
pub const MAX_TEMPLATE_LEN: usize = 16 * 1024;

/// Options as the import modal sends them.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunOptions {
    #[serde(default)]
    pub output_folder: String,
    #[serde(default)]
    pub duplicates: DuplicateHandling,
    #[serde(default)]
    pub note_template: Option<String>,
    #[serde(default)]
    pub title_template: Option<String>,
    #[serde(default)]
    pub attachments_subfolder: Option<String>,
    /// Flat map of the format's own options (dotted keys for nested ones).
    #[serde(default)]
    pub format_options: Map<String, Value>,
}

/// Keychain name holding an API format's token.
pub fn token_name(fmt: FormatId) -> String {
    format!("import.{}.token", fmt.id())
}

/// Validate the user's output folder: vault-relative, no hidden component.
pub fn output_folder(raw: &str) -> Result<String, VaultError> {
    let out = raw.trim().trim_matches('/');
    if out.is_empty() {
        return Ok(String::new());
    }
    jasper_core::security::validate_vault_rel_path(out)?;
    if out.split('/').any(|c| c.starts_with('.')) {
        return Err(VaultError::InvalidPath(
            "output folder cannot be hidden".into(),
        ));
    }
    Ok(out.to_owned())
}

/// The attachments folder follows the output-folder rule. Notion also
/// accepts its `./` and `./sub` forms (attachments beside each note).
fn attachments_subfolder(raw: Option<&str>) -> Result<Option<String>, VaultError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if let Some(rest) = raw.strip_prefix("./") {
        let rest = output_folder(rest)?;
        return Ok(Some(format!("./{rest}")));
    }
    let out = output_folder(raw)?;
    Ok((!out.is_empty()).then_some(out))
}

fn template(raw: Option<String>, what: &str) -> Result<Option<String>, VaultError> {
    match raw {
        Some(t) if t.len() > MAX_TEMPLATE_LEN => Err(VaultError::InvalidPath(format!(
            "{what} is longer than {MAX_TEMPLATE_LEN} bytes"
        ))),
        Some(t) if t.trim().is_empty() => Ok(None),
        other => Ok(other),
    }
}

/// Build engine options for `fmt`. Shared fields a format does not honor
/// are dropped rather than rejected, so switching formats in the modal
/// never strands a stale value. `token` is the keychain value for API
/// formats (`None` when unset, which the engine reports as missing).
pub fn build_options(
    fmt: FormatId,
    run: RunOptions,
    token: Option<String>,
) -> Result<ImportOptions, VaultError> {
    let spec = spec_for(fmt);
    let mut nested =
        validate_format_options(fmt, &run.format_options).map_err(VaultError::InvalidPath)?;
    if spec.requires_token {
        if let Some(token) = token {
            nested.insert("token".into(), Value::String(token));
        }
    }
    let mut format_options = Map::new();
    if !nested.is_empty() {
        format_options.insert(spec.options_key.to_string(), Value::Object(nested));
    }
    let note_template = template(run.note_template, "note template")?;
    let title_template = template(run.title_template, "title template")?;
    let attachments = attachments_subfolder(run.attachments_subfolder.as_deref())?;
    Ok(ImportOptions {
        output_folder: output_folder(&run.output_folder)?,
        duplicates: run.duplicates,
        note_template: note_template.filter(|_| spec.shared.note_template),
        title_template: title_template.filter(|_| spec.shared.title_template),
        attachments_subfolder: attachments.filter(|_| spec.shared.attachments_subfolder),
        format_options,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(v: Value) -> RunOptions {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn output_folder_rejects_escape_and_hidden() {
        assert_eq!(output_folder("  /Imports/Bear/ ").unwrap(), "Imports/Bear");
        assert_eq!(output_folder("").unwrap(), "");
        assert!(output_folder("../x").is_err());
        assert!(output_folder(".jasper/plugins").is_err());
        assert!(output_folder("a/.git").is_err());
    }

    #[test]
    fn nests_under_the_engine_key_not_the_format_id() {
        let o = build_options(
            FormatId::EvernoteEnex,
            run(json!({"formatOptions": {"skipWebClips": true, "nestedTags.replaceSpaceWith": "_"}})),
            None,
        )
        .unwrap();
        assert_eq!(
            Value::Object(o.format_options),
            json!({"evernote": {"skipWebClips": true, "nestedTags": {"replaceSpaceWith": "_"}}})
        );
        let o = build_options(
            FormatId::KeepJson,
            run(json!({"formatOptions": {"importTrashed": true}})),
            None,
        )
        .unwrap();
        assert!(o.format_options.contains_key("keep"));
    }

    #[test]
    fn rejects_bad_input() {
        let bad = [
            json!({"formatOptions": {"unknown": 1}}),
            json!({"formatOptions": {"skipWebClips": "yes"}}),
            json!({"attachmentsSubfolder": "../out"}),
            json!({"attachmentsSubfolder": ".jasper/plugins"}),
            json!({"attachmentsSubfolder": "./.hidden"}),
            json!({"noteTemplate": "x".repeat(MAX_TEMPLATE_LEN + 1)}),
            // A token is host-injected only.
            json!({"formatOptions": {"token": "from-js"}}),
        ];
        for v in bad {
            assert!(
                build_options(FormatId::EvernoteEnex, run(v.clone()), None).is_err(),
                "{v}"
            );
        }
    }

    #[test]
    fn drops_shared_fields_the_format_ignores() {
        let v = json!({
            "noteTemplate": "{{content}}",
            "titleTemplate": "{{title}}",
            "attachmentsSubfolder": "Media",
        });
        let keep = build_options(FormatId::KeepJson, run(v.clone()), None).unwrap();
        assert_eq!(keep.note_template.as_deref(), Some("{{content}}"));
        assert!(keep.title_template.is_none() && keep.attachments_subfolder.is_none());
        let apple = build_options(FormatId::AppleNotes, run(v), None).unwrap();
        assert_eq!(apple.title_template.as_deref(), Some("{{title}}"));
        assert_eq!(apple.attachments_subfolder.as_deref(), Some("Media"));
    }

    #[test]
    fn notion_relative_attachment_form_is_kept() {
        let o = build_options(
            FormatId::Notion,
            run(json!({"attachmentsSubfolder": "./files"})),
            None,
        )
        .unwrap();
        assert_eq!(o.attachments_subfolder.as_deref(), Some("./files"));
    }

    #[test]
    fn token_is_injected_only_for_api_formats() {
        let o = build_options(
            FormatId::NotionApi,
            RunOptions::default(),
            Some("t0k".into()),
        )
        .unwrap();
        assert_eq!(o.format_options["notion-api"]["token"], "t0k");
        let o = build_options(FormatId::Bear, RunOptions::default(), Some("t0k".into())).unwrap();
        assert!(o.format_options.is_empty());
    }
}
