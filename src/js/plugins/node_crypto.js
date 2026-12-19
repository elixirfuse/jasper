/* ═══════════════════════════════════════════════════════
   JASPER UI — plugins/node_crypto.js
   Restricted Node `crypto` for plugins (user decision, 2026-12-18: Copilot
   requires it at eval). Only what any page script can already do with Web
   Crypto: random values, the page's own `crypto`/`subtle`, synchronous
   digests (pure JS, because Web Crypto's digest is async and Node's is not)
   and a constant-time compare, plus pure-JS RFC 2104 createHmac. No IPC, no native code, no key storage.
   Members that would need more (ciphers, signing, key objects, KDFs,
   Diffie-Hellman) throw ERR_NOT_SUPPORTED. Never add a member with native or
   key-storage capability (AGENTS.md, plugin compat scanner rule).

   Exposed as window.__jasperNodeCrypto(Buffer); node_polyfills.js (loaded
   after this file) builds the module with its Buffer and maps
   require('crypto') / require('node:crypto') to it.
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  const webcrypto = globalThis.crypto;

  function _err(Ctor, code, message) {
    const err = new Ctor(message);
    err.code = code;
    return err;
  }

  function _notSupported(name) {
    return () => {
      throw _err(Error, 'ERR_NOT_SUPPORTED',
        `crypto.${name} is not supported in Jasper: plugins get a Web Crypto equivalent subset of Node's crypto`);
    };
  }

  // ── Digests ─────────────────────────────────────────────────────────
  // One streaming Merkle-Damgard driver; each algorithm supplies its block
  // size, initial state, compression function and output width.

  const _rotl = (x, n) => (x << n) | (x >>> (32 - n));
  const _be32 = (b, o) => (b[o] << 24) | (b[o + 1] << 16) | (b[o + 2] << 8) | b[o + 3];

  const MD5_K = new Int32Array([
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
  ]);
  const MD5_S = [7, 12, 17, 22, 5, 9, 14, 20, 4, 11, 16, 23, 6, 10, 15, 21];
  const _w = new Int32Array(80);
  const _wl = new Int32Array(80);

  function md5Compress(s, b, o) {
    for (let i = 0; i < 16; i++) {
      const j = o + i * 4;
      _w[i] = b[j] | (b[j + 1] << 8) | (b[j + 2] << 16) | (b[j + 3] << 24);
    }
    let a = s[0], bb = s[1], c = s[2], d = s[3];
    for (let i = 0; i < 64; i++) {
      let f, g;
      if (i < 16) { f = (bb & c) | (~bb & d); g = i; }
      else if (i < 32) { f = (d & bb) | (~d & c); g = (5 * i + 1) & 15; }
      else if (i < 48) { f = bb ^ c ^ d; g = (3 * i + 5) & 15; }
      else { f = c ^ (bb | ~d); g = (7 * i) & 15; }
      const t = d;
      d = c;
      c = bb;
      bb = (bb + _rotl((a + f + MD5_K[i] + _w[g]) | 0, MD5_S[(i >> 4) * 4 + (i & 3)])) | 0;
      a = t;
    }
    s[0] = (s[0] + a) | 0; s[1] = (s[1] + bb) | 0; s[2] = (s[2] + c) | 0; s[3] = (s[3] + d) | 0;
  }

  function sha1Compress(s, b, o) {
    for (let i = 0; i < 16; i++) _w[i] = _be32(b, o + i * 4);
    for (let i = 16; i < 80; i++) _w[i] = _rotl(_w[i - 3] ^ _w[i - 8] ^ _w[i - 14] ^ _w[i - 16], 1);
    let a = s[0], bb = s[1], c = s[2], d = s[3], e = s[4];
    for (let i = 0; i < 80; i++) {
      let f, k;
      if (i < 20) { f = (bb & c) | (~bb & d); k = 0x5a827999; }
      else if (i < 40) { f = bb ^ c ^ d; k = 0x6ed9eba1; }
      else if (i < 60) { f = (bb & c) | (bb & d) | (c & d); k = 0x8f1bbcdc; }
      else { f = bb ^ c ^ d; k = 0xca62c1d6; }
      const t = (_rotl(a, 5) + f + e + k + _w[i]) | 0;
      e = d; d = c; c = _rotl(bb, 30); bb = a; a = t;
    }
    s[0] = (s[0] + a) | 0; s[1] = (s[1] + bb) | 0; s[2] = (s[2] + c) | 0;
    s[3] = (s[3] + d) | 0; s[4] = (s[4] + e) | 0;
  }

  // SHA-2 constants are derived, not transcribed: the first 64 bits of the
  // fractional parts of the cube roots (round constants) and square roots
  // (initial values) of the first primes (FIPS 180-4 §4.2.3, §5.3). Exact
  // BigInt integer roots, computed on first use so boot pays nothing.
  let _sha2 = null;
  function _sha2Constants() {
    if (_sha2) return _sha2;
    const primes = [];
    for (let n = 2; primes.length < 80; n++) {
      if (primes.every(p => n % p !== 0)) primes.push(n);
    }
    const iroot = (n, k) => {
      const kb = BigInt(k);
      let x = 1n << BigInt(Math.ceil(n.toString(2).length / k));
      for (;;) {
        const y = ((kb - 1n) * x + n / x ** (kb - 1n)) / kb;
        if (y >= x) return x;
        x = y;
      }
    };
    const frac64 = (p, k) => iroot(BigInt(p) << BigInt(64 * k), k) & 0xffffffffffffffffn;
    const split = (vals) => {
      const out = new Int32Array(vals.length * 2);
      vals.forEach((v, i) => { out[2 * i] = Number(v >> 32n) | 0; out[2 * i + 1] = Number(v & 0xffffffffn) | 0; });
      return out;
    };
    const k512 = split(primes.map(p => frac64(p, 3)));
    const iv512 = split(primes.slice(0, 8).map(p => frac64(p, 2)));
    const iv384 = split(primes.slice(8, 16).map(p => frac64(p, 2)));
    const k256 = new Int32Array(64);
    for (let i = 0; i < 64; i++) k256[i] = k512[2 * i];
    const iv256 = new Int32Array(8);
    for (let i = 0; i < 8; i++) iv256[i] = iv512[2 * i];
    _sha2 = { k512, iv512, iv384, k256, iv256 };
    return _sha2;
  }

  function sha256Compress(s, b, o) {
    const K = _sha2.k256;
    for (let i = 0; i < 16; i++) _w[i] = _be32(b, o + i * 4);
    for (let i = 16; i < 64; i++) {
      const x = _w[i - 15], y = _w[i - 2];
      const s0 = ((x >>> 7) | (x << 25)) ^ ((x >>> 18) | (x << 14)) ^ (x >>> 3);
      const s1 = ((y >>> 17) | (y << 15)) ^ ((y >>> 19) | (y << 13)) ^ (y >>> 10);
      _w[i] = (_w[i - 16] + s0 + _w[i - 7] + s1) | 0;
    }
    let a = s[0], bb = s[1], c = s[2], d = s[3], e = s[4], f = s[5], g = s[6], h = s[7];
    for (let i = 0; i < 64; i++) {
      const S1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const t1 = (h + S1 + ((e & f) ^ (~e & g)) + K[i] + _w[i]) | 0;
      const S0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const t2 = (S0 + ((a & bb) ^ (a & c) ^ (bb & c))) | 0;
      h = g; g = f; f = e; e = (d + t1) | 0; d = c; c = bb; bb = a; a = (t1 + t2) | 0;
    }
    s[0] = (s[0] + a) | 0; s[1] = (s[1] + bb) | 0; s[2] = (s[2] + c) | 0; s[3] = (s[3] + d) | 0;
    s[4] = (s[4] + e) | 0; s[5] = (s[5] + f) | 0; s[6] = (s[6] + g) | 0; s[7] = (s[7] + h) | 0;
  }

  // SHA-512 on 32-bit halves: state and schedule are [hi, lo] pairs, and a
  // sum is carried from the unsigned low words (each below 2^32, so a sum of
  // five stays exact in a double).
  const TWO32 = 0x100000000;
  function sha512Compress(s, b, o) {
    const K = _sha2.k512;
    for (let i = 0; i < 16; i++) { _w[i] = _be32(b, o + i * 8); _wl[i] = _be32(b, o + i * 8 + 4); }
    for (let i = 16; i < 80; i++) {
      let h = _w[i - 15], l = _wl[i - 15];
      const s0h = ((h >>> 1) | (l << 31)) ^ ((h >>> 8) | (l << 24)) ^ (h >>> 7);
      const s0l = ((l >>> 1) | (h << 31)) ^ ((l >>> 8) | (h << 24)) ^ ((l >>> 7) | (h << 25));
      h = _w[i - 2]; l = _wl[i - 2];
      const s1h = ((h >>> 19) | (l << 13)) ^ ((l >>> 29) | (h << 3)) ^ (h >>> 6);
      const s1l = ((l >>> 19) | (h << 13)) ^ ((h >>> 29) | (l << 3)) ^ ((l >>> 6) | (h << 26));
      const lo = (s1l >>> 0) + (_wl[i - 7] >>> 0) + (s0l >>> 0) + (_wl[i - 16] >>> 0);
      _wl[i] = lo | 0;
      _w[i] = (s1h + _w[i - 7] + s0h + _w[i - 16] + Math.floor(lo / TWO32)) | 0;
    }
    let ah = s[0], al = s[1], bh = s[2], bl = s[3], ch = s[4], cl = s[5], dh = s[6], dl = s[7];
    let eh = s[8], el = s[9], fh = s[10], fl = s[11], gh = s[12], gl = s[13], hh = s[14], hl = s[15];
    for (let i = 0; i < 80; i++) {
      const S1h = ((eh >>> 14) | (el << 18)) ^ ((eh >>> 18) | (el << 14)) ^ ((el >>> 9) | (eh << 23));
      const S1l = ((el >>> 14) | (eh << 18)) ^ ((el >>> 18) | (eh << 14)) ^ ((eh >>> 9) | (el << 23));
      const chh = (eh & fh) ^ (~eh & gh), chl = (el & fl) ^ (~el & gl);
      const t1l = (hl >>> 0) + (S1l >>> 0) + (chl >>> 0) + (K[2 * i + 1] >>> 0) + (_wl[i] >>> 0);
      const t1h = hh + S1h + chh + K[2 * i] + _w[i] + Math.floor(t1l / TWO32);
      const S0h = ((ah >>> 28) | (al << 4)) ^ ((al >>> 2) | (ah << 30)) ^ ((al >>> 7) | (ah << 25));
      const S0l = ((al >>> 28) | (ah << 4)) ^ ((ah >>> 2) | (al << 30)) ^ ((ah >>> 7) | (al << 25));
      const mjh = (ah & bh) ^ (ah & ch) ^ (bh & ch), mjl = (al & bl) ^ (al & cl) ^ (bl & cl);
      const t2l = (S0l >>> 0) + (mjl >>> 0);
      const t2h = S0h + mjh + Math.floor(t2l / TWO32);
      hh = gh; hl = gl; gh = fh; gl = fl; fh = eh; fl = el;
      const el2 = (dl >>> 0) + (t1l % TWO32);
      eh = (dh + t1h + Math.floor(el2 / TWO32)) | 0; el = el2 | 0;
      dh = ch; dl = cl; ch = bh; cl = bl; bh = ah; bl = al;
      const al2 = (t1l % TWO32) + (t2l % TWO32);
      ah = (t1h + t2h + Math.floor(al2 / TWO32)) | 0; al = al2 | 0;
    }
    const add = (i, h, l) => {
      const lo = (s[i + 1] >>> 0) + (l >>> 0);
      s[i] = (s[i] + h + Math.floor(lo / TWO32)) | 0;
      s[i + 1] = lo | 0;
    };
    add(0, ah, al); add(2, bh, bl); add(4, ch, cl); add(6, dh, dl);
    add(8, eh, el); add(10, fh, fl); add(12, gh, gl); add(14, hh, hl);
  }

  // blockSize, length-field bytes, little-endian (MD5 only), output bytes.
  const ALGORITHMS = {
    md5: { block: 64, lenBytes: 8, le: true, out: 16, compress: md5Compress,
      init: () => new Int32Array([0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476]) },
    sha1: { block: 64, lenBytes: 8, le: false, out: 20, compress: sha1Compress,
      init: () => new Int32Array([0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0]) },
    sha256: { block: 64, lenBytes: 8, le: false, out: 32, compress: sha256Compress,
      init: () => _sha2Constants().iv256.slice() },
    sha384: { block: 128, lenBytes: 16, le: false, out: 48, compress: sha512Compress,
      init: () => _sha2Constants().iv384.slice() },
    sha512: { block: 128, lenBytes: 16, le: false, out: 64, compress: sha512Compress,
      init: () => _sha2Constants().iv512.slice() },
  };
  const HASHES = Object.keys(ALGORITHMS);

  // Node takes OpenSSL names case-insensitively, with or without the dash
  // (`SHA256`, `sha-256`).
  function _algorithm(name) {
    const key = typeof name === 'string' ? name.toLowerCase().replace(/^sha-/, 'sha') : '';
    if (!Object.prototype.hasOwnProperty.call(ALGORITHMS, key)) {
      if (typeof name !== 'string') {
        throw _err(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "algorithm" argument must be of type string');
      }
      throw _err(Error, 'ERR_NOT_SUPPORTED',
        `Digest method not supported: "${name}" (Jasper provides ${HASHES.join(', ')})`);
    }
    return ALGORITHMS[key];
  }

  window.__jasperNodeCrypto = function createNodeCrypto(Buffer) {
    const _latin1 = (str) => {
      const out = Buffer.alloc(str.length);
      for (let i = 0; i < str.length; i++) out[i] = str.charCodeAt(i) & 0xff;
      return out;
    };

    function _bytes(data, encoding, argName) {
      if (typeof data === 'string') {
        const enc = String(encoding || 'utf8').toLowerCase();
        if (enc === 'latin1' || enc === 'binary' || enc === 'ascii') return _latin1(data);
        if (['utf8', 'utf-8', 'hex', 'base64', 'base64url'].includes(enc)) return Buffer.from(data, enc);
        throw _err(TypeError, 'ERR_UNKNOWN_ENCODING', `Unknown encoding: ${encoding}`);
      }
      if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
      throw _err(TypeError, 'ERR_INVALID_ARG_TYPE',
        `The "${argName}" argument must be of type string or an instance of Buffer, TypedArray, or DataView`);
    }

    function _encode(buf, encoding) {
      if (encoding === undefined || encoding === 'buffer') return buf;
      const enc = String(encoding).toLowerCase();
      if (enc === 'base64url') return buf.toString('base64').replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
      return buf.toString(enc);
    }

    class Hash {
      constructor(algorithm) {
        const alg = _algorithm(algorithm);
        this._alg = alg;
        this._state = alg.init();
        this._block = new Uint8Array(alg.block);
        this._used = 0; this._total = 0; this._done = false; // buffered bytes, bytes seen
      }

      update(data, encoding) {
        if (this._done) throw _err(Error, 'ERR_CRYPTO_HASH_FINALIZED', 'Digest already called');
        const bytes = _bytes(data, encoding, 'data');
        const { block: size, compress } = this._alg;
        const len = bytes.length;
        let i = 0;
        this._total += len;
        if (this._used > 0) {
          i = Math.min(size - this._used, len);
          this._block.set(bytes.subarray(0, i), this._used);
          this._used += i;
          if (this._used < size) return this;
          compress(this._state, this._block, 0);
          this._used = 0;
        }
        for (; i + size <= len; i += size) compress(this._state, bytes, i);
        if (i < len) {
          this._block.set(bytes.subarray(i), 0);
          this._used = len - i;
        }
        return this;
      }

      digest(encoding) {
        if (this._done) throw _err(Error, 'ERR_CRYPTO_HASH_FINALIZED', 'Digest already called');
        this._done = true;
        const { block: size, lenBytes, le, out, compress } = this._alg;
        const blk = this._block;
        let used = this._used;
        blk[used++] = 0x80;
        if (used > size - lenBytes) {
          blk.fill(0, used);
          compress(this._state, blk, 0);
          used = 0;
        }
        blk.fill(0, used);
        // Message length in bits, as a 64-bit integer (SHA-384/512 have a
        // 128-bit field whose high half stays zero for any real input).
        const bits = this._total * 8;
        const hi = Math.floor(bits / TWO32), lo = bits >>> 0;
        const view = new DataView(blk.buffer, blk.byteOffset, blk.byteLength);
        if (le) { view.setUint32(size - 8, lo, true); view.setUint32(size - 4, hi, true); }
        else { view.setUint32(size - 8, hi, false); view.setUint32(size - 4, lo, false); }
        compress(this._state, blk, 0);
        const result = Buffer.alloc(out);
        const outView = new DataView(result.buffer, result.byteOffset, result.byteLength);
        for (let i = 0; i < out / 4; i++) outView.setInt32(i * 4, this._state[i], le);
        return _encode(result, encoding);
      }
    }

    // ── RFC 2104 HMAC (pure JS over the existing Hash class) ─────────────
    class Hmac {
      constructor(algorithm, key) {
        const alg = _algorithm(algorithm);
        const raw = _bytes(key, 'utf8', 'key');
        const size = alg.block;
        const k = new Uint8Array(size);
        if (raw.length > size) {
          const hashed = new Hash(algorithm).update(raw).digest();
          k.set(hashed);
        } else {
          k.set(raw);
        }
        const ipad = new Uint8Array(size);
        this._opad = new Uint8Array(size);
        for (let i = 0; i < size; i++) {
          ipad[i] = k[i] ^ 0x36;
          this._opad[i] = k[i] ^ 0x5c;
        }
        this._algorithm = algorithm;
        this._inner = new Hash(algorithm).update(ipad);
        this._done = false;
      }

      update(data, encoding) {
        if (this._done) throw _err(Error, 'ERR_CRYPTO_HASH_FINALIZED', 'Digest already called');
        this._inner.update(data, encoding);
        return this;
      }

      digest(encoding) {
        if (this._done) throw _err(Error, 'ERR_CRYPTO_HASH_FINALIZED', 'Digest already called');
        this._done = true;
        const innerDigest = this._inner.digest();
        return new Hash(this._algorithm).update(this._opad).update(innerDigest).digest(encoding);
      }
    }

    // ── Randomness: the page's own CSPRNG ──────────────────────────────
    function _fillRandom(view) {
      // getRandomValues refuses more than 65,536 bytes per call.
      for (let off = 0; off < view.length; off += 65536) {
        webcrypto.getRandomValues(view.subarray(off, Math.min(off + 65536, view.length)));
      }
      return view;
    }

    function randomBytes(size, callback) {
      if (typeof size !== 'number' || !Number.isInteger(size) || size < 0 || size > 0x7fffffff) {
        throw _err(RangeError, 'ERR_OUT_OF_RANGE',
          `The value of "size" is out of range. It must be >= 0 && <= 2147483647. Received ${size}`);
      }
      const buf = _fillRandom(Buffer.alloc(size));
      if (typeof callback === 'function') {
        setTimeout(() => callback(null, buf), 0);
        return undefined;
      }
      return buf;
    }

    function randomFillSync(buf, offset = 0, size) {
      if (!ArrayBuffer.isView(buf) && !(buf instanceof ArrayBuffer)) {
        throw _err(TypeError, 'ERR_INVALID_ARG_TYPE',
          'The "buf" argument must be an instance of ArrayBuffer or ArrayBufferView');
      }
      const all = buf instanceof ArrayBuffer
        ? new Uint8Array(buf)
        : new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
      const end = size === undefined ? all.length : offset + size;
      if (!Number.isInteger(offset) || offset < 0 || !Number.isInteger(end) || end > all.length || end < offset) {
        throw _err(RangeError, 'ERR_OUT_OF_RANGE', 'The value of "offset" or "size" is out of range');
      }
      _fillRandom(all.subarray(offset, end));
      return buf;
    }

    function randomUUID() {
      const b = _fillRandom(new Uint8Array(16));
      b[6] = (b[6] & 0x0f) | 0x40; // version 4
      b[8] = (b[8] & 0x3f) | 0x80; // RFC 4122 variant
      const h = Array.from(b, x => x.toString(16).padStart(2, '0')).join('');
      return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
    }

    function timingSafeEqual(a, b) {
      const view = (x, name) => {
        if (x instanceof ArrayBuffer) return new Uint8Array(x);
        if (ArrayBuffer.isView(x)) return new Uint8Array(x.buffer, x.byteOffset, x.byteLength);
        throw _err(TypeError, 'ERR_INVALID_ARG_TYPE',
          `The "${name}" argument must be an instance of ArrayBuffer, Buffer, TypedArray, or DataView`);
      };
      const x = view(a, 'buf1'), y = view(b, 'buf2');
      if (x.length !== y.length) {
        throw _err(RangeError, 'ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH', 'Input buffers must have the same byte length');
      }
      let diff = 0;
      for (let i = 0; i < x.length; i++) diff |= x[i] ^ y[i];
      return diff === 0;
    }

    const mod = {
      createHash: (algorithm) => new Hash(algorithm),
      Hash,
      createHmac: (algorithm, key) => new Hmac(algorithm, key),
      Hmac,
      getHashes: () => HASHES.slice(),
      randomBytes,
      randomFillSync,
      randomUUID,
      getRandomValues: (array) => webcrypto.getRandomValues(array),
      timingSafeEqual,
      webcrypto,
      subtle: webcrypto?.subtle,
    };
    // Node members that hold keys, run ciphers or derive key material.
    // Present only to fail with a clear reason instead of "not a function".
    for (const name of ('createCipheriv createDecipheriv createSign createVerify sign verify '
      + 'generateKey generateKeySync generateKeyPair generateKeyPairSync createPrivateKey createPublicKey '
      + 'createSecretKey pbkdf2 pbkdf2Sync scrypt scryptSync hkdf hkdfSync createDiffieHellman '
      + 'createDiffieHellmanGroup getDiffieHellman createECDH diffieHellman publicEncrypt publicDecrypt '
      + 'privateEncrypt privateDecrypt').split(' ')) mod[name] = _notSupported(name);
    // Shared by every plugin: frozen so one plugin cannot swap what another's
    // randomBytes or createHash returns.
    return Object.freeze(mod);
  };
})();
