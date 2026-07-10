/* ═══════════════════════════════════════════════════
   JASPER UI — templates.js
   Template insertion system. Lists .md files in the configured
   template folder via the backend, reads and expands the selected
   template ({{title}}/{{date}}/{{time}} substitution), and inserts
   the result into the CodeMirror 6 editor.

   Mirrors Obsidian's built-in template engine (QD substitution,
   EH-0020) plus Templater-community-plugin–compatible features
   (configurable date/time formats, frontmatter-aware insertion).
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Template picker modal ──────────────────────────────

async function openTemplatePicker() {
  const activeLeaf = _activeLeaf();
  const activeTab = activeLeaf ? activeLeaf.tabs.find(t => t.id === activeLeaf.activeTabId) : null;
  if (!activeTab || activeTab.type !== 'editor' || !activeTab.path) {
    showToast(I18n.t('toast.open_note_for_template') || 'Open a note first to insert a template');
    return;
  }

  let templates;
  try {
    templates = await api.listTemplateFiles();
  } catch (err) {
    showToast(`Template list failed: ${err && (err.message || err.code) || err}`);
    return;
  }

  if (!templates || templates.length === 0) {
    showToast(I18n.t('toast.no_templates_found') || 'No template files found in the template folder');
    return;
  }

  _showTemplatePickerModal(templates, activeTab, activeLeaf);
}

function _showTemplatePickerModal(templates, activeTab, activeLeaf) {
  // Remove any existing picker
  const existing = document.querySelector('.template-picker-overlay');
  if (existing) existing.remove();

  const overlay = document.createElement('div');
  overlay.className = 'modal-overlay template-picker-overlay';
  overlay.setAttribute('role', 'dialog');
  overlay.setAttribute('aria-modal', 'true');
  overlay.setAttribute('aria-label', I18n.t('dialog.insert_template_title') || 'Insert template');

  const items = templates.map((t, i) =>
    `<button class="template-item" data-index="${i}">${_escapeHtml(t.name)}</button>`
  ).join('\n');

  overlay.innerHTML = `
    <div class="template-picker-modal">
      <h3 data-i18n-text="dialog.insert_template_title">Insert template</h3>
      <div class="template-picker-list">${items}</div>
      <div class="template-picker-actions">
        <button class="settings-btn" data-action="cancel-template-picker" data-i18n-text="generic.cancel">Cancel</button>
      </div>
    </div>
  `;

  document.body.appendChild(overlay);

  // Event listeners
  overlay.addEventListener('click', e => {
    if (e.target === overlay) _closeTemplatePicker();
  });

  overlay.querySelector('[data-action="cancel-template-picker"]').addEventListener('click', () => {
    _closeTemplatePicker();
  });

  for (const btn of overlay.querySelectorAll('.template-item')) {
    btn.addEventListener('click', () => {
      const idx = parseInt(btn.dataset.index, 10);
      if (idx >= 0 && idx < templates.length) {
        _closeTemplatePicker();
        _insertTemplate(templates[idx].path, activeTab, activeLeaf);
      }
    });
  }
}

function _closeTemplatePicker() {
  const overlay = document.querySelector('.template-picker-overlay');
  if (overlay) overlay.remove();
}

// ── Insert into CM6 editor ─────────────────────────────

async function _insertTemplate(templatePath, activeTab, activeLeaf) {
  if (!activeLeaf) return;

  // Determine the title for {{title}} substitution (basename without .md).
  const title = (activeTab.title || '').replace(/\.md$/, '') || 'Untitled';

  // Check if the cursor is at the very beginning of the document.
  const handle = getEditorHandle(activeLeaf.id);
  let atCursorStart = false;
  if (handle && handle._view) {
    const view = handle._view();
    if (view) {
      const sel = view.state.selection.main;
      atCursorStart = (sel.from === 0 && sel.to === 0);
    }
  }

  let expansion;
  try {
    expansion = await api.expandTemplate(templatePath, title, atCursorStart);
  } catch (err) {
    showToast(`Template error: ${err && (err.message || err.code) || err}`);
    return;
  }

  if (!handle || !handle._view) {
    // No live CM6 editor — fall back to reading-view insertion (shouldn't
    // normally happen since we guard for editor tabs above).
    showToast(I18n.t('toast.insert_template_failed') || 'Could not insert template');
    return;
  }

  const view = handle._view();
  if (!view || !view.dom || !view.dom.isConnected) {
    showToast(I18n.t('toast.insert_template_failed') || 'Editor no longer active');
    return;
  }

  try {
    if (atCursorStart) {
      // Replace entire document.
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: expansion.body },
      });
    } else {
      // Insert body at cursor position.
      const sel = view.state.selection.main;
      view.dispatch({
        changes: { from: sel.from, to: sel.to, insert: expansion.body },
        selection: { anchor: sel.from + expansion.body.length },
      });
    }
  } catch (e) {
    showToast(`Template insertion failed: ${e.message || e}`);
    return;
  }

  // If the template had frontmatter and we're not at cursor start, merge
  // the frontmatter entries into the active tab's metadata.
  if (!atCursorStart && expansion.frontmatter && expansion.frontmatter.length > 0) {
    _mergeTemplateFrontmatter(expansion.frontmatter, activeTab, activeLeaf);
  }

  showToast(I18n.t('toast.template_inserted') || 'Template inserted');
}

// ── Frontmatter merge helper ───────────────────────────
// Merges template frontmatter entries into the active note's metadata.
// New keys are set; existing keys are left untouched (template values are
// defaults, not overrides). The properties panel is refreshed after the
// merge is written to disk.

async function _mergeTemplateFrontmatter(entries, activeTab, activeLeaf) {
  if (!activeTab.path) return;

  let meta;
  try {
    meta = await api.getFileMetadata(activeTab.path);
  } catch (_) {
    return; // If metadata can't be read, skip the merge silently.
  }

  const existing = (meta && meta.frontmatter) || {};
  let changed = false;

  for (const entry of entries) {
    // Don't overwrite existing keys — template provides defaults.
    if (!(entry.key in existing)) {
      existing[entry.key] = entry.value;
      changed = true;
    }
  }

  if (!changed) return;

  // Reconstruct the note content with updated frontmatter.
  // Read the current on-disk content (the editor buffer may have unsaved
  // changes, but frontmatter should match disk since we only merge new keys).
  let raw;
  try {
    raw = await api.readFile(activeTab.path);
  } catch (_) {
    return;
  }

  const updated = _injectFrontmatterIntoContent(raw, existing);
  if (!updated) return;

  // Write the updated content back and refresh the editor buffer.
  try {
    await api.writeFile(activeTab.path, updated);
  } catch (err) {
    // Non-fatal: template body was already inserted.
    console.warn('[templates] Failed to write merged frontmatter:', err);
    return;
  }

  // Reload the editor buffer so the frontmatter change is visible.
  if (activeTab.id === activeLeaf.activeTabId) {
    activeTab.content = updated;
    activeTab.dirty = false;
    const handle = getEditorHandle(activeLeaf.id);
    if (handle) handle.setDoc(updated);
  }

  // Refresh the properties panel.
  if (typeof renderPropertiesPanel === 'function') {
    renderPropertiesPanel(activeLeaf.id);
  }
}

/// Inject frontmatter key-value pairs into a note's raw markdown content.
/// If the note already has a frontmatter block, merge new keys into it.
/// If it doesn't, prepend one. Returns the updated content or null if
/// nothing changed.
function _injectFrontmatterIntoContent(content, frontmatter) {
  const entries = Object.entries(frontmatter);
  if (entries.length === 0) return null;

  // Check for existing frontmatter block.
  const lines = content.split('\n');
  if (lines[0] && lines[0].trim() === '---') {
    // Find closing ---.
    let endLine = -1;
    for (let i = 1; i < lines.length; i++) {
      if (lines[i].trim() === '---') { endLine = i; break; }
    }
    if (endLine !== -1) {
      // Merge new keys before the closing ---.
      const existingKeys = new Set();
      for (let i = 1; i < endLine; i++) {
        const colon = lines[i].indexOf(':');
        if (colon > 0) existingKeys.add(lines[i].slice(0, colon).trim().toLowerCase());
      }
      const newLines = [];
      for (const [k, v] of entries) {
        if (!existingKeys.has(k.toLowerCase())) {
          newLines.push(`${k}: ${_quoteIfNeeded(v)}`);
        }
      }
      if (newLines.length === 0) return null;
      const before = lines.slice(0, endLine);
      const after = lines.slice(endLine);
      return [...before, ...newLines, ...after].join('\n');
    }
  }

  // No existing frontmatter — prepend a new block.
  const fmLines = ['---'];
  for (const [k, v] of entries) {
    fmLines.push(`${k}: ${_quoteIfNeeded(v)}`);
  }
  fmLines.push('---', '');
  return fmLines.join('\n') + content;
}

/// Quote a value if it contains characters that need quoting in YAML.
function _quoteIfNeeded(val) {
  if (/[:\n\r\[\]{}#&*!|>'"%@`,\\]/.test(val) || val.startsWith(' ') || val.endsWith(' ')) {
    // Escape double quotes inside the value.
    const escaped = val.replace(/\\/g, '\\\\').replace(/"/g, '\\"');
    return `"${escaped}"`;
  }
  return val;
}
