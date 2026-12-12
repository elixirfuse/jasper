/* ═══════════════════════════════════════════════════════
   JASPER UI — plugins/node_polyfills.js
   Tier 3 pure-JS sandbox-neutral polyfills (zero IPC, zero OS access):
   path, events, buffer, util, url, querystring, and minimal os.platform().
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

  const pathPolyfill = {
    sep: '/',
    delimiter: ':',
    isAbsolute(p) {
      return typeof p === 'string' && p.startsWith('/');
    },
    normalize(p) {
      if (!p) return '.';
      const isAbs = p.startsWith('/');
      const trailing = p.endsWith('/');
      const segs = _normalizePosixSegments(String(p).replace(/\\/g, '/').split('/'), !isAbs);
      let out = segs.join('/');
      if (!out && !isAbs) out = '.';
      if (out && trailing && !out.endsWith('/')) out += '/';
      return (isAbs ? '/' : '') + out;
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
        resolvedAbs = p.startsWith('/');
      }
      const segs = _normalizePosixSegments(resolvedPath.replace(/\\/g, '/').split('/'), !resolvedAbs);
      return (resolvedAbs ? '/' : '') + segs.join('/') || (resolvedAbs ? '/' : '.');
    },
    dirname(p) {
      if (!p) return '.';
      const s = String(p).replace(/\\/g, '/');
      const hasRoot = s.startsWith('/');
      const trimmed = s.length > 1 ? s.replace(/\/+$/, '') : s;
      const idx = trimmed.lastIndexOf('/');
      if (idx === -1) return '.';
      if (idx === 0) return hasRoot ? '/' : '.';
      return trimmed.slice(0, idx);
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
      const root = s.startsWith('/') ? '/' : '';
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

  class EventEmitter {
    constructor() {
      this._events = Object.create(null);
      this._maxListeners = 10;
    }
    setMaxListeners(n) { this._maxListeners = n; return this; }
    getMaxListeners() { return this._maxListeners; }
    on(ev, fn) {
      if (typeof fn !== 'function') return this;
      (this._events[ev] ||= []).push(fn);
      return this;
    }
    addListener(ev, fn) { return this.on(ev, fn); }
    prependListener(ev, fn) {
      if (typeof fn !== 'function') return this;
      (this._events[ev] ||= []).unshift(fn);
      return this;
    }
    once(ev, fn) {
      if (typeof fn !== 'function') return this;
      const wrap = (...args) => {
        this.off(ev, wrap);
        fn.apply(this, args);
      };
      wrap._listener = fn;
      return this.on(ev, wrap);
    }
    off(ev, fn) {
      const list = this._events[ev];
      if (!list) return this;
      this._events[ev] = list.filter(f => f !== fn && f._listener !== fn);
      return this;
    }
    removeListener(ev, fn) { return this.off(ev, fn); }
    removeAllListeners(ev) {
      if (ev === undefined) this._events = Object.create(null);
      else delete this._events[ev];
      return this;
    }
    emit(ev, ...args) {
      const list = this._events[ev];
      if (!list || !list.length) return false;
      for (const fn of list.slice()) fn.apply(this, args);
      return true;
    }
    listeners(ev) { return (this._events[ev] || []).slice(); }
    listenerCount(ev) { return (this._events[ev] || []).length; }
    eventNames() { return Object.keys(this._events); }
  }
  EventEmitter.EventEmitter = EventEmitter;

  const _utf8Enc = new TextEncoder();
  const _utf8Dec = new TextDecoder('utf-8', { fatal: false });

  class PolyfillBuffer extends Uint8Array {
    static isBuffer(b) { return b instanceof PolyfillBuffer || b instanceof Uint8Array; }
    static alloc(size, fill = 0) {
      const buf = new PolyfillBuffer(size);
      if (fill !== 0) buf.fill(typeof fill === 'number' ? fill : String(fill).charCodeAt(0));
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
        const enc = String(encodingOrOffset || 'utf8').toLowerCase();
        if (enc === 'base64' || enc === 'base64url') {
          const b64 = enc === 'base64url' ? val.replace(/-/g, '+').replace(/_/g, '/') : val;
          const bin = atob(b64);
          const out = new PolyfillBuffer(bin.length);
          for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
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
      const enc = String(encoding || 'utf8').toLowerCase();
      if (enc === 'hex') {
        let s = '';
        for (let i = 0; i < slice.length; i++) s += slice[i].toString(16).padStart(2, '0');
        return s;
      }
      if (enc === 'base64') {
        let bin = '';
        for (let i = 0; i < slice.length; i++) bin += String.fromCharCode(slice[i]);
        return btoa(bin);
      }
      if (enc === 'ascii' || enc === 'latin1' || enc === 'binary') {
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
    write(str, offset = 0, length = this.length - offset, encoding = 'utf8') {
      const buf = PolyfillBuffer.from(String(str), encoding);
      const count = Math.min(buf.length, length, this.length - offset);
      this.set(buf.subarray(0, count), offset);
      return count;
    }
  }

  const utilPolyfill = {
    promisify(fn) {
      return function (...args) {
        return new Promise((resolve, reject) => {
          fn.call(this, ...args, (err, ...res) => {
            if (err) reject(err);
            else resolve(res.length > 1 ? res : res[0]);
          });
        });
      };
    },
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
    parse(u) {
      try {
        const parsed = new URL(String(u), 'http://localhost');
        return {
          href: parsed.href,
          protocol: parsed.protocol,
          host: parsed.host,
          hostname: parsed.hostname,
          port: parsed.port,
          pathname: parsed.pathname,
          search: parsed.search,
          query: parsed.search.slice(1),
          hash: parsed.hash,
        };
      } catch (_) {
        return { href: String(u || ''), pathname: String(u || '') };
      }
    },
    format(obj) { return typeof obj === 'string' ? obj : (obj?.href || ''); },
    resolve(from, to) { try { return new URL(to, from).href; } catch (_) { return to; } },
    pathToFileURL(p) { return new URL('file://' + pathPolyfill.resolve(p)); },
    fileURLToPath(u) { return (u instanceof URL ? u : new URL(u)).pathname; },
  };

  const plat = typeof navigator !== 'undefined' ? (navigator.platform || '') : '';
  const nodePlat = /Mac/i.test(plat) ? 'darwin' : (/Win/i.test(plat) ? 'win32' : 'linux');

  const osPolyfill = {
    platform: () => nodePlat,
    type: () => (nodePlat === 'darwin' ? 'Darwin' : (nodePlat === 'win32' ? 'Windows_NT' : 'Linux')),
    EOL: '\n',
  };

  const frozenProcess = Object.freeze({
    env: Object.freeze({ NODE_ENV: 'production' }),
    platform: nodePlat,
    arch: 'x64',
    version: 'v20.0.0',
    versions: Object.freeze({}),
    cwd: () => '/',
    nextTick(fn, ...args) { Promise.resolve().then(() => fn(...args)); },
  });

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
})();
