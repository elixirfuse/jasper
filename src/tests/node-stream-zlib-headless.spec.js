// Pure-JS Node `stream` and bounded Web-CompressionStream `zlib` tests.
const { test, expect } = require('@playwright/test');

test.beforeEach(({ page }) => page.addInitScript({ path: require.resolve('./plugin-script-helper.js') }));

test.beforeEach(async ({ page }) => {
  await page.goto('/index.html');
});

test('stream provides Readable, Writable, Transform, PassThrough, pipeline, and async iteration', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const s = _evalPlugin('module.exports = require("node:stream");', 'stream-probe', '', null);
    const upper = new s.Transform({
      transform(chunk, _enc, cb) {
        cb(null, String(chunk).toUpperCase());
      },
    });
    const pt = new s.PassThrough();
    const collected = [];
    const sink = new s.Writable({
      write(chunk, _enc, cb) { collected.push(String(chunk)); cb(); },
    });
    const src = s.Readable.from(['hello ', 'jasper']);
    await s.promises.pipeline(src, upper, pt, sink);

    const iterSrc = s.Readable.from(['a', 'b', 'c']);
    const iterated = [];
    for await (const item of iterSrc) iterated.push(item);

    return { piped: collected.join(''), iterated };
  });
  expect(r).toEqual({ piped: 'HELLO JASPER', iterated: ['a', 'b', 'c'] });
});

test('zlib round-trips async & streaming gzip/deflate/deflateRaw/unzip and enforces output cap', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const z = _evalPlugin('module.exports = require("zlib");', 'zlib-probe', '', null);
    const s = _evalPlugin('module.exports = require("stream");', 'zlib-probe', '', null);
    const input = 'jasper compression test '.repeat(200);
    const runCb = (fn, data, opts) => new Promise((res, rej) => {
      const cb = (err, out) => err ? rej(err) : res(out);
      if (opts) fn(data, opts, cb); else fn(data, cb);
    });

    const gz = await runCb(z.gzip, input);
    const ungz = (await runCb(z.gunzip, gz)).toString('utf8');
    const df = await runCb(z.deflate, input);
    const indf = (await runCb(z.inflate, df)).toString('utf8');
    const dr = await runCb(z.deflateRaw, input);
    const indr = (await runCb(z.inflateRaw, dr)).toString('utf8');
    const uzGz = (await runCb(z.unzip, gz)).toString('utf8');
    const uzDf = (await runCb(z.unzip, df)).toString('utf8');

    // Zip-bomb defense: maxOutputLength aborts decompression.
    let bombCode = 'none';
    try {
      await runCb(z.gunzip, gz, { maxOutputLength: 64 });
    } catch (e) {
      bombCode = e.code || e.name;
    }

    // Streaming round-trip through Transform streams.
    const src = s.Readable.from([input]);
    const comp = z.createGzip();
    const decomp = z.createGunzip();
    const outChunks = [];
    const sink = new s.Writable({
      write(chunk, _enc, cb) { outChunks.push(chunk); cb(); },
    });
    await s.promises.pipeline(src, comp, decomp, sink);
    const streamed = window.__jasperNodePolyfills.Buffer.concat(outChunks).toString('utf8');

    // Sync & brotli APIs refuse with ERR_NOT_SUPPORTED.
    const refused = {};
    for (const name of ['gzipSync', 'gunzipSync', 'deflateSync', 'inflateSync', 'brotliCompressSync', 'brotliDecompress']) {
      try { z[name](input); refused[name] = 'ran'; } catch (e) { refused[name] = e.code; }
    }

    return {
      compressedSmaller: gz.length < input.length,
      ungzMatch: ungz === input,
      indfMatch: indf === input,
      indrMatch: indr === input,
      uzGzMatch: uzGz === input,
      uzDfMatch: uzDf === input,
      streamedMatch: streamed === input,
      bombCode,
      refused,
    };
  });
  expect(r.compressedSmaller).toBe(true);
  expect(r.ungzMatch).toBe(true);
  expect(r.indfMatch).toBe(true);
  expect(r.indrMatch).toBe(true);
  expect(r.uzGzMatch).toBe(true);
  expect(r.uzDfMatch).toBe(true);
  expect(r.streamedMatch).toBe(true);
  expect(r.bombCode).toBe('ERR_BUFFER_OUT_OF_BOUNDS');
  for (const [k, v] of Object.entries(r.refused)) expect(v, k).toBe('ERR_NOT_SUPPORTED');
});

