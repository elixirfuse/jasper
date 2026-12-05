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

  // Only replace the whole document when it is EMPTY (new/blank note): the
  // template's frontmatter then stays inline. Gating on cursor-at-0 instead
  // would wipe an existing note whenever its cursor happened to sit at the top.
  const handle = getEditorHandle(activeLeaf.id);
  let atCursorStart = false;
  if (handle && handle._view) {
    const view = handle._view();
    if (view) {
      atCursorStart = (view.state.doc.length === 0);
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
// Merges template frontmatter entries into the active note. New keys are added;
// existing keys are left untouched (template values are defaults, not
// overrides). Operates on the LIVE editor buffer — never re-reads disk, which
// is stale until the debounced autosave runs and would otherwise clobber the
// body we just inserted. _injectFrontmatterIntoContent already skips keys the
// buffer's frontmatter already has, so the merge is additive-only.

function _mergeTemplateFrontmatter(entries, activeTab, activeLeaf) {
  if (!activeTab.path) return;

  const handle = getEditorHandle(activeLeaf.id);
  if (!handle || !handle._view) return;
  const view = handle._view();
  if (!view || !view.dom || !view.dom.isConnected) return;

  const fm = {};
  for (const entry of entries) fm[entry.key] = entry.value;

  const current = view.state.doc.toString();
  const updated = _injectFrontmatterIntoContent(current, fm);
  if (!updated) return; // no new keys to add

  // Dispatch as a normal editor edit so the frontmatter is added on top of the
  // inserted body and the change flows through the standard dirty→autosave
  // path. Shift the cursor by the number of characters prepended.
  const sel = view.state.selection.main;
  const delta = updated.length - current.length;
  view.dispatch({
    changes: { from: 0, to: view.state.doc.length, insert: updated },
    selection: { anchor: Math.min(Math.max(sel.anchor + delta, 0), updated.length) },
  });
  activeTab.content = updated;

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

// ── Default template for new notes (Obsidian 1.16 parity) ──────────────
// `new_note_template` (per-vault app.json, validated in vault_config.rs as ""
// or a vault-relative .md path) is expanded into BLANK new notes only:
// createUntitledNote / confirmNewNote (modals_note.js). Daily notes, note
// composer extracts, deep links, and programmatic creates (attachments, base,
// canvas) never call this.

// Resolve `{ content, warning }` for a new note titled `title`. content is ''
// when none is configured. A missing/unreadable template is non-blocking: the
// caller still creates a blank note and toasts `warning` AFTER its own
// "Created" toast (which would otherwise overwrite it).
async function _newNoteTemplateContent(title) {
  const cfg = (typeof state !== 'undefined' && state && state.vaultConfig) || null;
  const tpl = cfg && typeof cfg.new_note_template === 'string' ? cfg.new_note_template : '';
  if (!tpl) return { content: '', warning: null };
  try {
    // atCursorStart=true: whole-document expansion, frontmatter kept inline.
    const exp = await api.expandTemplate(tpl, title || 'Untitled', true);
    return { content: exp && typeof exp.body === 'string' ? exp.body : '', warning: null };
  } catch (_) {
    return { content: '', warning: I18n.t('toast.new_note_template_missing', { path: tpl }) };
  }
}

// Fill the Settings -> Files "Default template for new notes" picker from the
// configured template folder. A saved value no longer present in the folder is
// kept as an extra option so opening Settings never silently clears it.
async function _populateNewNoteTemplateSelect(current) {
  const sel = document.getElementById('new-note-template-select');
  if (!sel) return;
  let templates = [];
  try { templates = (await api.listTemplateFiles()) || []; } catch (_) { templates = []; }
  const opts = [`<option value="" data-i18n-text="settings.files.new_note_template_none">None</option>`];
  const paths = new Set();
  for (const t of templates) {
    paths.add(t.path);
    opts.push(`<option value="${_escapeHtml(t.path)}">${_escapeHtml(t.name)}</option>`);
  }
  if (current && !paths.has(current)) {
    opts.push(`<option value="${_escapeHtml(current)}">${_escapeHtml(current)}</option>`);
  }
  sel.innerHTML = opts.join('');
  if (typeof translateDOMTree === 'function') translateDOMTree(sel);
  sel.value = current || '';
}
