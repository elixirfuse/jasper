// Pure-JS Node `stream` and bounded Web-CompressionStream `zlib` tests.
const { test, expect } = require('@playwright/test');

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