// Evaluates `fn(stream module, helpers)` in the page. `within` turns a promise
// that never settles into the string 'hung'.
async function withStream(page, fn) {
  return page.evaluate(async (src) => {
    const s = _evalPlugin('module.exports = require("stream");', 'stream-probe', '', null);
    const within = (p) => Promise.race([
      Promise.resolve(p), new Promise((r) => setTimeout(() => r('hung'), 500)),
    ]);
    const tick = (ms = 0) => new Promise((r) => setTimeout(r, ms));
    return (0, eval)(`(${src})`)(s, { within, tick, Buffer: window.__jasperNodePolyfills.Buffer });
  }, fn.toString());
}

test('a Readable with read() is pulled by data, for await, pipe and readable', async ({ page }) => {
  const r = await withStream(page, async (s, { within, tick }) => {
    const out = {};
    let calls = 0;
    const syncSrc = () => { let n = 0; return new s.Readable({ read() { this.push(n < 3 ? `c${n++}` : null); } }); };
    const asyncSrc = () => {
      let n = 0;
      return new s.Readable({ read() { calls++; setTimeout(() => this.push(n < 3 ? `c${n++}` : null), 1); } });
    };
    const byData = (src) => new Promise((res) => {
      const got = [];
      src.on('data', (c) => got.push(String(c)));
      src.on('end', () => res(got.join()));
    });
    const byIter = async (src) => { const got = []; for await (const c of src) got.push(String(c)); return got.join(); };
    const byPipe = (src) => new Promise((res) => {
      const got = [];
      src.pipe(new s.Writable({ write(c, _e, cb) { got.push(new TextDecoder().decode(c instanceof Uint8Array ? c : new TextEncoder().encode(c))); cb(); } }))
        .on('finish', () => res(got.join()));
    });
    // One read() per event, the other usual way to consume 'readable'.
    const byReadable = (src) => new Promise((res) => {
      const got = [];
      src.on('readable', () => { const c = src.read(); if (c !== null) got.push(String(c)); });
      src.on('end', () => res(got.join()));
    });
    for (const [name, use] of Object.entries({ byData, byIter, byPipe, byReadable })) {
      out[name] = [await within(use(syncSrc())), await within(use(asyncSrc()))];
    }
    out.asyncCalls = calls; // four chunks-or-end for each of the four readers

    class Counter extends s.Readable {
      constructor() { super({ objectMode: true }); this._buffer = 'mine'; this.n = 0; }
      _read(size) { this.size = size; this.push({ n: this.n++ }); }
    }
    // A source without an end: `break` must leave it, and stop it.
    const endless = new Counter();
    const seen = [];
    for await (const o of endless) { seen.push(o.n); if (o.n === 2) break; }
    out.endless = [seen.join(), endless.destroyed, endless.size > 0, endless._buffer];
    // push() reports a full buffer, the exit of `while (this.push(x))`.
    let pushed = 0;
    const greedy = new s.Readable({ objectMode: true, read() { while (this.push(++pushed)) { /* until full */ } } });
    out.greedy = [greedy.read(), pushed < 1000];

    const p = new s.PassThrough();
    out.isPaused = [p.isPaused(), p.pause().isPaused(), p.resume().isPaused()];
    const boom = new s.Readable({ read() { throw new Error('boom'); } });
    out.throwing = await within((async () => { for await (const _ of boom) { /* none */ } })().catch((e) => e.message));
    await tick();
    return out;
  });
  const all = 'c0,c1,c2';
  expect(r).toEqual({
    byData: [all, all], byIter: [all, all], byPipe: [all, all], byReadable: [all, all],
    asyncCalls: 16,
    endless: ['0,1,2', true, true, 'mine'],
    greedy: [1, true],
    isPaused: [false, true, false],
    throwing: 'boom',
  });
});

