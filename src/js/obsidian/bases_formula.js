/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/bases_formula.js
   The filter and formula language of .base files, for plugin views
   (bases_host.js). Jasper's own table asks Rust (query_base), which knows a
   smaller language and sends text; plugin views need Obsidian's values.
   Loads after bases_values.js.

   A .base file is untrusted (synced vaults): the text is interpreted here,
   never handed to eval, and every run has a time, step and size limit.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _FORMULA_MAX_LENGTH = 10000;
const _FORMULA_MAX_DEPTH = 100;
const _FORMULA_MAX_STEPS = 20_000_000;
const _FORMULA_MAX_MS = 3000; // the filters, and later one value
const _FORMULA_MAX_TOTAL_MS = 10_000; // all values a drawn view asks for
const _FORMULA_MAX_SIZE = 100_000; // characters of a text, items of a list
const _REGEX_MAX_INPUT = 500;
const _REGEX_MAX_WORK = 50_000_000; // ways to match: a few tenths of a second

// ── Reading ───────────────────────────────────────────────────────────

const _FORMULA_TOKEN = /\s*(?:(\d+(?:\.\d+)?)|("(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*')|([\p{L}_$][\p{L}\p{M}\p{N}_$]*)|(==|!=|>=|<=|&&|\|\||[-+*/%<>!().,[\]]))/uy;
const _FORMULA_REGEX = /\s*\/((?:[^/\\\n[]|\\.|\[(?:[^\]\\\n]|\\.)*\])+)\/([gimsuy]*)/y;
const _FORMULA_BINARY = {
  '||': 1, '&&': 2, '==': 3, '!=': 3, '<': 4, '>': 4, '<=': 4, '>=': 4, '+': 5, '-': 5, '*': 6, '/': 6, '%': 6,
};

function _unescapeText(raw) {
  return raw.slice(1, -1).replace(/\\(.)/gs, (_, c) => ({ n: '\n', t: '\t', r: '\r' }[c] || c));
}

// The browser's engine backtracks without a limit, so a pattern that could
// take very long on a short text is refused: a repeated group that repeats or
// branches inside, or many open-ended repeats.
function _safeRegex(source, flags) {
  const plain = source.replace(/\\./g, 'a').replace(/\[[^\]]*\]/g, 'a');
  const loops = plain.match(/[*+]|\{\d+,\}/g) || [];
  let nested = false;
  const open = [];
  for (let i = 0; i < plain.length; i++) {
    if (plain[i] === '(') open.push(i);
    else if (plain[i] === ')') {
      const body = plain.slice((open.pop() ?? 0) + 1, i);
      if (/[*+{]/.test(plain[i + 1] || '') && /[*+{|?]/.test(body.replace(/^\?(?::|<[^>]*>)/, ''))) nested = true;
    }
  }
  if (nested || loops.length > 3 || /\\[1-9k]/.test(source)) throw new Error(`pattern not supported: /${source}/`);
  const regexp = new RegExp(source, flags.replace('y', ''));
  // How many lengths each repeat can take (`a?` 2, `a{2,5}` 4), and the
  // branches: together they bound what a failed match tries (_regexFor).
  const repeats = plain.replace(/\(\?/g, '(').matchAll(/([*+?]|\{(\d+)(,(\d*))?\})\??/g);
  regexp._ways = [...repeats].map(([, sign, min, open, max]) => (
    sign === '?' ? 2 : sign === '*' || sign === '+' || (open && !max) ? Infinity : open ? max - min + 1 : 1));
  regexp._branches = (plain.match(/\|/g) || []).length;
  return regexp;
}

// The most ways a pattern can be tried on a text of this length, from every
// start. Each repeat counts its own lengths, or its part in sharing out the
// text with the other long ones, whichever is less.
function _regexWork(regexp, length) {
  let work = length + 1;
  let sharing = 1;
  for (const ways of [...regexp._ways].sort((x, y) => (x < y ? 1 : x > y ? -1 : 0))) {
    const part = (length + sharing + 1) / (sharing + 1);
    if (ways > part) sharing++;
    work *= Math.max(1, Math.min(ways, part));
  }
  return work * 2 ** regexp._branches;
}

function _parseFormula(text) {
  const src = String(text);
  if (src.length > _FORMULA_MAX_LENGTH) throw new Error('formula too long');
  let at = 0;
  let depth = 0;
  let token = null;
  const next = () => {
    if (/^\s*$/.test(src.slice(at, at + 1000)) && !src.slice(at).trim()) { token = { type: 'end' }; return; }
    _FORMULA_TOKEN.lastIndex = at;
    const m = _FORMULA_TOKEN.exec(src);
    if (!m) throw new Error(`unexpected "${src.slice(at, at + 20).trim()}" in ${src.slice(0, 80)}`);
    token = m[1] !== undefined ? { type: 'number', value: Number(m[1]) }
      : m[2] !== undefined ? { type: 'text', value: _unescapeText(m[2]) }
        : m[3] !== undefined ? { type: 'name', value: m[3] } : { type: m[4], start: at };
    at = _FORMULA_TOKEN.lastIndex;
  };
  const want = (type) => {
    if (token.type !== type) throw new Error(`expected "${type}" in ${src.slice(0, 80)}`);
    next();
  };
  const listUntil = (end) => {
    const out = [];
    while (token.type !== end) {
      out.push(expression(0));
      if (token.type !== ',') break;
      next();
    }
    want(end);
    return out;
  };
  const primary = () => {
    const t = token;
    if (t.type === '/') { // a pattern: an operator cannot stand here
      _FORMULA_REGEX.lastIndex = t.start;
      const m = _FORMULA_REGEX.exec(src);
      if (!m) throw new Error(`unexpected "/" in ${src.slice(0, 80)}`);
      at = _FORMULA_REGEX.lastIndex;
      next();
      return { op: 'const', value: new RegExpValue(_safeRegex(m[1], m[2])) };
    }
    next();
    if (t.type === 'number') return { op: 'const', value: new NumberValue(t.value) };
    if (t.type === 'text') return { op: 'const', value: new StringValue(t.value) };
    if (t.type === 'name') {
      if (t.value === 'true' || t.value === 'false') return { op: 'const', value: new BooleanValue(t.value === 'true') };
      if (t.value === 'null') return { op: 'const', value: NullValue.value };
      return { op: 'name', name: t.value };
    }
    if (t.type === '(') { const e = expression(0); want(')'); return e; }
    if (t.type === '[') return { op: 'list', items: listUntil(']') };
    if (t.type === '!' || t.type === '-') return { op: t.type === '!' ? 'not' : 'negate', arg: unary() };
    throw new Error(`unexpected "${t.type}" in ${src.slice(0, 80)}`);
  };
  const unary = () => {
    if (++depth > _FORMULA_MAX_DEPTH) throw new Error('formula nested too deeply');
    let e = primary();
    if (e.op !== 'not' && e.op !== 'negate') {
      for (let links = 0; ; links++) {
        if (links > _FORMULA_MAX_DEPTH) throw new Error('formula nested too deeply');
        if (token.type === '.') {
          next();
          const { value } = token;
          want('name');
          e = { op: 'member', of: e, name: value };
        } else if (token.type === '[') {
          next();
          e = { op: 'index', of: e, key: expression(0) };
          want(']');
        } else if (token.type === '(') {
          next();
          e = { op: 'call', fn: e, args: listUntil(')') };
        } else break;
      }
    }
    depth--;
    return e;
  };
  let operators = 0; // `1+1+1...` nests to the left without recursion here
  const expression = (min) => {
    if (++depth > _FORMULA_MAX_DEPTH) throw new Error('formula nested too deeply');
    let left = unary();
    for (;;) {
      const power = _FORMULA_BINARY[token.type];
      if (!power || power <= min) break;
      if (++operators > 500) throw new Error('formula too long');
      const op = token.type;
      next();
      left = { op: 'binary', kind: op, left, right: expression(power) };
    }
    depth--;
    return left;
  };
  next();
  const tree = expression(0);
  if (token.type !== 'end') throw new Error(`unexpected "${token.value ?? token.type}" in ${src.slice(0, 80)}`);
  return tree;
}

// ── Working out ───────────────────────────────────────────────────────

class _FormulaTooBig extends Error {}

const _bool = v => new BooleanValue(!!v);
const _textOf = v => (v instanceof PrimitiveValue && !(v instanceof LinkValue) ? String(v.data) : String(v));

function _sized(v) {
  const n = typeof v?.data === 'string' || Array.isArray(v?.data) ? v.data.length : 0;
  if (n > _FORMULA_MAX_SIZE) throw new _FormulaTooBig('formula result too big');
  return v;
}

const _DURATION_UNITS = { y: 'years', M: 'months', w: 'weeks', d: 'days', h: 'hours', m: 'minutes', s: 'seconds' };

// '7 days', '1d', '2M', or ISO ('P1D').
function _parseDuration(text) {
  const m = /^\s*([+-]?\d+(?:\.\d+)?)\s*(years?|months?|weeks?|days?|hours?|minutes?|seconds?|[yMwdhms])\s*$/.exec(text);
  if (!m) return DurationValue.parseFromString(text);
  return DurationValue._of(window.moment.duration(Number(m[1]), _DURATION_UNITS[m[2]] || m[2]));
}

const _asDate = v => (v instanceof DateValue ? v : v instanceof StringValue ? DateValue.parseFromString(v.data) : null);
const _asDuration = v => (v instanceof DurationValue ? v : v instanceof StringValue ? _parseDuration(v.data) : null);

function _formulaEquals(a, b) {
  if (a instanceof DateValue !== b instanceof DateValue) {
    const x = _asDate(a);
    const y = _asDate(b);
    if (x && y) return x.equals(y);
  }
  const link = [a, b].find(v => v instanceof LinkValue);
  const file = [a, b].find(v => v instanceof FileValue);
  if (link && file) return new LinkValue(file.app, file.file?.path, '').equals(link);
  return Value.looseEquals(a, b);
}

function _formulaBinary(kind, a, b) {
  if (kind === '==') return _bool(_formulaEquals(a, b));
  if (kind === '!=') return _bool(!_formulaEquals(a, b));
  const missing = a instanceof NullValue || b instanceof NullValue;
  if (_FORMULA_BINARY[kind] === 4) {
    if (missing) return _bool(false);
    const x = _asDate(a);
    const y = _asDate(b);
    const c = x && y ? x.date - y.date : _compareValues(a, b);
    return _bool(kind === '<' ? c < 0 : kind === '>' ? c > 0 : kind === '<=' ? c <= 0 : c >= 0);
  }
  if ((kind === '+' || kind === '-') && a instanceof DateValue) {
    if (kind === '-' && b instanceof DateValue) return new NumberValue(a.date - b.date);
    const by = _asDuration(b);
    if (by) return by.addToDate(a, kind === '-');
  }
  if (kind === '+' && (a instanceof StringValue || b instanceof StringValue)) return _sized(new StringValue(_textOf(a) + _textOf(b)));
  if (missing) return NullValue.value;
  const [x, y] = [a, b].map(v => _numberOf(v)?.data);
  if (x === undefined || y === undefined) return NullValue.value;
  const r = kind === '+' ? x + y : kind === '-' ? x - y : kind === '*' ? x * y : kind === '/' ? x / y : x % y;
  return Number.isNaN(r) ? NullValue.value : new NumberValue(r);
}

function _numberOf(v) {
  if (v instanceof NumberValue) return v;
  if (v instanceof BooleanValue) return new NumberValue(Number(v.data));
  if (v instanceof DateValue) return new NumberValue(v.date.getTime());
  if (v instanceof DurationValue) return new NumberValue(v.getMilliseconds());
  const n = v instanceof StringValue && v.data.trim() ? Number(v.data) : NaN;
  return Number.isNaN(n) ? null : new NumberValue(n);
}

// Methods by class; the first class that fits and has the name wins. `a` holds
// the worked-out arguments. The ones that take an expression are in _LAZY.
const _FORMULA_METHODS = [
  [FileValue, {
    hasTag: (v, a, run) => _bool(a.some(t => {
      const tag = new TagValue(_textOf(t)).data.toLowerCase();
      return run.member(v, 'tags')._values().some(x => {
        const has = x.data.toLowerCase();
        return has === tag || has.startsWith(`${tag}/`);
      });
    })),
    hasLink: (v, a, run) => _bool(run.member(v, 'links')._values().some(l => _formulaEquals(l, a[0]))),
    hasProperty: (v, a, run) => _bool(run.member(v, 'properties').data && Object.hasOwn(run.member(v, 'properties').data, _textOf(a[0]))),
    inFolder: (v, a) => {
      const folder = _textOf(a[0]).replace(/^\/+|\/+$/g, '');
      return _bool(!folder || v.file.path.startsWith(`${folder}/`));
    },
    asLink: (v, a) => new LinkValue(v.app, v.file.path.replace(/\.md$/i, ''), '', a[0] ? new StringValue(_textOf(a[0])) : null),
  }],
  [LinkValue, {
    asFile: (v, a, run) => run.file(v),
    linksTo: (v, a, run) => {
      const file = run.file(v);
      return _bool(file instanceof FileValue && run.member(file, 'links')._values().some(l => _formulaEquals(l, a[0])));
    },
  }],
  [StringValue, {
    isEmpty: v => _bool(!v.data),
    contains: (v, a) => _bool(v.data.toLowerCase().includes(_textOf(a[0]).toLowerCase())),
    containsAll: (v, a) => _bool(a.every(x => v.data.includes(_textOf(x)))),
    containsAny: (v, a) => _bool(a.some(x => v.data.includes(_textOf(x)))),
    startsWith: (v, a) => _bool(v.data.startsWith(_textOf(a[0]))),
    endsWith: (v, a) => _bool(v.data.endsWith(_textOf(a[0]))),
    lower: v => new StringValue(v.data.toLowerCase()),
    upper: v => new StringValue(v.data.toUpperCase()),
    title: v => new StringValue(v.data.replace(/(^|\s)(\S)/g, (_, s, c) => s + c.toUpperCase())),
    trim: v => new StringValue(v.data.trim()),
    reverse: v => new StringValue([...v.data].reverse().join('')),
    slice: (v, a) => new StringValue(v.data.slice(...a.map(x => _numberOf(x)?.data))),
    split: (v, a) => {
      const by = a[0] instanceof RegExpValue ? _regexFor(a[0], v.data) : _textOf(a[0]);
      return new ListValue(v.data.split(by, a[1] ? _numberOf(a[1])?.data : undefined));
    },
    repeat: (v, a) => {
      const n = Math.max(0, Math.floor(_numberOf(a[0])?.data || 0));
      if (n * v.data.length > _FORMULA_MAX_SIZE) throw new _FormulaTooBig('formula result too big');
      return new StringValue(v.data.repeat(n));
    },
    replace: (v, a) => {
      const to = _textOf(a[1]);
      if (a[0] instanceof RegExpValue) return new StringValue(v.data.replace(_regexFor(a[0], v.data), to));
      const from = _textOf(a[0]);
      return new StringValue(from ? v.data.split(from).join(to) : v.data);
    },
  }],
  [NumberValue, {
    isEmpty: () => _bool(false),
    abs: v => new NumberValue(Math.abs(v.data)),
    ceil: v => new NumberValue(Math.ceil(v.data)),
    floor: v => new NumberValue(Math.floor(v.data)),
    round: (v, a) => { const f = 10 ** Math.min(15, _numberOf(a[0])?.data || 0); return new NumberValue(Math.round(v.data * f) / f); },
    toFixed: (v, a) => new StringValue(v.data.toFixed(Math.min(100, Math.max(0, _numberOf(a[0])?.data || 0)))),
  }],
  [DateValue, {
    isEmpty: () => _bool(false),
    date: v => v.dateOnly(),
    time: v => new StringValue(window.moment(v.date).format('HH:mm:ss')),
    format: (v, a) => new StringValue(window.moment(v.date).format(_textOf(a[0]))),
    relative: v => new StringValue(v.relative()),
  }],
  [ListValue, {
    isEmpty: v => _bool(!v.data.length),
    contains: (v, a) => _bool(v._values().some(x => _formulaEquals(x, a[0]))),
    containsAll: (v, a) => _bool(a.every(y => v._values().some(x => _formulaEquals(x, y)))),
    containsAny: (v, a) => _bool(a.some(y => v._values().some(x => _formulaEquals(x, y)))),
    join: (v, a) => new StringValue(v._values().map(_textOf).join(a[0] ? _textOf(a[0]) : ', ')),
    reverse: v => new ListValue(v._values().reverse()),
    slice: (v, a) => new ListValue(v._values().slice(...a.map(x => _numberOf(x)?.data))),
    sort: v => new ListValue(v._values().sort(_compareValues)),
    flat: v => new ListValue(v._values().flatMap(x => (x instanceof ListValue ? x._values() : [x]))),
    unique: v => new ListValue([...new Map(v._values().map(x => [`${x.constructor.type}:${x}`, x])).values()]),
    sum: v => new NumberValue(v._values().reduce((n, x) => n + (_numberOf(x)?.data || 0), 0)),
  }],
  [ObjectValue, {
    isEmpty: v => _bool(v.isEmpty()),
    keys: v => new ListValue(Object.keys(v.data)),
    values: v => new ListValue(Object.keys(v.data).map(k => v.get(k))),
  }],
  [RegExpValue, { matches: (v, a) => _bool(_regexFor(v, _textOf(a[0])).test(_textOf(a[0]))) }],
  [NullValue, { isEmpty: () => _bool(true) }],
  [Value, {
    isEmpty: v => _bool(!v.isTruthy()),
    isTruthy: v => _bool(v.isTruthy()),
    isType: (v, a) => _bool(v.constructor.type.toLowerCase() === _textOf(a[0]).toLowerCase()),
    toString: v => new StringValue(_textOf(v)),
  }],
];

function _regexFor(v, input) {
  if (input.length > _REGEX_MAX_INPUT || _regexWork(v.regexp, input.length) > _REGEX_MAX_WORK) {
    throw new _FormulaTooBig('text too long for a pattern');
  }
  v.regexp.lastIndex = 0;
  return v.regexp;
}

const _DATE_FIELDS = {
  year: d => d.getFullYear(), month: d => d.getMonth() + 1, day: d => d.getDate(),
  hour: d => d.getHours(), minute: d => d.getMinutes(), second: d => d.getSeconds(), millisecond: d => d.getMilliseconds(),
};

const _FORMULA_FUNCTIONS = {
  now: () => new DateValue(new Date(), true),
  today: () => new DateValue(new Date(), false).dateOnly(),
  date: a => _asDate(a[0]) || NullValue.value,
  duration: a => _asDuration(a[0]) || NullValue.value,
  number: a => _numberOf(a[0]) || NullValue.value,
  list: a => (a[0] instanceof ListValue ? a[0] : new ListValue(a[0] instanceof NullValue ? [] : [a[0]])),
  min: a => new NumberValue(Math.min(...a.map(v => _numberOf(v)?.data ?? NaN))),
  max: a => new NumberValue(Math.max(...a.map(v => _numberOf(v)?.data ?? NaN))),
  link: (a, run) => {
    const target = a[0] instanceof FileValue ? a[0].file.path : a[0] instanceof LinkValue ? a[0].data : _textOf(a[0]);
    return new LinkValue(run.app, target, run.entry.file.path, a[1] ? new StringValue(_textOf(a[1])) : null);
  },
  file: (a, run) => run.file(a[0]),
  icon: a => new IconValue(_textOf(a[0])),
  image: a => new ImageValue(_textOf(a[0])),
  html: a => new HTMLValue(_textOf(a[0])),
  escapeHTML: a => new StringValue(_escapeHtml(_textOf(a[0]))),
};

// One query: the parsed formulas, what they came to per note, and the budget.
class _FormulaRun {
  constructor(app, formulas = {}, currentFile = null) {
    this.app = app;
    this.formulas = formulas;
    this.currentFile = currentFile;
    this.trees = new Map();
    this.results = new Map(); // note path -> Map(formula name -> Value)
    this.steps = 0;
    this.used = 0;
    this.deadline = performance.now() + _FORMULA_MAX_MS;
  }
  // A formula a view reads after the query, for as long as it is up.
  read(name, entry) {
    const start = performance.now();
    if (!this.entry) {
      this.steps = 0;
      this.deadline = start + Math.min(_FORMULA_MAX_MS, _FORMULA_MAX_TOTAL_MS - this.used);
    }
    try { return this.formula(name, entry, 0); } finally { if (!this.entry) this.used += performance.now() - start; }
  }
  tree(text) {
    if (!this.trees.has(text)) this.trees.set(text, _parseFormula(text));
    return this.trees.get(text);
  }
  evaluate(text, entry) {
    const before = this.entry;
    this.entry = entry;
    try { return this.eval(this.tree(text), null, 0); } finally { this.entry = before; }
  }
  // `filters`: a formula, or { and | or | not: [filters...] }.
  matches(filters, entry, depth = 0) {
    if (filters === null || filters === undefined || filters === '') return true;
    if (depth > _FORMULA_MAX_DEPTH) throw new _FormulaTooBig('filters nested too deeply');
    this.step();
    if (typeof filters !== 'object') return this.evaluate(String(filters), entry).isTruthy();
    const all = v => (Array.isArray(v) ? v : [v]);
    const one = f => this.matches(f, entry, depth + 1);
    if (filters.and) return all(filters.and).every(one);
    if (filters.or) return all(filters.or).some(one);
    if (filters.not) return !all(filters.not).some(one);
    return true;
  }
  step() {
    if (++this.steps > _FORMULA_MAX_STEPS || (this.steps % 256 === 0 && performance.now() > this.deadline)) {
      throw new _FormulaTooBig('the filters or formulas take too long');
    }
  }
  file(v) {
    if (v instanceof FileValue) return v;
    if (!(v instanceof StringValue)) return NullValue.value;
    const link = v instanceof LinkValue ? v : LinkValue.parseFromString(this.app, v.data, this.entry.file.path);
    const path = parseLinktext(link ? link.data : v.data).path;
    const file = this.app.metadataCache.getFirstLinkpathDest(path, link?.sourcePath || this.entry.file.path);
    return file ? new FileValue(this.app, file) : NullValue.value;
  }
  formula(name, entry, depth) {
    if (!Object.hasOwn(this.formulas, name)) return NullValue.value;
    const { path } = entry.file;
    if (!this.results.has(path)) this.results.set(path, new Map());
    const done = this.results.get(path);
    if (!done.has(name)) {
      done.set(name, NullValue.value); // what a formula that uses itself sees
      const before = this.entry;
      this.entry = entry;
      try { done.set(name, this.eval(this.tree(String(this.formulas[name])), null, depth + 1)); } finally { this.entry = before; }
    }
    return done.get(name);
  }
  member(of, name) {
    if (of instanceof FileValue) {
      const cache = this.app.metadataCache.getFileCache(of.file);
      return Object.hasOwn(_BASES_FILE_PROPERTIES, name) ? _BASES_FILE_PROPERTIES[name](of.file, this.app, cache) : NullValue.value;
    }
    if (of instanceof ObjectValue) return of.get(name);
    if (name === 'length' && (of instanceof StringValue || of instanceof ListValue)) return new NumberValue(of.data.length);
    if (of instanceof DateValue && Object.hasOwn(_DATE_FIELDS, name)) return new NumberValue(_DATE_FIELDS[name](of.date));
    if (of instanceof DurationValue && Object.values(_DURATION_UNITS).includes(name)) {
      return new NumberValue(of._duration().as(name));
    }
    return NullValue.value;
  }
  name(name, locals) {
    if (locals && Object.hasOwn(locals, name)) return locals[name];
    if (name === 'file') return new FileValue(this.app, this.entry.file);
    return this.entry.getValue(`note.${name}`) || NullValue.value;
  }
  eval(node, locals, depth) {
    this.step();
    if (depth > _FORMULA_MAX_DEPTH * 10) throw new _FormulaTooBig('formula nested too deeply');
    const go = (n, l = locals) => this.eval(n, l, depth + 1);
    switch (node.op) {
      case 'const': return node.value;
      case 'name': return this.name(node.name, locals);
      case 'list': return new ListValue(node.items.map(n => go(n)));
      case 'not': return _bool(!go(node.arg).isTruthy());
      case 'negate': return _formulaBinary('-', new NumberValue(0), go(node.arg));
      case 'binary': {
        const a = go(node.left);
        if (node.kind === '&&') return _bool(a.isTruthy() && go(node.right).isTruthy());
        if (node.kind === '||') return _bool(a.isTruthy() || go(node.right).isTruthy());
        return _formulaBinary(node.kind, a, go(node.right));
      }
      case 'member': return this.space(node.of, node.name, locals, depth) || this.member(go(node.of), node.name);
      case 'index': {
        const key = go(node.key);
        const own = this.space(node.of, _textOf(key), locals, depth);
        if (own) return own;
        const of = go(node.of);
        if (of instanceof ListValue) {
          const i = _numberOf(key)?.data;
          return i >= 0 && i < of.data.length ? of.get(Math.floor(i)) : NullValue.value;
        }
        return this.member(of, _textOf(key));
      }
      default: return _sized(this.call(node, locals, depth));
    }
  }
  // note.x, formula.x and this.x: names that are not values themselves.
  space(of, name, locals, depth) {
    if (of.op === 'member' && of.of.op === 'name' && of.of.name === 'this' && this.currentFile) {
      const self = new BasesEntry({ app: this.app }, this.currentFile);
      if (of.name === 'note') return self.getValue(`note.${name}`) || NullValue.value;
      if (of.name === 'formula') return this.formula(name, self, depth);
      return null;
    }
    if (of.op !== 'name' || (locals && Object.hasOwn(locals, of.name))) return null;
    if (of.name === 'note') return this.entry.getValue(`note.${name}`) || NullValue.value;
    if (of.name === 'formula') return this.formula(name, this.entry, depth);
    if (of.name !== 'this' || !this.currentFile) return null;
    if (name === 'file') return new FileValue(this.app, this.currentFile);
    return new BasesEntry({ app: this.app }, this.currentFile).getValue(`note.${name}`) || NullValue.value;
  }
  call(node, locals, depth) {
    const go = (n, l = locals) => this.eval(n, l, depth + 1);
    const { fn, args } = node;
    if (fn.op === 'name') {
      if (fn.name === 'if') return go(args[0]).isTruthy() ? go(args[1]) : args[2] ? go(args[2]) : NullValue.value;
      if (!Object.hasOwn(_FORMULA_FUNCTIONS, fn.name)) throw new Error(`unknown function "${fn.name}"`);
      const got = args.map(a => go(a));
      if (!got.length && fn.name !== 'now' && fn.name !== 'today') throw new Error(`${fn.name}() needs a value`);
      return _FORMULA_FUNCTIONS[fn.name](got, this);
    }
    if (fn.op !== 'member') throw new Error('only a function can be called');
    const of = go(fn.of);
    if (of instanceof ListValue && ['map', 'filter', 'reduce'].includes(fn.name) && args.length) {
      const each = (value, index, acc) => go(args[0], { ...locals, value, index: new NumberValue(index), ...(acc ? { acc } : {}) });
      const values = of._values();
      if (fn.name === 'map') return new ListValue(values.map((v, i) => each(v, i)));
      if (fn.name === 'filter') return new ListValue(values.filter((v, i) => each(v, i).isTruthy()));
      return values.reduce((acc, v, i) => _sized(each(v, i, acc)), args[1] ? go(args[1]) : NullValue.value);
    }
    const known = _FORMULA_METHODS.find(([type, methods]) => of instanceof type && Object.hasOwn(methods, fn.name));
    if (known) return known[1][fn.name](of, args.map(a => go(a)), this);
    // A property that is missing or holds another type has no value here;
    // a name no type has is a mistake in the file.
    if (['map', 'filter', 'reduce'].includes(fn.name) || _FORMULA_METHODS.some(([, m]) => Object.hasOwn(m, fn.name))) return NullValue.value;
    throw new Error(`unknown function "${fn.name}"`);
  }
}
