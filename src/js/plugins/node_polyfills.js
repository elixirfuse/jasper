/* ═══════════════════════════════════════════════════════
   JASPER UI — plugins/node_polyfills.js
   Tier 3 pure-JS sandbox-neutral polyfills (zero IPC, zero OS access):
   path, events, buffer, util, url, querystring, minimal os.platform(), and
   the Web-Crypto-equivalent crypto subset from node_crypto.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  function _normalizePosixSegments(parts, allowAboveRoot) {
    const res = [];
    for (const p of parts) {
      if (!p || p === '.') continue;
      if (p === '..') {
        if (res.length && res[res.length - 1] !== '..') res.pop();
        else if (allowAboveRoot) res.push('..');
      } else {
        res.push(p);
      }
    }
    return res;
  }

  // '/' or a Windows drive ('C:/'), else ''. A drive is a root: `..` stops
  // there, or `C:\v\..\..\x` would turn into the relative path `x`.
  function _rootOf(slashed) {
    if (slashed.startsWith('/')) return '/';
    return /^[a-zA-Z]:\//.test(slashed) ? slashed.slice(0, 3) : '';
  }

  const pathPolyfill = {
    sep: '/',
    delimiter: ':',
    isAbsolute(p) {
      return typeof p === 'string' && _rootOf(p.replace(/\\/g, '/')) !== '';
    },
    normalize(p) {
      if (!p) return '.';
      const s = String(p).replace(/\\/g, '/');
      const root = _rootOf(s);
      const segs = _normalizePosixSegments(s.slice(root.length).split('/'), !root);
      let out = segs.join('/');
      if (!out && !root) out = '.';
      if (out && s.endsWith('/') && !out.endsWith('/')) out += '/';
      return root + out;
    },
    join(...args) {
      const joined = args.filter(a => typeof a === 'string' && a.length > 0).join('/');
      return joined ? pathPolyfill.normalize(joined) : '.';
    },
    resolve(...args) {
      let resolvedPath = '';
      let resolvedAbs = false;
      for (let i = args.length - 1; i >= -1 && !resolvedAbs; i--) {
        const p = i >= 0 ? args[i] : '/';
        if (typeof p !== 'string' || !p) continue;
        resolvedPath = p + '/' + resolvedPath;
        resolvedAbs = pathPolyfill.isAbsolute(p);
      }
      const s = resolvedPath.replace(/\\/g, '/');
      const root = _rootOf(s);
      return root + _normalizePosixSegments(s.slice(root.length).split('/'), false).join('/');
    },
    dirname(p) {
      if (!p) return '.';
      const s = String(p).replace(/\\/g, '/');
      const root = _rootOf(s);
      const trimmed = s.slice(root.length).replace(/\/+$/, '');
      const idx = trimmed.lastIndexOf('/');
      if (idx === -1) return root || '.';
      return root + trimmed.slice(0, idx);
    },
    basename(p, ext) {
      if (!p) return '';
      const s = String(p).replace(/\\/g, '/').replace(/\/+$/, '');
      const idx = s.lastIndexOf('/');
      let base = idx === -1 ? s : s.slice(idx + 1);
      if (ext && base.endsWith(ext)) base = base.slice(0, base.length - ext.length);
      return base;
    },
    extname(p) {
      const base = pathPolyfill.basename(p);
      const idx = base.lastIndexOf('.');
      return idx <= 0 ? '' : base.slice(idx);
    },
    relative(from, to) {
      const f = pathPolyfill.resolve(from).split('/').filter(Boolean);
      const t = pathPolyfill.resolve(to).split('/').filter(Boolean);
      let i = 0;
      while (i < f.length && i < t.length && f[i] === t[i]) i++;
      return [...Array(f.length - i).fill('..'), ...t.slice(i)].join('/');
    },
    parse(p) {
      const s = String(p || '');
      const root = _rootOf(s.replace(/\\/g, '/'));
      const dir = pathPolyfill.dirname(s);
      const base = pathPolyfill.basename(s);
      const ext = pathPolyfill.extname(s);
      const name = ext ? base.slice(0, -ext.length) : base;
      return { root, dir: dir === '.' && !s.includes('/') ? '' : dir, base, ext, name };
    },
    format(obj) {
      if (!obj || typeof obj !== 'object') return '';
      const dir = obj.dir || obj.root || '';
      const base = obj.base || ((obj.name || '') + (obj.ext || ''));
      if (!dir) return base;
      return dir === obj.root ? dir + base : dir + '/' + base;
    },
  };
  pathPolyfill.posix = pathPolyfill;
  pathPolyfill.win32 = pathPolyfill;

  // Node `events` lives in node_events.js (loaded first).
  const EventEmitter = window.__jasperNodeEvents;

  const _utf8Enc = new TextEncoder();
  const _utf8Dec = new TextDecoder('utf-8', { fatal: false });

  function _encodingName(encoding) {
    const enc = String(encoding || 'utf8').toLowerCase();
    if (enc === 'binary') return 'latin1';
    if (enc === 'ucs2' || enc === 'ucs-2' || enc === 'utf-16le') return 'utf16le';
    return enc;
  }

  // Both alphabets, with or without padding, and stray characters skipped:
  // Node reads all of these, `atob` only the first.
  function _decodeBase64(str) {
    try { return atob(str); } catch (_) { /* not plain base64: cleaned below */ }
    let clean = str.replace(/-/g, '+').replace(/_/g, '/').replace(/[^A-Za-z0-9+/]/g, '');
    if (clean.length % 4 === 1) clean = clean.slice(0, -1);
    return atob(clean);
  }

  class PolyfillBuffer extends Uint8Array {
    static isBuffer(b) { return b instanceof PolyfillBuffer || b instanceof Uint8Array; }
    static alloc(size, fill = 0, encoding = 'utf8') {
      const buf = new PolyfillBuffer(size);
      if (fill !== 0) buf.fill(fill, encoding);
      return buf;
    }
    static allocUnsafe(size) { return new PolyfillBuffer(size); }
    static byteLength(str, encoding = 'utf8') {
      if (str instanceof Uint8Array || str instanceof ArrayBuffer) return str.byteLength;
      return PolyfillBuffer.from(String(str), encoding).length;
    }
    static concat(list, totalLength) {
      const arrs = (list || []).map(x => (x instanceof Uint8Array ? x : PolyfillBuffer.from(x)));
      const len = totalLength != null ? totalLength : arrs.reduce((s, a) => s + a.length, 0);
      const out = new PolyfillBuffer(len);
      let off = 0;
      for (const a of arrs) {
        if (off >= len) break;
        const chunk = a.length + off > len ? a.subarray(0, len - off) : a;
        out.set(chunk, off);
        off += chunk.length;
      }
      return out;
    }
    static compare(a, b) {
      const n = Math.min(a.length, b.length);
      for (let i = 0; i < n; i++) {
        if (a[i] !== b[i]) return a[i] < b[i] ? -1 : 1;
      }
      return a.length === b.length ? 0 : (a.length < b.length ? -1 : 1);
    }
    static from(val, encodingOrOffset, length) {
      if (typeof val === 'string') {
        const enc = _encodingName(encodingOrOffset);
        if (enc === 'base64' || enc === 'base64url' || enc === 'latin1' || enc === 'ascii') {
          const bin = enc.startsWith('base64') ? _decodeBase64(val) : val;
          const out = new PolyfillBuffer(bin.length);
          for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
          return out;
        }
        if (enc === 'utf16le') {
          const out = new PolyfillBuffer(val.length * 2);
          for (let i = 0; i < val.length; i++) {
            const unit = val.charCodeAt(i);
            out[i * 2] = unit & 0xff;
            out[i * 2 + 1] = unit >> 8;
          }
          return out;
        }
        if (enc === 'hex') {
          const clean = val.replace(/\s+/g, '');
          const out = new PolyfillBuffer(Math.floor(clean.length / 2));
          for (let i = 0; i < out.length; i++) out[i] = parseInt(clean.slice(i * 2, i * 2 + 2), 16) || 0;
          return out;
        }
        return new PolyfillBuffer(_utf8Enc.encode(val));
      }
      if (val instanceof ArrayBuffer) {
        return new PolyfillBuffer(new Uint8Array(val, encodingOrOffset || 0, length));
      }
      if (ArrayBuffer.isView(val)) {
        return new PolyfillBuffer(new Uint8Array(val.buffer, val.byteOffset, val.byteLength));
      }
      return new PolyfillBuffer(val || 0);
    }
    toString(encoding = 'utf8', start = 0, end = this.length) {
      const slice = (start === 0 && end === this.length) ? this : this.subarray(start, end);
      const enc = _encodingName(encoding);
      if (enc === 'hex') {
        let s = '';
        for (let i = 0; i < slice.length; i++) s += slice[i].toString(16).padStart(2, '0');
        return s;
      }
      if (enc === 'base64' || enc === 'base64url') {
        let bin = '';
        for (let i = 0; i < slice.length; i++) bin += String.fromCharCode(slice[i]);
        const b64 = btoa(bin);
        return enc === 'base64' ? b64 : b64.replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
      }
      if (enc === 'utf16le') {
        let s = '';
        for (let i = 0; i + 1 < slice.length; i += 2) s += String.fromCharCode(slice[i] | (slice[i + 1] << 8));
        return s;
      }
      if (enc === 'ascii' || enc === 'latin1') {
        let s = '';
        for (let i = 0; i < slice.length; i++) s += String.fromCharCode(slice[i] & (enc === 'ascii' ? 0x7f : 0xff));
        return s;
      }
      return _utf8Dec.decode(slice);
    }
    equals(other) {
      if (!(other instanceof Uint8Array) || other.length !== this.length) return false;
      for (let i = 0; i < this.length; i++) if (this[i] !== other[i]) return false;
      return true;
    }
    copy(target, targetStart = 0, sourceStart = 0, sourceEnd = this.length) {
      const sub = this.subarray(sourceStart, sourceEnd);
      target.set(sub, targetStart);
      return sub.length;
    }
    // Node takes text or bytes where a typed array only takes a number.
    indexOf(value, byteOffset, encoding) {
      if (typeof value !== 'string' && !(value instanceof Uint8Array)) {
        return super.indexOf(value, byteOffset);
      }
      if (typeof byteOffset === 'string') { encoding = byteOffset; byteOffset = 0; }
      const needle = typeof value === 'string' ? PolyfillBuffer.from(value, encoding) : value;
      let from = Math.trunc(Number(byteOffset)) || 0;
      if (from < 0) from = Math.max(0, this.length + from);
      if (needle.length === 0) return Math.min(from, this.length);
      const last = this.length - needle.length;
      for (let at = super.indexOf(needle[0], from); at !== -1 && at <= last; at = super.indexOf(needle[0], at + 1)) {
        let n = 1;
        while (n < needle.length && this[at + n] === needle[n]) n++;
        if (n === needle.length) return at;
      }
      return -1;
    }
    includes(value, byteOffset, encoding) {
      return this.indexOf(value, byteOffset, encoding) !== -1;
    }
    // Text and byte arrays repeat as a whole: fill('ab') is "abab...".
    fill(value, offset, end, encoding) {
      if (typeof value !== 'string' && !(value instanceof Uint8Array)) {
        return super.fill(value, offset, end);
      }
      if (typeof offset === 'string') { encoding = offset; offset = undefined; }
      else if (typeof end === 'string') { encoding = end; end = undefined; }
      const pattern = typeof value === 'string' ? PolyfillBuffer.from(value, encoding) : value;
      if (pattern.length === 0) return super.fill(0, offset, end);
      const target = this.subarray(offset, end);
      for (let i = 0; i < target.length; i++) target[i] = pattern[i % pattern.length];
      return this;
    }
    write(str, offset = 0, length = this.length - offset, encoding = 'utf8') {
      const buf = PolyfillBuffer.from(String(str), encoding);
      const count = Math.min(buf.length, length, this.length - offset);
      this.set(buf.subarray(0, count), offset);
      return count;
    }
  }

  // A function with several results names its promise form under this symbol
  // (child_process exec: { stdout, stderr }); any other gives its first value.
  const _PROMISIFY_CUSTOM = Symbol.for('nodejs.util.promisify.custom');
  function promisify(fn) {
    if (typeof fn?.[_PROMISIFY_CUSTOM] === 'function') return fn[_PROMISIFY_CUSTOM];
    return function (...args) {
      return new Promise((resolve, reject) => {
        fn.call(this, ...args, (err, value) => {
          if (err) reject(err);
          else resolve(value);
        });
      });
    };
  }
  promisify.custom = _PROMISIFY_CUSTOM;

  const utilPolyfill = {
    promisify,
    callbackify(fn) {
      return function (...args) {
        const cb = args.pop();
        Promise.resolve().then(() => fn.apply(this, args)).then(r => cb(null, r), e => cb(e));
      };
    },
    inherits(ctor, superCtor) {
      if (ctor && superCtor) {
        ctor.super_ = superCtor;
        Object.setPrototypeOf(ctor.prototype, superCtor.prototype);
      }
    },
    format(fmt, ...args) {
      if (typeof fmt !== 'string') return [fmt, ...args].map(String).join(' ');
      let i = 0;
      const str = fmt.replace(/%([sdjifoO%])/g, (m, t) => {
        if (t === '%') return '%';
        if (i >= args.length) return m;
        const v = args[i++];
        if (t === 'j') { try { return JSON.stringify(v); } catch (_) { return '[Circular]'; } }
        if (t === 'd' || t === 'i') return String(parseInt(v, 10));
        if (t === 'f') return String(parseFloat(v));
        return String(v);
      });
      return i < args.length ? str + ' ' + args.slice(i).map(String).join(' ') : str;
    },
    inspect(v) {
      if (typeof v === 'string') return JSON.stringify(v);
      try { return JSON.stringify(v, null, 2); } catch (_) { return String(v); }
    },
    deprecate(fn) { return fn; },
    isDeepStrictEqual: (a, b) => _deepStrictEqual(a, b, new Map()),
    types: {
      isDate: (v) => v instanceof Date,
      isRegExp: (v) => v instanceof RegExp,
      isUint8Array: (v) => v instanceof Uint8Array,
      isArrayBuffer: (v) => v instanceof ArrayBuffer,
      isPromise: (v) => v instanceof Promise,
    },
    TextEncoder,
    TextDecoder,
  };

  // `seen` pairs what is being compared, so two equal cycles end.
  function _deepStrictEqual(a, b, seen) {
    if (Object.is(a, b)) return true;
    if (typeof a !== 'object' || typeof b !== 'object' || !a || !b) return false;
    if (Object.getPrototypeOf(a) !== Object.getPrototypeOf(b)) return false;
    if (seen.get(a) === b) return true;
    seen.set(a, b);
    if (a instanceof Date) { if (!Object.is(a.getTime(), b.getTime())) return false; }
    else if (a instanceof RegExp) { if (String(a) !== String(b)) return false; }
    else if (a instanceof Number || a instanceof String || a instanceof Boolean) {
      if (!Object.is(a.valueOf(), b.valueOf())) return false;
    } else if (a instanceof ArrayBuffer) {
      return _deepStrictEqual(new Uint8Array(a), new Uint8Array(b), seen);
    } else if (a instanceof Error) {
      if (a.message !== b.message || a.name !== b.name) return false;
    } else if (a instanceof Map) {
      if (a.size !== b.size) return false;
      for (const [k, v] of a) if (!b.has(k) || !_deepStrictEqual(v, b.get(k), seen)) return false;
    } else if (a instanceof Set) {
      if (a.size !== b.size) return false;
      const rest = [...b];
      for (const v of a) {
        const i = rest.findIndex(w => _deepStrictEqual(v, w, new Map(seen)));
        if (i < 0) return false;
        rest.splice(i, 1);
      }
    }
    const keys = Object.keys(a);
    return keys.length === Object.keys(b).length
      && keys.every(k => Object.hasOwn(b, k) && _deepStrictEqual(a[k], b[k], seen));
  }

  const querystringPolyfill = {
    escape: encodeURIComponent,
    unescape: decodeURIComponent,
    parse(str) {
      const out = Object.create(null);
      const sp = new URLSearchParams(String(str || '').replace(/^\?/, ''));
      for (const [k, v] of sp.entries()) {
        if (k in out) out[k] = Array.isArray(out[k]) ? [...out[k], v] : [out[k], v];
        else out[k] = v;
      }
      return out;
    },
    stringify(obj) {
      if (!obj || typeof obj !== 'object') return '';
      const sp = new URLSearchParams();
      for (const [k, v] of Object.entries(obj)) {
        if (Array.isArray(v)) v.forEach(item => sp.append(k, String(item)));
        else if (v !== undefined) sp.append(k, String(v));
      }
      return sp.toString();
    },
  };
  querystringPolyfill.encode = querystringPolyfill.stringify;
  querystringPolyfill.decode = querystringPolyfill.parse;

  const urlPolyfill = {
    URL,
    URLSearchParams,
    parse(u, parseQueryString) {
      try {
        const parsed = new URL(String(u), 'http://localhost');
        const query = parsed.search.slice(1);
        const hasAuth = parsed.username || parsed.password;
        return {
          href: parsed.href,
          protocol: parsed.protocol,
          slashes: parsed.href.startsWith(parsed.protocol + '//'),
          auth: hasAuth ? decodeURIComponent(parsed.username + (parsed.password ? ':' + parsed.password : '')) : null,
          host: parsed.host,
          hostname: parsed.hostname,
          port: parsed.port,
          pathname: parsed.pathname,
          search: parsed.search,
          path: parsed.pathname + parsed.search,
          query: parseQueryString ? querystringPolyfill.parse(query) : query,
          hash: parsed.hash,
        };
      } catch (_) {
        return { href: String(u || ''), pathname: String(u || '') };
      }
    },
    // From the parts, not from `href`: callers change a part and format again.
    format(obj) {
      if (typeof obj === 'string') return obj;
      if (!obj) return '';
      if (obj instanceof URL) return obj.href;
      const withLead = (v, lead) => (v && !String(v).startsWith(lead) ? lead + v : String(v || ''));
      const protocol = obj.protocol && !String(obj.protocol).endsWith(':') ? obj.protocol + ':' : (obj.protocol || '');
      const auth = obj.auth ? encodeURIComponent(obj.auth).replace(/%3A/i, ':') + '@' : '';
      const name = obj.hostname && obj.hostname.includes(':') && !obj.hostname.startsWith('[')
        ? `[${obj.hostname}]` : (obj.hostname || '');
      const host = obj.host || (name && name + (obj.port ? ':' + obj.port : ''));
      const query = obj.query && typeof obj.query === 'object' ? querystringPolyfill.stringify(obj.query) : (obj.query || '');
      const search = withLead(obj.search || query, '?').replace(/#/g, '%23');
      let pathname = String(obj.pathname || '').replace(/[?#]/g, encodeURIComponent);
      if (!protocol && !host && !pathname && !search && !obj.hash) return obj.href || '';
      let lead = '';
      if (host || obj.slashes || protocol === 'file:') {
        lead = '//' + (host ? auth + host : '');
        pathname = withLead(pathname, '/');
      }
      return protocol + lead + pathname + search + withLead(obj.hash, '#');
    },
    resolve(from, to) { try { return new URL(to, from).href; } catch (_) { return to; } },
    pathToFileURL(p) {
      const full = pathPolyfill.resolve(p).replace(/%/g, '%25').replace(/#/g, '%23').replace(/\?/g, '%3F');
      return new URL('file://' + (full.startsWith('/') ? '' : '/') + full);
    },
    fileURLToPath(u) {
      const p = decodeURIComponent((u instanceof URL ? u : new URL(u)).pathname);
      return /^\/[a-zA-Z]:\//.test(p) ? p.slice(1) : p;
    },
  };

  const plat = typeof navigator !== 'undefined' ? (navigator.platform || '') : '';
  const nodePlat = /Mac/i.test(plat) ? 'darwin' : (/Win/i.test(plat) ? 'win32' : 'linux');

  const osPolyfill = {
    platform: () => nodePlat,
    type: () => (nodePlat === 'darwin' ? 'Darwin' : (nodePlat === 'win32' ? 'Windows_NT' : 'Linux')),
    EOL: '\n',
    // Neutral values, not the user's: plugins get no home folder or account
    // details (their `fs` is vault-scoped anyway), and nothing that
    // fingerprints the OS (`userInfo`, `release`, `hostname` stay absent, pinned by
    // plugins-tier3-headless). Copilot calls homedir() and
    // tmpdir() at startup to build paths for features Jasper refuses.
    homedir: () => '/',
    tmpdir: () => '/tmp',
  };

  const frozenProcess = Object.freeze({
    env: Object.freeze({ NODE_ENV: 'production' }),
    platform: nodePlat,
    arch: 'x64',
    version: 'v20.0.0',
    versions: Object.freeze({}),
    cwd: () => '/',
    argv: Object.freeze([]),
    // No terminal: libraries that check `process.stdout.isTTY` (Copilot's
    // agent SDK) take their non-interactive path; writes go nowhere.
    stdout: Object.freeze({ isTTY: false, writable: true, write: () => true }),
    stderr: Object.freeze({ isTTY: false, writable: true, write: () => true }),
    nextTick(fn, ...args) { Promise.resolve().then(() => fn(...args)); },
  });

  // Node `crypto` subset lives in node_crypto.js (loaded first); it needs
  // this file's Buffer, so it is built here.
  const cryptoPolyfill = typeof window.__jasperNodeCrypto === 'function'
    ? window.__jasperNodeCrypto(PolyfillBuffer)
    : null;

  window.__jasperNodePolyfills = {
    path: pathPolyfill,
    events: EventEmitter,
    buffer: { Buffer: PolyfillBuffer, SlowBuffer: PolyfillBuffer, kMaxLength: 0x7fffffff },
    util: utilPolyfill,
    url: urlPolyfill,
    querystring: querystringPolyfill,
    os: osPolyfill,
    Buffer: PolyfillBuffer,
    process: frozenProcess,
  };
  if (cryptoPolyfill) window.__jasperNodePolyfills.crypto = cryptoPolyfill;
})();
