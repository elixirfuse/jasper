/* ═══════════════════════════════════════════════════════
   JASPER UI — plugins/node_zlib.js
   Bounded async + streaming Node `zlib` polyfill backed by the browser's
   CompressionStream / DecompressionStream (gzip, deflate, deflate-raw) and
   node_stream.js. Zero IPC, zero native code, zero OS access.

   Security: every decompression/compression path enforces a hard output byte
   cap (default 32 MiB; callers may request less, never more than 64 MiB) to
   block zip-bomb OOMs. Sync and brotli APIs throw ERR_NOT_SUPPORTED.
   Exposes window.__jasperNodeZlib (frozen).
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  const DEFAULT_MAX_OUTPUT_BYTES = 32 * 1024 * 1024;
  const HARD_MAX_OUTPUT_BYTES = 64 * 1024 * 1024;

  function _err(Ctor, code, message) {
    const err = new Ctor(message);
    err.code = code;
    return err;
  }

  function _notSupported(name) {
    return () => {
      throw _err(Error, 'ERR_NOT_SUPPORTED',
        `zlib.${name} is not supported in Jasper: use async or streaming gzip/deflate/inflate`);
    };
  }

  function _maxOutput(opts) {
    const req = opts && typeof opts.maxOutputLength === 'number'
      ? opts.maxOutputLength
      : DEFAULT_MAX_OUTPUT_BYTES;
    if (!Number.isFinite(req) || req <= 0) {
      throw _err(RangeError, 'ERR_OUT_OF_RANGE', 'maxOutputLength must be a positive number');
    }
    return Math.min(Math.floor(req), HARD_MAX_OUTPUT_BYTES);
  }

  function _getBuffer() {
    return window.__jasperNodePolyfills?.Buffer || Uint8Array;
  }

  function _toBytes(input) {
    const Buf = _getBuffer();
    if (typeof input === 'string') return Buf.from ? Buf.from(input, 'utf8') : new TextEncoder().encode(input);
    if (input instanceof Uint8Array) return input;
    if (ArrayBuffer.isView(input)) return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
    if (input instanceof ArrayBuffer) return new Uint8Array(input);
    throw _err(TypeError, 'ERR_INVALID_ARG_TYPE',
      'The "buffer" argument must be of type string or an instance of Buffer, TypedArray, or DataView');
  }

  function _wrapBuffer(chunks, totalLen) {
    const Buf = _getBuffer();
    if (Buf.concat) return Buf.concat(chunks, totalLen);
    const out = new Uint8Array(totalLen);
    let off = 0;
    for (const c of chunks) { out.set(c, off); off += c.length; }
    return out;
  }

  function _limitError(limit) {
    return _err(RangeError, 'ERR_BUFFER_OUT_OF_BOUNDS',
      `zlib output exceeds max length (${limit} bytes)`);
  }

  function _makeWebStream(format, compress) {
    const Ctor = compress ? globalThis.CompressionStream : globalThis.DecompressionStream;
    if (typeof Ctor !== 'function') {
      throw _err(Error, 'ERR_NOT_SUPPORTED',
        `zlib: ${compress ? 'CompressionStream' : 'DecompressionStream'} is unavailable in this environment`);
    }
    return new Ctor(format);
  }

  function _sniffUnzipFormat(bytes) {
    if (bytes.length >= 2 && bytes[0] === 0x1f && bytes[1] === 0x8b) return 'gzip';
    return 'deflate';
  }

  async function _runWebZlib(format, compress, input, opts) {
    const maxLen = _maxOutput(opts);
    const bytes = _toBytes(input);
    const fmt = format === 'unzip' ? _sniffUnzipFormat(bytes) : format;
    const transform = _makeWebStream(fmt, compress);
    const writer = transform.writable.getWriter();
    const reader = transform.readable.getReader();

    const writePromise = (async () => {
      try {
        await writer.write(bytes);
        await writer.close();
      } catch (err) {
        try { await reader.cancel(err); } catch (_) {}
        throw err;
      }
    })();

    const chunks = [];
    let total = 0;
    try {
      while (true) {
        const { value, done } = await reader.read();
        if (done) break;
        if (!value || value.length === 0) continue;
        total += value.length;
        if (total > maxLen) {
          const limitErr = _limitError(maxLen);
          try { await reader.cancel(limitErr); } catch (_) {}
          try { await writer.abort(limitErr); } catch (_) {}
          throw limitErr;
        }
        chunks.push(value);
      }
      await writePromise;
    } catch (err) {
      writePromise.catch(() => {});
      throw err;
    }
    return _wrapBuffer(chunks, total);
  }

  function _asyncOp(format, compress) {
    return function (buf, optsOrCb, maybeCb) {
      const hasOpts = typeof optsOrCb !== 'function';
      const opts = hasOpts ? optsOrCb : undefined;
      const cb = hasOpts ? maybeCb : optsOrCb;
      if (typeof cb !== 'function') {
        throw _err(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "callback" argument must be of type function');
      }
      Promise.resolve()
        .then(() => _runWebZlib(format, compress, buf, opts))
        .then(res => cb(null, res), err => cb(err));
    };
  }

  function _createTransform(format, compress, opts) {
    const { Transform } = window.__jasperNodeStream;
    const maxLen = _maxOutput(opts);
    const Buf = _getBuffer();

    let webStream = null;
    let writer = null;
    let readDone = null;
    let emitted = 0;
    let failed = null;
    let self = null;

    function _start(fmt) {
      webStream = _makeWebStream(fmt, compress);
      writer = webStream.writable.getWriter();
      const reader = webStream.readable.getReader();
      readDone = (async () => {
        try {
          while (true) {
            const { value, done } = await reader.read();
            if (done) break;
            if (!value || value.length === 0) continue;
            emitted += value.length;
            if (emitted > maxLen) {
              failed = _limitError(maxLen);
              try { await reader.cancel(failed); } catch (_) {}
              try { await writer.abort(failed); } catch (_) {}
              return;
            }
            self.push(Buf.from ? Buf.from(value) : value);
          }
        } catch (err) {
          if (!failed) failed = err;
        }
      })();
    }

    self = new Transform({
      transform(chunk, _encoding, cb) {
        if (failed) { cb(failed); return; }
        let bytes;
        try {
          bytes = _toBytes(chunk);
          if (!webStream) {
            const fmt = format === 'unzip' ? _sniffUnzipFormat(bytes) : format;
            _start(fmt);
          }
        } catch (err) {
          failed = err;
          cb(err);
          return;
        }
        writer.write(bytes).then(
          () => cb(failed || null),
          (err) => { if (!failed) failed = err; cb(failed); },
        );
      },
      flush(cb) {
        if (failed) { cb(failed); return; }
        if (!webStream) { cb(); return; }
        writer.close()
          .then(() => readDone)
          .then(() => cb(failed || null))
          .catch((err) => cb(failed || err));
      },
      destroy(err, cb) {
        const reason = err || failed;
        if (writer) {
          try { writer.abort(reason).catch(() => {}); } catch (_) {}
        }
        cb(reason);
      },
    });
    return self;
  }

  const constants = Object.freeze({
    Z_NO_FLUSH: 0,
    Z_PARTIAL_FLUSH: 1,
    Z_SYNC_FLUSH: 2,
    Z_FULL_FLUSH: 3,
    Z_FINISH: 4,
    Z_BLOCK: 5,
    Z_OK: 0,
    Z_STREAM_END: 1,
    Z_NO_COMPRESSION: 0,
    Z_BEST_SPEED: 1,
    Z_BEST_COMPRESSION: 9,
    Z_DEFAULT_COMPRESSION: -1,
    Z_DEFAULT_STRATEGY: 0,
    Z_MIN_WINDOWBITS: 8,
    Z_MAX_WINDOWBITS: 15,
    Z_DEFAULT_WINDOWBITS: 15,
    Z_MIN_CHUNK: 64,
    Z_DEFAULT_CHUNK: 16384,
    Z_DEFAULT_MEMLEVEL: 8,
  });

  const mod = {
    constants,
    DEFAULT_MAX_OUTPUT_BYTES,
    gzip: _asyncOp('gzip', true),
    gunzip: _asyncOp('gzip', false),
    deflate: _asyncOp('deflate', true),
    inflate: _asyncOp('deflate', false),
    deflateRaw: _asyncOp('deflate-raw', true),
    inflateRaw: _asyncOp('deflate-raw', false),
    unzip: _asyncOp('unzip', false),
    createGzip: (opts) => _createTransform('gzip', true, opts),
    createGunzip: (opts) => _createTransform('gzip', false, opts),
    createDeflate: (opts) => _createTransform('deflate', true, opts),
    createInflate: (opts) => _createTransform('deflate', false, opts),
    createDeflateRaw: (opts) => _createTransform('deflate-raw', true, opts),
    createInflateRaw: (opts) => _createTransform('deflate-raw', false, opts),
    createUnzip: (opts) => _createTransform('unzip', false, opts),
    // Internal promise helper used by require('jasper').compress
    _runPromise: (format, compress, input, opts) => _runWebZlib(format, compress, input, opts),
  };

  for (const name of [
    'gzipSync', 'gunzipSync', 'deflateSync', 'inflateSync',
    'deflateRawSync', 'inflateRawSync', 'unzipSync',
    'brotliCompress', 'brotliCompressSync', 'brotliDecompress', 'brotliDecompressSync',
    'createBrotliCompress', 'createBrotliDecompress',
  ]) {
    mod[name] = _notSupported(name);
  }

  window.__jasperNodeZlib = Object.freeze(mod);
})();
