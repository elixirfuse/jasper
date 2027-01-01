// Synchronous JS fallback parser producing the exact LivePreviewDoc schema as
// crates/jasper-core/src/live_preview/ (UTF-16 offsets, identical `kind` tags).
// Used on 0ms keystrokes before Rust IPC reconciles, and in headless tests.

const HL_COLORS = [
  ["\u{1F534}", "red"],
  ["\u{1F7E0}", "orange"],
  ["\u{1F7E1}", "yellow"],
  ["\u{1F7E2}", "green"],
  ["\u{1F535}", "blue"],
  ["\u{1F7E3}", "purple"],
];

const DANGEROUS_SCHEME_RE = /^(?:javascript|vbscript|data|file):/i;
const EXTERNAL_URL_RE = /^(?:https?|mailto|tel):/i;
const CALLOUT_HEAD_RE = /^\[!([a-zA-Z0-9_-]{1,64})\]([+\-]?)(?:[ \t]+(.*))?$/;
const BARE_URL_RE = /^https?:\/\/[^\s<>"'`]+/;

function splitLines(src) {
  const lines = [];
  let pos = 0;
  const len = src.length;
  while (pos < len) {
    const start = pos;
    const nl = src.indexOf("\n", pos);
    const rawEnd = nl === -1 ? len : nl + 1;
    let end = nl === -1 ? len : nl;
    if (end > start && src.charCodeAt(end - 1) === 13) end--;
    lines.push({ start, end, rawEnd, text: src.slice(start, end) });
    pos = rawEnd;
  }
  return lines;
}

function parseFenceOpen(line) {
  const m = line.match(/^( {0,3})(`{3,}|~{3,})(.*)$/);
  if (!m) return null;
  const ch = m[2][0];
  const info = m[3].trim();
  if (ch === "`" && info.includes("`")) return null;
  const lang = info.split(/\s+/)[0] || "";
  return { ch, len: m[2].length, lang };
}

function isFenceClose(line, ch, minLen) {
  const trimmed = line.replace(/^ {0,3}/, "");
  if (trimmed.length < minLen) return false;
  let n = 0;
  while (n < trimmed.length && trimmed[n] === ch) n++;
  return n >= minLen && !trimmed.slice(n).trim();
}

function isHr(line) {
  if (/^ {4}/.test(line)) return false;
  const s = line.replace(/[ \t]/g, "");
  if (s.length < 3) return false;
  const ch = s[0];
  if (ch !== "-" && ch !== "*" && ch !== "_") return false;
  for (let i = 1; i < s.length; i++) if (s[i] !== ch) return false;
  return true;
}

function quotePrefixInfo(line) {
  let i = 0;
  let depth = 0;
  while (i < line.length) {
    let sp = 0;
    while (i + sp < line.length && line[i + sp] === " " && sp < 3) sp++;
    if (i + sp < line.length && line[i + sp] === ">") {
      depth++;
      i += sp + 1;
      if (i < line.length && line[i] === " ") i++;
    } else break;
  }
  return depth > 0 ? { depth, endRel: i } : null;
}

function splitTableRow(line, lineStart) {
  let start = 0;
  let end = line.length;
  while (start < end && (line[start] === " " || line[start] === "\t")) start++;
  while (end > start && (line[end - 1] === " " || line[end - 1] === "\t")) end--;
  if (start < end && line[start] === "|") start++;
  if (end > start && line[end - 1] === "|" && (end < 2 || line[end - 2] !== "\\")) end--;
  const cells = [];
  let cellStart = start;
  let inCode = false;
  for (let i = start; i <= end; i++) {
    let atSep = i === end;
    if (!atSep) {
      if (line[i] === "\\" && i + 1 < end) { i++; continue; }
      if (line[i] === "`") { inCode = !inCode; continue; }
      if (!inCode && line[i] === "|") atSep = true;
    }
    if (atSep) {
      const slice = line.slice(cellStart, i);
      const trimL = slice.length - slice.trimStart().length;
      const trimR = slice.length - slice.trimEnd().length;
      const from = lineStart + cellStart + trimL;
      const to = Math.max(from, lineStart + i - Math.min(trimR, i - cellStart - trimL));
      cells.push({ from, to, text: slice.trim().replace(/\\\|/g, "|") });
      cellStart = i + 1;
    }
  }
  return cells;
}

function parseTableDelim(line) {
  if (!line.includes("|") && !line.includes("-")) return null;
  const cells = splitTableRow(line, 0);
  if (!cells.length) return null;
  const aligns = [];
  for (const c of cells) {
    const t = c.text.trim();
    if (!/^:?-{1,}:?$/.test(t)) return null;
    const left = t.startsWith(":");
    const right = t.endsWith(":");
    aligns.push(left && right ? "center" : left ? "left" : right ? "right" : "none");
  }
  return aligns;
}

function parseDimSuffix(raw) {
  const idx = raw.lastIndexOf("|");
  if (idx !== -1) {
    const s = raw.slice(idx + 1).trim();
    const wh = parseWh(s);
    if (wh) return { label: raw.slice(0, idx), width: wh[0], height: wh[1] };
  }
  const wh = parseWh(raw.trim());
  if (wh) return { label: "", width: wh[0], height: wh[1] };
  return { label: raw, width: null, height: null };
}

function parseWh(s) {
  const m = s.match(/^(\d+)(?:x(\d+))?$/);
  if (!m) return null;
  return [Number(m[1]), m[2] ? Number(m[2]) : null];
}

function parseBlocks(src) {
  const lines = splitLines(src);
  const blocks = [];
  const excluded = [];
  let frontmatter = null;
  let i = 0;

  if (lines.length && /^\uFEFF?---$/.test(lines[0].text.trimEnd())) {
    for (let j = 1; j < lines.length; j++) {
      const t = lines[j].text.trimEnd();
      if (t === "---" || t === "...") {
        frontmatter = { from: 0, to: lines[j].end };
        excluded.push([0, lines[j].rawEnd]);
        i = j + 1;
        break;
      }
    }
  }

  while (i < lines.length) {
    const line = lines[i];
    const text = line.text;

    const fence = parseFenceOpen(text);
    if (fence) {
      let cIdx = -1;
      for (let j = i + 1; j < lines.length; j++) {
        if (isFenceClose(lines[j].text, fence.ch, fence.len)) { cIdx = j; break; }
      }
      if (cIdx !== -1) {
        const codeFrom = Math.min(line.rawEnd, lines[cIdx].start);
        const codeTo = cIdx > i + 1 ? lines[cIdx - 1].end : codeFrom;
        blocks.push({
          kind: "code_block",
          from: line.start,
          to: lines[cIdx].end,
          open_line_end: line.end,
          close_line_start: lines[cIdx].start,
          lang: fence.lang,
          code_from: codeFrom,
          code_to: codeTo,
          is_mermaid: fence.lang.toLowerCase() === "mermaid",
        });
        excluded.push([line.start, lines[cIdx].rawEnd]);
        i = cIdx + 1;
        continue;
      }
    }

    const trimmed = text.trim();
    if (trimmed.startsWith("$$")) {
      if (trimmed.length > 2 && trimmed.endsWith("$$")) {
        const openPos = line.start + text.indexOf("$$");
        const closePos = line.start + text.lastIndexOf("$$");
        blocks.push({ kind: "math_block", from: line.start, to: line.end, tex_from: openPos + 2, tex_to: closePos });
        excluded.push([line.start, line.rawEnd]);
        i++;
        continue;
      } else if (trimmed === "$$") {
        let cIdx = -1;
        for (let j = i + 1; j < lines.length; j++) {
          if (lines[j].text.trim() === "$$") { cIdx = j; break; }
        }
        if (cIdx !== -1) {
          const texFrom = Math.min(line.rawEnd, lines[cIdx].start);
          const texTo = cIdx > i + 1 ? lines[cIdx - 1].end : texFrom;
          blocks.push({ kind: "math_block", from: line.start, to: lines[cIdx].end, tex_from: texFrom, tex_to: texTo });
          excluded.push([line.start, lines[cIdx].rawEnd]);
          i = cIdx + 1;
          continue;
        }
      }
    }

    const hm = text.match(/^(#{1,6})([ \t]+)/);
    if (hm) {
      blocks.push({
        kind: "heading",
        from: line.start,
        to: line.end,
        marker_from: line.start,
        marker_to: line.start + hm[0].length,
        level: hm[1].length,
      });
      i++;
      continue;
    }

    if (isHr(text)) {
      blocks.push({ kind: "horizontal_rule", from: line.start, to: line.end });
      i++;
      continue;
    }

    const qp = quotePrefixInfo(text);
    if (qp) {
      let endIdx = i;
      const qLines = [{
        line_from: line.start,
        line_to: line.end,
        marker_from: line.start,
        marker_to: line.start + qp.endRel,
        depth: qp.depth,
      }];
      while (endIdx + 1 < lines.length) {
        const nq = quotePrefixInfo(lines[endIdx + 1].text);
        if (!nq) break;
        endIdx++;
        const nl = lines[endIdx];
        qLines.push({
          line_from: nl.start,
          line_to: nl.end,
          marker_from: nl.start,
          marker_to: nl.start + nq.endRel,
          depth: nq.depth,
        });
      }
      const cm = text.slice(qp.endRel).match(CALLOUT_HEAD_RE);
      if (cm) {
        const cType = cm[1].toLowerCase();
        const titleRaw = (cm[3] || "").trim();
        const title = titleRaw || (cType[0].toUpperCase() + cType.slice(1));
        blocks.push({
          kind: "callout",
          from: line.start,
          to: lines[endIdx].end,
          callout_type: cType,
          fold: cm[2] || null,
          title,
          title_from: line.start + qp.endRel,
          title_to: line.end,
          body_from: endIdx > i ? lines[i + 1].start : line.end,
          body_to: lines[endIdx].end,
        });
      } else {
        blocks.push({ kind: "blockquote", from: line.start, to: lines[endIdx].end, lines: qLines });
      }
      i = endIdx + 1;
      continue;
    }

    if (text.includes("|") && i + 1 < lines.length) {
      const aligns = parseTableDelim(lines[i + 1].text);
      if (aligns) {
        const headers = splitTableRow(text, line.start);
        if (headers.length === aligns.length && headers.length > 0) {
          const rows = [];
          let endIdx = i + 1;
          while (endIdx + 1 < lines.length) {
            const nt = lines[endIdx + 1].text;
            if (!nt.trim() || !nt.includes("|")) break;
            endIdx++;
            const nl = lines[endIdx];
            const cells = splitTableRow(nl.text, nl.start).slice(0, aligns.length);
            while (cells.length < aligns.length) cells.push({ from: nl.end, to: nl.end, text: "" });
            rows.push(cells);
          }
          blocks.push({ kind: "table", from: line.start, to: lines[endIdx].end, alignments: aligns, headers, rows });
          i = endIdx + 1;
          continue;
        }
      }
    }

    const fnm = text.match(/^\[\^([^\s\]]+)\]:/);
    if (fnm) {
      blocks.push({
        kind: "footnote_def",
        from: line.start,
        to: line.end,
        label: fnm[1],
        label_from: line.start,
        label_to: line.start + fnm[0].length,
      });
      i++;
      continue;
    }

    const lm = text.match(/^([ \t]*)([-*+]|\d{1,9}[.)])[ \t]/);
    if (lm) {
      const indentCols = lm[1].replace(/\t/g, "    ").length;
      const mFrom = line.start + lm[1].length;
      const mTo = mFrom + lm[2].length + 1;
      const isBullet = lm[2].length === 1 && "-*+".includes(lm[2]);
      const rest = text.slice(lm[0].length);
      let marker = { kind: isBullet ? "bullet" : "ordered" };
      if (isBullet && /^\[(.)\][ \t]/.test(rest)) {
        marker = { kind: "task", check_char: rest[1], check_from: mTo, check_to: mTo + 3 };
      }
      blocks.push({
        kind: "list_item",
        line_from: line.start,
        line_to: line.end,
        marker_from: mFrom,
        marker_to: mTo,
        indent: Math.min(16, Math.floor(indentCols / 2)),
        marker,
      });
    }
    i++;
  }
  return { frontmatter, blocks, excluded };
}

function findClosingBackticks(src, from, len, segEnd) {
  for (let i = from; i < segEnd && src[i] !== "\n"; i++) {
    if (src[i] === "`") {
      let run = 0;
      while (i + run < segEnd && src[i + run] === "`") run++;
      if (run === len) return i + run;
      i += run - 1;
    }
  }
  return -1;
}

function findClosingDelim(src, from, delim, segEnd) {
  let prevNl = false;
  const d0 = delim[0];
  const dLen = delim.length;
  for (let i = from; i + dLen <= segEnd; i++) {
    const ch = src[i];
    if (ch === "\n") {
      if (prevNl) return -1;
      prevNl = true;
      continue;
    }
    prevNl = false;
    if (ch === "\\" && i + 1 < segEnd) { i++; continue; }
    if (ch === "`") {
      let run = 0;
      while (i + run < segEnd && src[i + run] === "`") run++;
      const c = findClosingBackticks(src, i + run, run, segEnd);
      i = c !== -1 ? c - 1 : i + run - 1;
      continue;
    }
    if (ch === d0 && src.startsWith(delim, i)) {
      let run = 0;
      while (i + run < segEnd && src[i + run] === d0) run++;
      if (run === dLen) {
        const prev = i > 0 ? src[i - 1] : "\n";
        if (prev !== " " && prev !== "\t" && prev !== "\n") return i;
      } else {
        i += run - 1;
      }
    }
  }
  return -1;
}

function parseSegmentInlines(src, segStart, segEnd, out) {
  const consumedCloses = new Map();
  for (let i = segStart; i < segEnd; ) {
    const skip = consumedCloses.get(i);
    if (skip) {
      i += skip;
      continue;
    }
    const ch = src[i];

    if (ch === "\\" && i + 1 < segEnd && /[!"#$%&'()*+,\-./:;<=>?@[\\\]^_`{|}~]/.test(src[i + 1])) {
      out.push({ kind: "escape", from: i, to: i + 2 });
      i += 2;
      continue;
    }

    if (ch === "`") {
      let run = 0;
      while (i + run < segEnd && src[i + run] === "`") run++;
      const closeEnd = findClosingBackticks(src, i + run, run, segEnd);
      if (closeEnd !== -1) {
        out.push({ kind: "inline_code", from: i, to: closeEnd, open_len: run, close_len: run });
        i = closeEnd;
        continue;
      }
      i += run;
      continue;
    }

    if (ch === "$" && src[i + 1] !== "$" && (i === 0 || src[i - 1] !== "$")) {
      if (i + 1 < segEnd && src[i + 1] !== " " && src[i + 1] !== "\t" && src[i + 1] !== "\n") {
        let j = i + 1;
        let found = -1;
        while (j < segEnd && src[j] !== "\n") {
          if (src[j] === "\\" && j + 1 < segEnd) { j += 2; continue; }
          if (src[j] === "$") {
            if (src[j - 1] !== " " && src[j - 1] !== "\t" && src[j + 1] !== "$") found = j;
            break;
          }
          j++;
        }
        if (found !== -1) {
          out.push({ kind: "inline_math", from: i, to: found + 1, tex_from: i + 1, tex_to: found });
          i = found + 1;
          continue;
        }
      }
    }

    if (ch === "%" && src[i + 1] === "%") {
      const end = src.indexOf("%%", i + 2);
      if (end !== -1 && end + 2 <= segEnd) {
        out.push({ kind: "comment", from: i, to: end + 2 });
        i = end + 2;
        continue;
      }
    }

    const isWikiEmbed = ch === "!" && src.startsWith("[[", i + 1);
    const isWiki = ch === "[" && src[i + 1] === "[";
    if (isWikiEmbed || isWiki) {
      const pre = isWikiEmbed ? 3 : 2;
      const closeIdx = src.indexOf("]]", i + pre);
      if (closeIdx !== -1 && closeIdx + 2 <= segEnd) {
        const inner = src.slice(i + pre, closeIdx);
        if (!inner.includes("\n") && !inner.includes("[")) {
          const pipe = inner.indexOf("|");
          // In a table the separator is written `\|`.
          const beforeAlias = pipe === -1 ? inner : inner.slice(0, pipe).replace(/\\$/, "");
          const rawTarget = beforeAlias.trim();
          const invert = rawTarget.endsWith("#invert");
          const targetClean = invert ? rawTarget.slice(0, -7) : rawTarget;
          const headingOnly = targetClean.startsWith("#");
          let display = headingOnly ? targetClean.replace(/^#+/, "") : targetClean;
          let dFrom = i + pre;
          let dTo = closeIdx;
          let width = null;
          let height = null;
          if (pipe !== -1) {
            const alias = inner.slice(pipe + 1);
            const dim = parseDimSuffix(alias);
            width = dim.width;
            height = dim.height;
            if (!dim.label && width !== null) {
              dTo = i + pre + beforeAlias.length;
            } else {
              display = alias;
              dFrom = i + pre + pipe + 1;
            }
          }
          out.push({
            kind: "wikilink",
            from: i,
            to: closeIdx + 2,
            target: targetClean,
            display,
            display_from: dFrom,
            display_to: dTo,
            is_embed: isWikiEmbed,
            heading_only: headingOnly,
            width,
            height,
            invert,
          });
          i = closeIdx + 2;
          continue;
        }
      }
    }

    if (ch === "[" && src[i + 1] === "^") {
      const m = src.slice(i, segEnd).match(/^\[\^([^\s\]]+)\](?!:)/);
      if (m) {
        out.push({ kind: "footnote_ref", from: i, to: i + m[0].length, label: m[1] });
        i += m[0].length;
        continue;
      }
    }

    const isMdImg = ch === "!" && src[i + 1] === "[";
    if (isMdImg || ch === "[") {
      const lStart = i + (isMdImg ? 2 : 1);
      const bClose = src.indexOf("]", lStart);
      if (bClose !== -1 && bClose + 1 < segEnd && src[bClose + 1] === "(" && !src.slice(lStart, bClose).includes("\n")) {
        let depth = 1;
        let p = bClose + 2;
        while (p < segEnd && src[p] !== "\n" && depth > 0) {
          if (src[p] === "\\" && p + 1 < segEnd) { p += 2; continue; }
          if (src[p] === "(") depth++;
          else if (src[p] === ")") depth--;
          if (depth === 0) break;
          p++;
        }
        if (depth === 0 && p < segEnd) {
          let url = src.slice(bClose + 2, p).trim();
          if (url.startsWith("<") && url.endsWith(">")) url = url.slice(1, -1);
          if (url && !DANGEROUS_SCHEME_RE.test(url.replace(/[\u0000-\u0020]+/g, ""))) {
            const labelRaw = src.slice(lStart, bClose);
            const dim = isMdImg ? parseDimSuffix(labelRaw) : { label: labelRaw, width: null, height: null };
            out.push({
              kind: "md_link",
              from: i,
              to: p + 1,
              label_from: lStart,
              label_to: bClose,
              url,
              is_external: EXTERNAL_URL_RE.test(url),
              is_image: isMdImg,
              alt: dim.label,
              width: dim.width,
              height: dim.height,
            });
            i = p + 1;
            continue;
          }
        }
      }
    }

    if (ch === "=" && src[i + 1] === "=" && src[i + 2] !== "=") {
      const after = i + 2;
      if (after < segEnd && !/[\s]/.test(src[after])) {
        const closeIdx = findClosingDelim(src, after, "==", segEnd);
        if (closeIdx !== -1) {
          const inner = src.slice(after, closeIdx);
          let color = null;
          let colorEnd = after;
          for (const [emoji, name] of HL_COLORS) {
            if (inner.startsWith(emoji)) {
              color = name;
              colorEnd = after + emoji.length + (inner[emoji.length] === " " ? 1 : 0);
              break;
            }
          }
          out.push({ kind: "highlight", from: i, to: closeIdx + 2, open_len: 2, close_len: 2, color, color_end: colorEnd });
          consumedCloses.set(closeIdx, 2);
          i += 2;
          continue;
        }
      }
    }

    if (ch === "~" && src[i + 1] === "~" && src[i + 2] !== "~") {
      const after = i + 2;
      if (after < segEnd && src[after] !== " " && src[after] !== "\n") {
        const closeIdx = findClosingDelim(src, after, "~~", segEnd);
        if (closeIdx !== -1) {
          out.push({ kind: "strikethrough", from: i, to: closeIdx + 2, open_len: 2, close_len: 2 });
          consumedCloses.set(closeIdx, 2);
          i += 2;
          continue;
        }
      }
    }

    if (ch === "*" || ch === "_") {
      let run = 0;
      while (i + run < segEnd && src[i + run] === ch && run < 4) run++;
      const prev = i > 0 ? src[i - 1] : "";
      const next = i + run < segEnd ? src[i + run] : "";
      const canOpen = next && !/\s/.test(next) && (ch === "*" || !/[a-zA-Z0-9]/.test(prev));
      if (canOpen && run <= 3) {
        const delim = ch.repeat(run);
        const closeIdx = findClosingDelim(src, i + run, delim, segEnd);
        if (closeIdx !== -1) {
          const kind = run === 3 ? "strong_emphasis" : run === 2 ? "strong" : "emphasis";
          out.push({ kind, from: i, to: closeIdx + run, open_len: run, close_len: run });
          consumedCloses.set(closeIdx, run);
          i += run;
          continue;
        }
      }
      i += run;
      continue;
    }

    if (ch === "#") {
      // Same rule as `can_open_tag` in jasper-core's scanner.rs.
      const before = src.slice(Math.max(0, i - 3), i);
      if (!/[\p{Alphabetic}\p{N}\p{M}]$/u.test(before) && !/(?:\]\(<?|&|=["'])$/.test(before)) {
        const m = src.slice(i + 1, segEnd)
          .match(/^(?!\p{M})(?:[\p{Alphabetic}\p{N}\p{M}_\-/]|[\u200c\u200d](?=[\p{L}\p{M}\p{N}]))+/u);
        if (m && /[^\d/]/.test(m[0])) {
          out.push({ kind: "tag", from: i, to: i + 1 + m[0].length, name: m[0] });
          i += 1 + m[0].length;
          continue;
        }
      }
    }

    if (ch === "h" && (src.startsWith("https://", i) || src.startsWith("http://", i))) {
      const prev = i === segStart ? " " : src[i - 1];
      if (" \t\n([<".includes(prev)) {
        const m = src.slice(i, segEnd).match(BARE_URL_RE);
        if (m) {
          let url = m[0];
          while (url.length > 8 && ".,;:!?)".includes(url[url.length - 1])) url = url.slice(0, -1);
          out.push({ kind: "bare_url", from: i, to: i + url.length, url });
          i += url.length;
          continue;
        }
      }
    }

    const cp = src.codePointAt(i);
    i += cp > 0xffff ? 2 : 1;
  }
}

export function parseLivePreviewFallback(src) {
  if (!src) return { frontmatter: null, blocks: [], inlines: [] };
  const { frontmatter, blocks, excluded } = parseBlocks(src);
  const inlines = [];
  let cursor = 0;
  for (const [exStart, exEnd] of excluded) {
    if (cursor < exStart) parseSegmentInlines(src, cursor, exStart, inlines);
    cursor = Math.max(cursor, exEnd);
  }
  if (cursor < src.length) parseSegmentInlines(src, cursor, src.length, inlines);
  return { frontmatter, blocks, inlines };
}
