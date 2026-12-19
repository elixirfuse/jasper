/* ═══════════════════════════════════════════════════════
   JASPER UI — plugins/node_stream.js
   Pure-JS Node `stream` polyfill (zero IPC, zero OS access).
   Built on window.__jasperNodeEvents (EventEmitter) and Buffer.
   Exposes window.__jasperNodeStream (frozen).
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  const EventEmitter = window.__jasperNodeEvents;

  function _getBuffer() {
    return window.__jasperNodePolyfills?.Buffer || Uint8Array;
  }

  function _toChunk(chunk, encoding) {
    if (chunk === null || chunk === undefined) return chunk;
    const Buf = _getBuffer();
    if (typeof chunk === 'string') {
      return encoding && Buf.from ? Buf.from(chunk, encoding) : chunk;
    }
    if (chunk instanceof Uint8Array) return chunk;
    if (ArrayBuffer.isView(chunk)) {
      return new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    }
    if (chunk instanceof ArrayBuffer) return new Uint8Array(chunk);
    return chunk;
  }

  class Stream extends EventEmitter {
    pipe(dest, options) {
      const source = this;
      const end = !options || options.end !== false;

      function ondata(chunk) {
        if (dest.writable && dest.write(chunk) === false && source.pause) {
          source.pause();
        }
      }
      function ondrain() {
        if (source.readable && source.resume) source.resume();
      }
      function onend() {
        if (end && !dest.destroyed && typeof dest.end === 'function') dest.end();
        cleanup();
      }
      function onclose() {
        cleanup();
      }
      function cleanup() {
        source.removeListener('data', ondata);
        source.removeListener('end', onend);
        source.removeListener('close', onclose);
        if (typeof dest.removeListener === 'function') {
          dest.removeListener('drain', ondrain);
          dest.removeListener('close', onclose);
        }
      }

      source.on('data', ondata);
      source.on('end', onend);
      source.on('close', onclose);
      if (typeof dest.on === 'function') {
        dest.on('drain', ondrain);
        dest.on('close', onclose);
      }
      if (typeof dest.emit === 'function') dest.emit('pipe', source);
      if (typeof source.resume === 'function') source.resume();
      return dest;
    }
  }

  class Readable extends Stream {
    constructor(options) {
      super();
      this.readable = true;
      this.readableEnded = false;
      this.destroyed = false;
      this._objectMode = !!(options && options.objectMode);
      this._encoding = (options && options.encoding) || null;
      this._decoder = this._encoding ? new TextDecoder(this._encoding) : null;
      this._buffer = [];
      this._ended = false;
      this._flowing = false;
      this._paused = false;
      this._readFn = (options && typeof options.read === 'function') ? options.read : null;
      this._destroyFn = (options && typeof options.destroy === 'function') ? options.destroy : null;
      this._reading = false;
      this._emittedClose = false;
      this._draining = false;

      if (this._encoding) this.setEncoding(this._encoding);
    }

    get readableLength() {
      if (this._objectMode) return this._buffer.length;
      let total = 0;
      for (const c of this._buffer) total += (c && typeof c.length === 'number') ? c.length : 0;
      return total;
    }

    get isPaused() {
      return this._paused || !this._flowing;
    }

    setEncoding(enc) {
      this._encoding = String(enc || 'utf8').toLowerCase();
      if (this._encoding === 'utf8' || this._encoding === 'utf-8') {
        this._decoder = new TextDecoder('utf-8');
      } else {
        this._decoder = null;
      }
      return this;
    }

    _decode(chunk) {
      if (!this._encoding || this._objectMode || typeof chunk === 'string') return chunk;
      if (this._decoder && chunk instanceof Uint8Array) {
        return this._decoder.decode(chunk, { stream: true });
      }
      const Buf = _getBuffer();
      const b = Buf.from ? Buf.from(chunk) : new Uint8Array(chunk);
      return b.toString ? b.toString(this._encoding) : new TextDecoder().decode(b);
    }

    _read(size) {
      if (this._readFn) this._readFn.call(this, size);
    }

    push(chunk, encoding) {
      if (this.destroyed) return false;
      if (chunk === null) {
        this._ended = true;
        if (this._decoder && !this._objectMode) {
          const tail = this._decoder.decode();
          if (tail) this._buffer.push(tail);
        }
        this._maybeFlush();
        return false;
      }
      const val = this._objectMode ? chunk : this._decode(_toChunk(chunk, encoding));
      if (val === '' && !this._objectMode && this._encoding) return !this._paused;
      this._buffer.push(val);
      if (this._flowing) {
        this._flushFlowing();
      } else {
        this.emit('readable');
      }
      return !this._paused;
    }

    read(n) {
      if (this.destroyed) return null;
      if (this._buffer.length === 0) {
        if (!this._ended && !this._reading) {
          this._reading = true;
          try { this._read(n); } finally { this._reading = false; }
        }
        if (this._buffer.length === 0) {
          if (this._ended && !this.readableEnded) this._finishEnd();
          return null;
        }
      }
      if (this._objectMode) {
        const item = this._buffer.shift();
        if (this._buffer.length === 0 && this._ended) this._finishEnd();
        return item;
      }
      const first = this._buffer[0];
      if (typeof first === 'string' || n === undefined || n === null) {
        const out = this._buffer.shift();
        if (this._buffer.length === 0 && this._ended) this._finishEnd();
        return out;
      }
      const Buf = _getBuffer();
      const chunks = [];
      let got = 0;
      while (this._buffer.length && got < n) {
        const head = this._buffer[0];
        const need = n - got;
        if (head.length <= need) {
          chunks.push(this._buffer.shift());
          got += head.length;
        } else {
          chunks.push(head.subarray(0, need));
          this._buffer[0] = head.subarray(need);
          got += need;
        }
      }
      if (this._buffer.length === 0 && this._ended) this._finishEnd();
      return chunks.length === 1 ? chunks[0] : (Buf.concat ? Buf.concat(chunks) : chunks[0]);
    }

    _maybeFlush() {
      if (this._flowing) {
        this._flushFlowing();
      } else if (this._buffer.length > 0) {
        this.emit('readable');
      } else {
        this._finishEnd();
      }
    }

    _flushFlowing() {
      if (this._draining) return;
      this._draining = true;
      queueMicrotask(() => {
        this._draining = false;
        while (this._flowing && !this.destroyed && this._buffer.length > 0) {
          const chunk = this._buffer.shift();
          this.emit('data', chunk);
        }
        if (this._ended && !this.destroyed && this._buffer.length === 0 && !this.readableEnded) {
          this._finishEnd();
        }
      });
    }

    _finishEnd() {
      if (this.readableEnded) return;
      this.readableEnded = true;
      this.readable = false;
      this.emit('end');
      if (!this._emittedClose) {
        this._emittedClose = true;
        this.emit('close');
      }
    }

    on(event, listener) {
      super.on(event, listener);
      if (event === 'data' && !this._paused) {
        this._flowing = true;
        this._flushFlowing();
      }
      return this;
    }

    pause() {
      this._paused = true;
      this._flowing = false;
      return this;
    }

    resume() {
      this._paused = false;
      this._flowing = true;
      if (!this._ended && !this._reading) {
        this._reading = true;
        try { this._read(); } finally { this._reading = false; }
      }
      this._flushFlowing();
      return this;
    }

    destroy(err) {
      if (this.destroyed) return this;
      this.destroyed = true;
      this.readable = false;
      this._buffer.length = 0;
      const done = (e) => {
        if (e) this.emit('error', e);
        if (!this._emittedClose) {
          this._emittedClose = true;
          this.emit('close');
        }
      };
      if (this._destroyFn) this._destroyFn.call(this, err, done);
      else queueMicrotask(() => done(err));
      return this;
    }

    async *[Symbol.asyncIterator]() {
      const queue = [];
      let done = false;
      let err = null;
      let waiter = null;

      const wake = () => {
        if (waiter) { const w = waiter; waiter = null; w(); }
      };
      const onData = (c) => { queue.push(c); wake(); };
      const onEnd = () => { done = true; wake(); };
      const onError = (e) => { err = e; done = true; wake(); };
      const onClose = () => { done = true; wake(); };

      this.on('data', onData);
      this.once('end', onEnd);
      this.once('error', onError);
      this.once('close', onClose);
      try {
        while (true) {
          while (queue.length) yield queue.shift();
          if (err) throw err;
          if (done) return;
          await new Promise((r) => { waiter = r; });
        }
      } finally {
        this.removeListener('data', onData);
        this.removeListener('end', onEnd);
        this.removeListener('error', onError);
        this.removeListener('close', onClose);
      }
    }

    static from(iterable, options) {
      const opts = { objectMode: true, ...(options || {}) };
      const r = new Readable(opts);
      (async () => {
        try {
          if (typeof iterable === 'string' || iterable instanceof Uint8Array) {
            r.push(iterable);
          } else {
            for await (const item of iterable) {
              if (r.destroyed) return;
              r.push(item);
            }
          }
          r.push(null);
        } catch (err) {
          r.destroy(err);
        }
      })();
      return r;
    }
  }

  class Writable extends Stream {
    constructor(options) {
      super();
      this.writable = true;
      this.writableEnded = false;
      this.writableFinished = false;
      this.destroyed = false;
      this._objectMode = !!(options && options.objectMode);
      this._writeFn = (options && typeof options.write === 'function') ? options.write : null;
      this._finalFn = (options && typeof options.final === 'function') ? options.final : null;
      this._destroyFn = (options && typeof options.destroy === 'function') ? options.destroy : null;
      this._corked = 0;
      this._queue = [];
      this._writing = false;
      this._emittedClose = false;
    }

    _write(_chunk, _encoding, cb) {
      if (this._writeFn) this._writeFn.call(this, _chunk, _encoding, cb);
      else cb();
    }

    _final(cb) {
      if (this._finalFn) this._finalFn.call(this, cb);
      else cb();
    }

    cork() { this._corked++; }

    uncork() {
      if (this._corked > 0) this._corked--;
      if (this._corked === 0) this._processQueue();
    }

    write(chunk, encodingOrCb, cb) {
      const encoding = typeof encodingOrCb === 'string' ? encodingOrCb : 'utf8';
      const callback = typeof encodingOrCb === 'function' ? encodingOrCb : cb;
      if (this.destroyed || this.writableEnded) {
        const err = new Error('write after end');
        err.code = 'ERR_STREAM_WRITE_AFTER_END';
        if (typeof callback === 'function') callback(err);
        else this.emit('error', err);
        return false;
      }
      const data = this._objectMode ? chunk : _toChunk(chunk, encoding);
      this._queue.push({ data, encoding, callback });
      if (this._corked === 0) this._processQueue();
      return !this._writing && this._queue.length === 0;
    }

    _processQueue() {
      if (this._writing || this.destroyed || this._corked > 0) return;
      const item = this._queue.shift();
      if (!item) {
        if (this.writableEnded && !this.writableFinished) this._runFinal();
        else this.emit('drain');
        return;
      }
      this._writing = true;
      this._write(item.data, item.encoding, (err) => {
        this._writing = false;
        if (err) {
          if (typeof item.callback === 'function') item.callback(err);
          this.emit('error', err);
          return;
        }
        if (typeof item.callback === 'function') item.callback(null);
        this._processQueue();
      });
    }

    _runFinal() {
      this._final((err) => {
        if (err) { this.emit('error', err); return; }
        this.writableFinished = true;
        this.writable = false;
        this.emit('finish');
        if (!this._emittedClose) {
          this._emittedClose = true;
          this.emit('close');
        }
      });
    }

    end(chunkOrCb, encodingOrCb, cb) {
      let chunk, encoding = 'utf8', callback;
      if (typeof chunkOrCb === 'function') { callback = chunkOrCb; }
      else {
        chunk = chunkOrCb;
        if (typeof encodingOrCb === 'function') callback = encodingOrCb;
        else { encoding = encodingOrCb || 'utf8'; callback = cb; }
      }
      if (typeof callback === 'function') this.once('finish', callback);
      if (chunk !== undefined && chunk !== null && !this.writableEnded) {
        this.write(chunk, encoding);
      }
      this.writableEnded = true;
      this._corked = 0;
      this._processQueue();
      return this;
    }

    destroy(err) {
      if (this.destroyed) return this;
      this.destroyed = true;
      this.writable = false;
      this._queue.length = 0;
      const done = (e) => {
        if (e) this.emit('error', e);
        if (!this._emittedClose) {
          this._emittedClose = true;
          this.emit('close');
        }
      };
      if (this._destroyFn) this._destroyFn.call(this, err, done);
      else queueMicrotask(() => done(err));
      return this;
    }
  }

  class Duplex extends Readable {
    constructor(options) {
      super(options);
      this._w = new Writable(options);
      this.writable = true;
      this._w.on('drain', () => this.emit('drain'));
      this._w.on('finish', () => this.emit('finish'));
      this._w.on('error', (e) => this.emit('error', e));
      this._w.on('close', () => {
        this.writable = false;
        if (this.readableEnded && !this._emittedClose) {
          this._emittedClose = true;
          this.emit('close');
        }
      });
    }
    get writableEnded() { return this._w.writableEnded; }
    get writableFinished() { return this._w.writableFinished; }
    cork() { this._w.cork(); }
    uncork() { this._w.uncork(); }
    write(chunk, encOrCb, cb) { return this._w.write(chunk, encOrCb, cb); }
    end(chunkOrCb, encOrCb, cb) { this._w.end(chunkOrCb, encOrCb, cb); return this; }
    destroy(err) {
      if (this.destroyed) return this;
      super.destroy(err);
      this._w.destroy();
      return this;
    }
  }

  class Transform extends Duplex {
    constructor(options) {
      const selfRef = { current: null };
      super({
        ...options,
        write(chunk, encoding, cb) {
          selfRef.current._transform(chunk, encoding, (err, data) => {
            if (data !== undefined && data !== null) selfRef.current.push(data);
            cb(err);
          });
        },
        final(cb) {
          selfRef.current._flush((err, data) => {
            if (data !== undefined && data !== null) selfRef.current.push(data);
            if (!err) selfRef.current.push(null);
            cb(err);
          });
        },
      });
      selfRef.current = this;
      this._transformFn = (options && typeof options.transform === 'function') ? options.transform : null;
      this._flushFn = (options && typeof options.flush === 'function') ? options.flush : null;
    }
    _transform(chunk, encoding, cb) {
      if (this._transformFn) this._transformFn.call(this, chunk, encoding, cb);
      else cb(null, chunk);
    }
    _flush(cb) {
      if (this._flushFn) this._flushFn.call(this, cb);
      else cb();
    }
  }

  class PassThrough extends Transform {
    _transform(chunk, _encoding, cb) { cb(null, chunk); }
  }

  function finished(stream, optsOrCb, cb) {
    const callback = typeof optsOrCb === 'function' ? optsOrCb : cb;
    let settled = false;
    const done = (err) => {
      if (settled) return;
      settled = true;
      cleanup();
      if (typeof callback === 'function') callback(err || undefined);
    };
    const onError = (err) => done(err);
    const onClose = () => done();
    const onEnd = () => { if (!stream.writable || stream.writableFinished) done(); };
    const onFinish = () => { if (!stream.readable || stream.readableEnded) done(); };
    const cleanup = () => {
      if (typeof stream.removeListener !== 'function') return;
      stream.removeListener('error', onError);
      stream.removeListener('close', onClose);
      stream.removeListener('end', onEnd);
      stream.removeListener('finish', onFinish);
    };
    stream.once('error', onError);
    stream.once('close', onClose);
    stream.once('end', onEnd);
    stream.once('finish', onFinish);
    return cleanup;
  }

  function pipeline(...args) {
    const last = args[args.length - 1];
    const hasCb = typeof last === 'function';
    const cb = hasCb ? last : null;
    const streams = hasCb ? args.slice(0, -1) : args;
    if (streams.length < 2) {
      const err = new TypeError('pipeline requires at least two streams');
      if (cb) { queueMicrotask(() => cb(err)); return undefined; }
      throw err;
    }
    let failed = false;
    const fail = (err) => {
      if (failed) return;
      failed = true;
      for (const s of streams) {
        if (s && !s.destroyed && typeof s.destroy === 'function') s.destroy();
      }
      if (cb) cb(err);
    };
    for (let i = 0; i < streams.length; i++) {
      streams[i].once('error', fail);
      if (i < streams.length - 1) streams[i].pipe(streams[i + 1]);
    }
    const tail = streams[streams.length - 1];
    finished(tail, (err) => { if (!failed && cb) cb(err); });
    return tail;
  }

  const promises = Object.freeze({
    pipeline: (...streams) => new Promise((resolve, reject) => {
      pipeline(...streams, (err) => (err ? reject(err) : resolve()));
    }),
    finished: (stream, opts) => new Promise((resolve, reject) => {
      finished(stream, opts, (err) => (err ? reject(err) : resolve()));
    }),
  });

  window.__jasperNodeStream = Object.freeze({
    Stream,
    Readable,
    Writable,
    Duplex,
    Transform,
    PassThrough,
    pipeline,
    finished,
    promises,
  });
})();
