#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const root = process.cwd();
function resolveLucideEsmDir() {
  const candidates = [path.join(root, 'node_modules/lucide/dist/esm')];
  if (process.env.NODE_PATH) {
    for (const dir of process.env.NODE_PATH.split(path.delimiter)) {
      if (dir) candidates.push(path.join(dir, 'lucide/dist/esm'));
    }
  }
  for (const dir of candidates) {
    if (fs.existsSync(dir)) return dir;
  }
  throw new Error(`Could not locate lucide/dist/esm in: ${candidates.join(', ')}`);
}

const esmDir = resolveLucideEsmDir();
const iconsDir = path.join(esmDir, 'icons');
const aliasesFile = path.join(esmDir, 'iconsAndAliases.mjs');
const outFile = path.join(root, 'src/vendor/lucide-icons.bundle.js');
const coreOutFile = path.join(root, 'src/vendor/lucide-icons-core.bundle.js');

// Icons needed synchronously on boot by core UI (callouts, reading/live-preview,
// properties panel, built-in Obsidian UI shims) and every _LEGACY_ICONS target.
const CORE_ICON_NAMES = [
  // Callouts, reading view & live preview
  'pencil', 'clipboard-list', 'info', 'circle-check', 'flame', 'check',
  'circle-help', 'triangle-alert', 'x', 'zap', 'bug', 'list', 'quote',
  'chevron-down', 'maximize-2',
  // Properties panel
  'text', 'binary', 'square-check', 'calendar', 'clock', 'tags', 'forward', 'paintbrush',
  // Built-in Obsidian UI shims
  'settings', 'plus', 'chevron-right', 'layout', 'file',
  // _LEGACY_ICONS targets (src/js/obsidian/ui.js)
  'dices', 'files', 'clipboard-paste', 'calendar-check', 'circle-check-big',
  'square-x', 'file-input', 'search', 'list-ordered', 'code', 'link', 'image',
  'bold', 'italic', 'strikethrough', 'heading', 'circle-question-mark', 'repeat',
  'external-link', 'vault', 'separator-vertical', 'separator-horizontal',
  'arrow-left', 'arrow-right', 'chevron-up', 'arrow-up', 'arrow-down', 'keyboard',
  'file-audio', 'file-image', 'file-text', 'file-plus', 'mic', 'send',
  'rotate-ccw', 'layers', 'archive', 'menu', 'ellipsis-vertical', 'ellipsis',
  'corner-down-left', 'download', 'trash', 'align-left', 'tag', 'hash', 'percent',
  'git-fork', 'star', 'unlink', 'minimize', 'chevrons-up-down', 'columns-2', 'globe',
];

function pascalToKebab(name) {
  return name
    .replace(/([a-z0-9])([A-Z])/g, '$1-$2')
    .replace(/([A-Z])([A-Z][a-z])/g, '$1-$2')
    .replace(/([a-zA-Z])([0-9])/g, '$1-$2')
    .replace(/([0-9])([a-zA-Z])/g, '$1-$2')
    .toLowerCase();
}

