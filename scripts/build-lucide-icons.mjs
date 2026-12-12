#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const root = process.cwd();
const esmDir = path.join(root, 'node_modules/lucide/dist/esm');
const iconsDir = path.join(esmDir, 'icons');
const aliasesFile = path.join(esmDir, 'iconsAndAliases.mjs');
const outFile = path.join(root, 'src/vendor/lucide-icons.bundle.js');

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

  const out = `(function(){var i=${JSON.stringify(icons)};var a=${JSON.stringify(aliasMap)};for(var k in a){if(Object.prototype.hasOwnProperty.call(a,k)&&i[a[k]]&&!i[k])i[k]=i[a[k]];}window.__jasperLucideIcons=i;})();\n`;
  fs.writeFileSync(outFile, out, 'utf8');
  const kb = (Buffer.byteLength(out, 'utf8') / 1024).toFixed(1);
  console.log(`Wrote ${outFile} (${sortedFiles.length} icons, ${Object.keys(aliasMap).length} aliases, ${kb} KB)`);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