test('a Duplex sends written data to its own _write, _final and options.write', async ({ page }) => {
  const r = await withStream(page, async (s, { within }) => {
    const out = {};
    class Conn extends s.Duplex {
      constructor() { super(); this.got = []; }
      _read() {}
      _write(chunk, _enc, cb) { this.got.push(String.fromCharCode(...chunk)); cb(); }
      _final(cb) { this.got.push('final'); cb(); }
    }
    const conn = new Conn();
    conn.write('hi');
    conn.end('bye');
    await within(new Promise((res) => conn.on('finish', res)));
    out.subclass = conn.got;

    let self = null;
    const d = new s.Duplex({ write(_c, _e, cb) { self = this; cb(); }, read() {} });
    d.write('x');
    out.thisIsDuplex = self === d;

    // _final in a Transform runs before the flush, and both run.
    const order = [];
    class T extends s.Transform {
      _transform(c, _e, cb) { cb(null, c); }
      _final(cb) { order.push('final'); cb(); }
      _flush(cb) { order.push('flush'); cb(null, 'tail'); }
    }
    const t = new T();
    const text = [];
    t.on('data', (c) => text.push(typeof c === 'string' ? c : String.fromCharCode(...c)));
    t.end('head');
    out.closed = await within(new Promise((res) => t.on('close', () => res('closed'))));
    out.transform = [order.join(), text.join('+')];

    // Pre-class libraries call the constructor on their own object.
    const { inherits } = window.__jasperNodePolyfills.util;
    function Old(opts) { if (!(this instanceof Old)) return new Old(opts); s.Transform.call(this, opts); }
    inherits(Old, s.Transform);
    Old.prototype._transform = function (c, _e, cb) { cb(null, String(c).toUpperCase()); };
    const old = Old({ objectMode: true });
    const upper = [];
    old.on('data', (c) => upper.push(c));
    old.end('abc');
    await within(new Promise((res) => old.on('end', res)));
    function OldStream() { s.call(this); }
    inherits(OldStream, s);
    out.inherits = [upper.join(), old instanceof s.Readable, typeof new OldStream().pipe];
    return out;
  });
  expect(r).toEqual({
    subclass: ['hi', 'bye', 'final'],
    thisIsDuplex: true,
    closed: 'closed',
    transform: ['final,flush', 'head+tail'],
    inherits: ['ABC', true, 'function'],
  });
});

test('finish and end reach a listener added late, and finished() settles on a stream that is over', async ({ page }) => {
  const r = await withStream(page, async (s, { within, tick }) => {
    const out = {};
    const sink = () => new s.Writable({ write(_c, _e, cb) { cb(); } });
    const w = sink();
    w.end('data');
    out.lateFinish = await within(new Promise((res) => w.on('finish', () => res('finish'))));
    out.finishedAfter = await within(s.promises.finished(w).then(() => 'ok'));

    const empty = new s.Readable();
    empty.push(null);
    await tick(5);
    out.unread = [empty.readableEnded, empty.readable];
    out.emptyIter = await within((async () => { let n = 0; for await (const _ of empty) n++; return n; })());
    out.finishedRead = await within(s.promises.finished(empty).then(() => 'ok'));

    const late = new s.Readable();
    late.push('a');
    late.push(null);
    late.read();
    out.lateEnd = await within(new Promise((res) => late.on('end', () => res('end'))));

    const broken = new s.Readable();
    broken.destroy(new Error('gone'));
    await tick(5);
    out.finishedBroken = await within(s.promises.finished(broken).then(() => 'ok', (e) => e.message));
    out.iterBroken = await within((async () => { for await (const _ of broken) { /* none */ } })().catch((e) => e.message));

    // The last stream of a pipeline may be one nobody reads.
    out.pipeline = await within(s.promises.pipeline(s.Readable.from(['a']), new s.PassThrough()).then(() => 'ok'));
    return out;
  });
  expect(r).toEqual({
    lateFinish: 'finish', finishedAfter: 'ok', unread: [false, true], emptyIter: 0, finishedRead: 'ok',
    lateEnd: 'end', finishedBroken: 'gone', iterBroken: 'gone', pipeline: 'ok',
  });
});