function escapeAttr(val) {
  return String(val)
    .replace(/&/g, '&amp;')
    .replace(/"/g, '&quot;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;');
}

function nodesToInnerSvg(nodes) {
  return nodes
    .map(([tag, attrs]) => {
      const attrStr = Object.entries(attrs || {})
        .filter(([k]) => k !== 'key')
        .map(([k, v]) => `${k}="${escapeAttr(v)}"`)
        .join(' ');
      return attrStr ? `<${tag} ${attrStr}/>` : `<${tag}/>`;
    })
    .join('');
}

// Common Obsidian/Lucide v0 -> Lucide v1 renames so older plugins render properly.
const LEGACY_ALIASES = {
  'alert-circle': 'circle-alert',
  'alert-octagon': 'octagon-alert',
  'alert-triangle': 'triangle-alert',
  'check-circle': 'circle-check',
  'check-circle-2': 'circle-check-big',
  'check-square': 'square-check',
  'chevron-down-circle': 'circle-chevron-down',
  'chevron-up-circle': 'circle-chevron-up',
  'edit': 'square-pen',
  'edit-2': 'pen',
  'edit-3': 'pen-line',
  'file-edit': 'file-pen',
  'help-circle': 'circle-question-mark',
  'home': 'house',
  'loader-2': 'loader-circle',
  'minus-circle': 'circle-minus',
  'more-horizontal': 'ellipsis',
  'more-vertical': 'ellipsis-vertical',
  'plus-circle': 'circle-plus',
  'plus-square': 'square-plus',
  'slash': 'ban',
  'trash-2': 'trash',
  'x-circle': 'circle-x',
  'x-square': 'square-x',
};

async function main() {
  const src = fs.readFileSync(aliasesFile, 'utf8');
  const exportRe = /export\s*\{([^}]+)\}\s*from\s*'\.\/icons\/([^']+)\.mjs';/g;

  const fileNames = new Set();
  const aliasPairs = [];
  for (const m of src.matchAll(exportRe)) {
    const fileBase = m[2];
    fileNames.add(fileBase);
    for (const part of m[1].split(',')) {
      const asMatch = part.match(/default\s+as\s+(\w+)/);
      if (asMatch) {
        const kebab = pascalToKebab(asMatch[1]);
        if (kebab !== fileBase) aliasPairs.push([kebab, fileBase]);
      }
    }
  }

  // Also include any .mjs files directly in iconsDir not listed in iconsAndAliases.mjs.
  for (const entry of fs.readdirSync(iconsDir)) {
    if (entry.endsWith('.mjs')) {
      fileNames.add(entry.slice(0, -4));
    }
  }

  const icons = Object.create(null);
  const sortedFiles = [...fileNames].sort();
  for (const name of sortedFiles) {
    const modPath = path.join(iconsDir, `${name}.mjs`);
    if (!fs.existsSync(modPath)) continue;
    const mod = await import(pathToFileURL(modPath).href);
    if (Array.isArray(mod.default)) {
      icons[name] = nodesToInnerSvg(mod.default);
    }
  }

  // Emit compact IIFE that assigns aliases at runtime so strings aren't duplicated.
  const aliasMap = Object.create(null);
  for (const [alias, target] of aliasPairs) {
    if (icons[target] && !icons[alias]) aliasMap[alias] = target;
  }
  for (const [legacy, target] of Object.entries(LEGACY_ALIASES)) {
    if (icons[target] && !icons[legacy]) aliasMap[legacy] = target;
  }

  const out = `(function(){var i=${JSON.stringify(icons)};var a=${JSON.stringify(aliasMap)};for(var k in a){if(Object.prototype.hasOwnProperty.call(a,k)&&i[a[k]]&&!i[k])i[k]=i[a[k]];}window.__jasperLucideIcons=i;window.__jasperLucideFull=true;})();\n`;
  fs.writeFileSync(outFile, out, 'utf8');
  const kb = (Buffer.byteLength(out, 'utf8') / 1024).toFixed(1);
  console.log(`Wrote ${outFile} (${sortedFiles.length} icons, ${Object.keys(aliasMap).length} aliases, ${kb} KB)`);

  // Build compact core subset: resolve every requested name through aliasMap
  // so renamed Lucide v1 icons include their backing SVG, and keep any alias
  // pointing at a core backing icon.
  const coreKeys = new Set();
  for (const name of CORE_ICON_NAMES) {
    if (icons[name]) coreKeys.add(name);
    else if (aliasMap[name] && icons[aliasMap[name]]) coreKeys.add(aliasMap[name]);
  }
  const coreIcons = Object.create(null);
  for (const name of [...coreKeys].sort()) {
    coreIcons[name] = icons[name];
  }
  const coreAliases = Object.create(null);
  for (const [alias, target] of Object.entries(aliasMap)) {
    if (coreKeys.has(target)) coreAliases[alias] = target;
  }
  const coreOut = `(function(){if(window.__jasperLucideFull)return;var i=${JSON.stringify(coreIcons)};var a=${JSON.stringify(coreAliases)};for(var k in a){if(Object.prototype.hasOwnProperty.call(a,k)&&i[a[k]]&&!i[k])i[k]=i[a[k]];}window.__jasperLucideIcons=i;window.__jasperLucideFull=false;})();\n`;
  fs.writeFileSync(coreOutFile, coreOut, 'utf8');
  const coreKb = (Buffer.byteLength(coreOut, 'utf8') / 1024).toFixed(1);
  console.log(`Wrote ${coreOutFile} (${Object.keys(coreIcons).length} icons, ${Object.keys(coreAliases).length} aliases, ${coreKb} KB)`);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
