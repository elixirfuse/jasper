/* ═══════════════════════════════════════════════════════
   JASPER UI — plugins/node_http.js
   Client-only Node `http` / `https` shim backed by Rust's gated streaming
   HTTP proxy (`plugin_request_url_stream`, `plugin_abort_http_stream`).
   Inherits GateResolver redirect/DNS checks, local/LAN native dialogs,
   global blocked_hosts, and Settings > Connections logging.
   Server APIs (`createServer`, `Server`) throw ERR_NOT_SUPPORTED.
   Exposes window.__jasperNodeHttpFor(pluginId, defaultProtocol) and
   window.__jasperNodeHttpAbortPlugin(pluginId).
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  const MAX_REQUEST_BODY_BYTES = 16 * 1024 * 1024;
  let _streamSeq = 0;
  const _activeStreams = new Map(); // stream id -> { pluginId, onEvent, release }
  let _listenerReady = null;

  function _getBuffer() {
    return window.__jasperNodePolyfills?.Buffer || Uint8Array;
  }

  function _b64ToBuffer(b64) {
    const Buf = _getBuffer();
    if (!b64) return Buf.alloc ? Buf.alloc(0) : new Uint8Array(0);
    if (Buf.from) return Buf.from(b64, 'base64');
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }

  function _notSupported(name) {
    const err = new Error(`[plugins] http.${name}: listening servers are not supported in Jasper`);
    err.code = 'ERR_NOT_SUPPORTED';
    throw err;
  }

  function _ensureStreamListener() {
    if (_listenerReady) return _listenerReady;
    const listen = typeof window.listenThisWindow === 'function'
      ? window.listenThisWindow
      : window.__TAURI__?.event?.listen;
    if (typeof listen !== 'function') return Promise.resolve();
    _listenerReady = listen('plugin://http-stream', (ev) => {
      const p = ev && ev.payload;
      if (!p || !p.streamId) return;
      _activeStreams.get(p.streamId)?.onEvent(p);
    }).catch((err) => {
      _listenerReady = null;
      console.warn('[plugins] http stream listener failed:', err);
    });
    return _listenerReady;
  }

  function _abortOnBackend(streamId) {
    if (!window.__TAURI__?.core?.invoke) return;
    window.__TAURI__.core.invoke('plugin_abort_http_stream', { streamId }).catch(() => {});
  }

  // An unloaded plugin's streams stop, and its handlers hear nothing more.
  function _abortPlugin(pluginId) {
    for (const [sid, stream] of [..._activeStreams]) {
      if (stream.pluginId !== pluginId) continue;
      _activeStreams.delete(sid);
      stream.release();
      _abortOnBackend(sid);
    }
  }

  function _connReset(message) {
    const err = new Error(message);
    err.code = 'ECONNRESET';
    return err;
  }

  function _basicAuth(auth) {
    const bytes = new TextEncoder().encode(String(auth));
    let bin = '';
    for (const b of bytes) bin += String.fromCharCode(b);
    return `Basic ${btoa(bin)}`;
  }

  function _parseTarget(urlOrOpts, optsOrCb, cb, defaultProtocol) {
    let opts = {};
    let callback;
    if (typeof urlOrOpts === 'string' || urlOrOpts instanceof URL) {
      const u = urlOrOpts instanceof URL ? urlOrOpts : new URL(urlOrOpts);
      opts = {
        protocol: u.protocol,
        hostname: u.hostname,
        port: u.port,
        path: u.pathname + u.search,
        auth: u.username || u.password ? `${decodeURIComponent(u.username)}:${decodeURIComponent(u.password)}` : undefined,
      };
      if (typeof optsOrCb === 'function') callback = optsOrCb;
      else if (optsOrCb && typeof optsOrCb === 'object') {
        Object.assign(opts, optsOrCb);
        callback = cb;
      }
    } else if (urlOrOpts && typeof urlOrOpts === 'object') {
      Object.assign(opts, urlOrOpts);
      callback = typeof optsOrCb === 'function' ? optsOrCb : cb;
    }
    const protocol = opts.protocol || defaultProtocol || 'https:';
    if (protocol !== 'http:' && protocol !== 'https:') {
      const err = new Error(`Protocol "${protocol}" not supported. Expected "http:" or "https:"`);
      err.code = 'ERR_INVALID_PROTOCOL';
      throw err;
    }
    const hostname = opts.hostname || opts.host || 'localhost';
    const hostPart = hostname.includes(':') && !hostname.startsWith('[') && !opts.hostname
      ? hostname
      : (opts.port ? `${hostname}:${opts.port}` : hostname);
    const path = opts.path || '/';
    const url = `${protocol}//${hostPart}${path.startsWith('/') ? path : '/' + path}`;
    const method = String(opts.method || 'GET').toUpperCase();
    return { url, method, headers: opts.headers || {}, auth: opts.auth, timeout: opts.timeout, callback };
  }

  function _buildClient(pluginId, defaultProtocol) {
    const { Readable, Writable } = window.__jasperNodeStream;

    class IncomingMessage extends Readable {
      constructor(statusCode, headers) {
        super();
        this.statusCode = statusCode || 0;
        this.statusMessage = STATUS_CODES[this.statusCode] || '';
        this.headers = headers || {};
        this.rawHeaders = [];
        for (const [k, v] of Object.entries(this.headers)) {
          this.rawHeaders.push(k, String(v));
        }
        this.httpVersion = '1.1';
        this.complete = false;
        this.aborted = false;
        this._req = null;
      }

      // Nobody wants the rest: stop the download too.
      _destroy(err, cb) {
        if (!this.complete) {
          this.aborted = true;
          this.emit('aborted');
        }
        this._req?._stopStream();
        cb(err);
      }
    }

    class ClientRequest extends Writable {
      constructor(parsed) {
        super();
        this._parsed = parsed;
        this.method = parsed.method;
        this.path = parsed.url;
        this._headers = new Map();
        for (const [k, v] of Object.entries(parsed.headers || {})) {
          if (v !== undefined) this._headers.set(k.toLowerCase(), { name: k, value: String(v) });
        }
        this._bodyChunks = [];
        this._bodyBytes = 0;
        this.aborted = false;
        this.headersSent = false;
        this._streamId = null;
        this._timer = null;
        this._timeoutMs = 0;
        this._res = null;
        this._released = false;
        if (parsed.auth && !this._headers.has('authorization')) {
          this.setHeader('Authorization', _basicAuth(parsed.auth));
        }
        if (typeof parsed.callback === 'function') this.once('response', parsed.callback);
        if (typeof parsed.timeout === 'number' && parsed.timeout > 0) this.setTimeout(parsed.timeout);
      }

      setHeader(name, value) {
        this._headers.set(String(name).toLowerCase(), { name: String(name), value: Array.isArray(value) ? value.join(', ') : String(value) });
        return this;
      }
      getHeader(name) { return this._headers.get(String(name).toLowerCase())?.value; }
      removeHeader(name) { this._headers.delete(String(name).toLowerCase()); }
      getHeaders() {
        const out = Object.create(null);
        for (const [k, v] of this._headers.entries()) out[k] = v.value;
        return out;
      }
      hasHeader(name) { return this._headers.has(String(name).toLowerCase()); }
      flushHeaders() {}

      // Node's timeout is idle time: headers and each chunk start it again.
      setTimeout(ms, cb) {
        if (typeof cb === 'function') this.once('timeout', cb);
        this._timeoutMs = ms > 0 ? ms : 0;
        this._armTimer();
        return this;
      }

      _armTimer() {
        if (this._timer) { clearTimeout(this._timer); this._timer = null; }
        if (this._timeoutMs > 0) {
          this._timer = setTimeout(() => { this._timer = null; this.emit('timeout'); }, this._timeoutMs);
        }
      }

      _clearTimer() {
        this._timeoutMs = 0;
        this._armTimer();
      }

      _write(chunk, encoding, cb) {
        const Buf = _getBuffer();
        const bytes = chunk instanceof Uint8Array
          ? chunk
          : (Buf.from ? Buf.from(String(chunk), encoding || 'utf8') : new TextEncoder().encode(String(chunk)));
        this._bodyBytes += bytes.length;
        if (this._bodyBytes > MAX_REQUEST_BODY_BYTES) {
          const err = new RangeError(`HTTP request body exceeds max size (${MAX_REQUEST_BODY_BYTES} bytes)`);
          err.code = 'ERR_BUFFER_OUT_OF_BOUNDS';
          cb(err);
          return;
        }
        this._bodyChunks.push(bytes);
        cb(null);
      }

      _final(cb) {
        this._dispatch();
        cb(null);
      }

      _cleanupStream() {
        this._clearTimer();
        if (this._streamId) {
          _activeStreams.delete(this._streamId);
          this._streamId = null;
        }
      }

      _stopStream() {
        const sid = this._streamId;
        this._cleanupStream();
        if (sid) _abortOnBackend(sid);
      }

      // The body being sent is not the end of the exchange: 'close' waits for
      // the response (see _respond).
      _autoClose() {}

      _respond(res) {
        this._res = res;
        res._req = this;
        res.once('close', () => { if (!this.destroyed) super._autoClose(); });
        // With no one to read it, the response is thrown away, as in Node.
        if (!this.emit('response', res)) res.resume();
      }

      // The exchange broke. Once there is a response the error belongs to it.
      _fail(err) {
        this._cleanupStream();
        if (this._released) return;
        if (!this._res) this.destroy(err);
        else if (!this._res.complete) this._res.destroy(err);
      }

      _release() {
        this._released = true;
        this._cleanupStream();
      }

      abort() {
        if (this.aborted) return;
        this.aborted = true;
        this.emit('abort');
        this.destroy();
      }

      // A caller waiting on this request must hear that it is over: 'error' on
      // the request before a response, on the response while its body is open.
      destroy(err) {
        if (this.destroyed) return this;
        this._stopStream();
        const res = this._res;
        if (res && !res.complete) res.destroy(err || _connReset('aborted'));
        return super.destroy(err || (res ? undefined : _connReset('socket hang up')));
      }

      async _dispatch() {
        if (this.aborted || this.destroyed) return;
        this.headersSent = true;
        const headersObj = {};
        for (const { name, value } of this._headers.values()) headersObj[name] = value;
        const Buf = _getBuffer();
        const bodyBytes = this._bodyBytes > 0
          ? (Buf.concat ? Buf.concat(this._bodyChunks, this._bodyBytes) : this._bodyChunks[0])
          : null;

        if (window.__TAURI__?.core?.invoke) {
          const sid = `hs-${++_streamSeq}-${Date.now().toString(36)}`;
          this._streamId = sid;
          const onEvent = (ev) => {
            if (ev.kind === 'headers') {
              this._armTimer();
              this._respond(new IncomingMessage(ev.status, ev.headers));
            } else if (ev.kind === 'chunk' && this._res) {
              this._armTimer();
              this._res.push(_b64ToBuffer(ev.dataBase64));
            } else if (ev.kind === 'end') {
              this._cleanupStream();
              if (this._res) {
                this._res.complete = true;
                this._res.push(null);
              }
            } else if (ev.kind === 'error') {
              this._fail(new Error(ev.message || 'HTTP stream error'));
            }
          };
          _activeStreams.set(sid, { pluginId, onEvent, release: () => this._release() });
          // Known by now: the plugin may be unloaded while this waits.
          await _ensureStreamListener();
          if (this.destroyed || this._released) return;
          try {
            await window.__TAURI__.core.invoke('plugin_request_url_stream', {
              pluginId,
              streamId: sid,
              req: {
                url: this._parsed.url,
                method: this.method,
                headers: Object.keys(headersObj).length ? headersObj : null,
                body: null,
                bodyBytes: bodyBytes ? Array.from(bodyBytes) : null,
              },
            });
          } catch (err) {
            this._fail(err instanceof Error ? err : new Error(err?.message || String(err)));
          }
          return;
        }

        // Headless non-Tauri fallback via _requestUrlAs
        try {
          const fn = typeof window._requestUrlAs === 'function' ? window._requestUrlAs : null;
          if (!fn) throw new Error('HTTP client unavailable');
          const resp = await fn(pluginId, {
            url: this._parsed.url,
            method: this.method,
            headers: headersObj,
            body: bodyBytes || undefined,
            throw: false,
          });
          if (this.aborted || this.destroyed) return;
          const res = new IncomingMessage(resp.status, resp.headers);
          this._clearTimer();
          this._respond(res);
          if (resp.arrayBuffer && resp.arrayBuffer.byteLength > 0) {
            const bytes = new Uint8Array(resp.arrayBuffer);
            res.push(Buf.from ? Buf.from(bytes) : bytes);
          }
          res.complete = true;
          res.push(null);
        } catch (err) {
          this._fail(err instanceof Error ? err : new Error(err?.message || String(err)));
        }
      }
    }

    class Agent {
      constructor(opts) { this.options = opts || {}; }
      destroy() {}
    }

    const request = (urlOrOpts, optsOrCb, cb) => new ClientRequest(_parseTarget(urlOrOpts, optsOrCb, cb, defaultProtocol));
    const get = (urlOrOpts, optsOrCb, cb) => {
      const req = request(urlOrOpts, optsOrCb, cb);
      req.end();
      return req;
    };

    return Object.freeze({
      IncomingMessage,
      ClientRequest,
      Agent,
      globalAgent: new Agent(),
      METHODS,
      STATUS_CODES,
      request,
      get,
      createServer: () => _notSupported('createServer'),
      Server: class Server { constructor() { _notSupported('Server'); } },
    });
  }

  const METHODS = Object.freeze(['GET', 'HEAD', 'POST', 'PUT', 'DELETE', 'PATCH', 'OPTIONS', 'TRACE', 'CONNECT']);
  const STATUS_CODES = Object.freeze({
    100: 'Continue', 101: 'Switching Protocols', 200: 'OK', 201: 'Created',
    202: 'Accepted', 204: 'No Content', 206: 'Partial Content',
    301: 'Moved Permanently', 302: 'Found', 304: 'Not Modified',
    307: 'Temporary Redirect', 308: 'Permanent Redirect',
    400: 'Bad Request', 401: 'Unauthorized', 403: 'Forbidden', 404: 'Not Found',
    405: 'Method Not Allowed', 408: 'Request Timeout', 409: 'Conflict',
    413: 'Payload Too Large', 422: 'Unprocessable Entity', 429: 'Too Many Requests',
    500: 'Internal Server Error', 502: 'Bad Gateway', 503: 'Service Unavailable', 504: 'Gateway Timeout',
  });

  window.__jasperNodeHttpFor = _buildClient;
  window.__jasperNodeHttpAbortPlugin = _abortPlugin;
})();