test('setEncoding and the encoding option carry split bytes to the next chunk', async ({ page }) => {
  const r = await withStream(page, async (s, { Buffer }) => {
    const bytes = Buffer.from([0x68, 0xc3, 0xa9, 0x20, 0xff, 0xfe, 0x21]);
    const cut = [bytes.subarray(0, 2), bytes.subarray(2, 3), bytes.subarray(3)];
    const read = async (stream, chunks) => {
      let text = '';
      stream.on('data', (c) => { text += c; });
      const end = new Promise((res) => stream.on('end', res));
      for (const c of chunks) stream.push(c);
      stream.push(null);
      await end;
      return text;
    };
    const out = {};
    for (const enc of ['base64', 'base64url', 'hex', 'latin1']) {
      const viaSet = new s.Readable();
      viaSet.setEncoding(enc);
      const want = bytes.toString(enc);
      out[enc] = [await read(viaSet, cut) === want, await read(new s.Readable({ encoding: enc }), cut) === want];
    }
    const utf8 = new s.Readable({ encoding: 'utf8' });
    out.utf8 = await read(utf8, [Buffer.from([0x68, 0xc3]), Buffer.from([0xa9])]);
    const wide = new s.Readable({ encoding: 'utf16le' });
    out.utf16le = await read(wide, [Buffer.from([0x61]), Buffer.from([0x00, 0x62, 0x00])]);
    // Set after data arrived: what is waiting is decoded as well.
    const lateSet = new s.Readable();
    lateSet.push(Buffer.from('hell'));
    lateSet.setEncoding('base64');
    out.late = await read(lateSet, [Buffer.from('o')]);
    try { new s.Readable().setEncoding('nope'); } catch (e) { out.unknown = e.code; }
    return out;
  });
  const ok = [true, true];
  expect(r).toEqual({
    base64: ok, base64url: ok, hex: ok, latin1: ok, utf8: 'h\u00e9', utf16le: 'ab', late: 'aGVsbG8=',
    unknown: 'ERR_UNKNOWN_ENCODING',
  });
});

// The first two spin the page for ever when they fail (test timeout).
test('an empty chunk and a dead pipe destination do not spin, and a failed write settles its waiters', async ({ page }) => {
  const r = await withStream(page, async (s, { within, tick }) => {
    const out = {};
    const text = (c) => (typeof c === 'string' ? c : new TextDecoder().decode(c));

    // read() says "nothing right now" until a timer has had its turn.
    const sleepy = () => {
      let ready = false;
      let sent = false;
      setTimeout(() => { ready = true; }, 10);
      return new s.Readable({ read() {
        if (!ready) this.push('');
        else if (sent) this.push(null);
        else { sent = true; this.push('late'); }
      } });
    };
    const got = [];
    const flowing = sleepy();
    flowing.on('data', (c) => got.push(text(c)));
    await within(new Promise((res) => flowing.on('end', res)));
    for await (const c of sleepy()) got.push(text(c));
    out.sleepy = got;

    // A destination that stops half-way stops the endless source too.
    let pulled = 0;
    const endless = new s.Readable({ read() { pulled++; this.push('x'); } });
    let taken = 0;
    const few = new s.Writable({ write(_c, _e, cb) { if (++taken === 3) this.destroy(); cb(); } });
    endless.pipe(few);
    await tick(20);
    out.deadDest = [taken, pulled < 10, endless.isPaused()];

    // One read() per 'readable', with several chunks already there.
    const ready = new s.Readable({ objectMode: true });
    for (const n of [1, 2, 3]) ready.push(n);
    ready.push(null);
    const each = [];
    ready.on('readable', () => { const v = ready.read(); if (v !== null) each.push(v); });
    out.oneByOne = [await within(new Promise((res) => ready.on('end', () => res('end')))), each];

    // The write fails: the queued write and end() hear of it, nothing more is written.
    const written = [];
    const bad = new s.Writable({ write(c, _e, cb) { written.push(text(c)); setTimeout(() => cb(new Error('disk')), 1); } });
    const log = [];
    for (const ev of ['error', 'finish', 'close']) bad.on(ev, (e) => log.push(e ? `${ev}:${e.message}` : ev));
    const cbs = Promise.all([
      new Promise((res) => bad.write('a', (e) => res(e?.message))),
      new Promise((res) => bad.write('b', (e) => res(e?.message))),
      new Promise((res) => bad.end((e) => res(e?.message))),
    ]);
    out.waiters = await within(cbs);
    await tick(5);
    out.failed = [written, log];
    out.after = await within(new Promise((res) => bad.write('c', (e) => res(e?.message))));

    const duplex = new s.Duplex({ read() {}, write(_c, _e, cb) { cb(new Error('half')); } });
    const dlog = [];
    for (const ev of ['error', 'close']) duplex.on(ev, (e) => dlog.push(e ? `${ev}:${e.message}` : ev));
    duplex.write('x');
    await tick(5);
    out.duplex = dlog;
    return out;
  });
  expect(r).toEqual({
    sleepy: ['late', 'late'],
    deadDest: [3, true, true],
    oneByOne: ['end', [1, 2, 3]],
    waiters: ['disk', 'disk', 'disk'],
    failed: [['a'], ['error:disk', 'close']],
    after: 'disk',
    duplex: ['error:half', 'close'],
  });
});
