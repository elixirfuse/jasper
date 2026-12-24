// Node `crypto` for plugins (node_crypto.js), checked against the real
// index.html script order. User decision 2026-12-18: Copilot requires
// `crypto` at eval, so plugins get a subset that grants nothing beyond Web
// Crypto: random values, sync digests, a constant-time compare. Key, cipher
// and KDF members throw ERR_NOT_SUPPORTED, and the network/process modules
// stay refused.
const { test, expect } = require('@playwright/test');

test.beforeEach(({ page }) => page.addInitScript({ path: require.resolve('./plugin-script-helper.js') }));

// FIPS 180-2 / RFC 1321 vectors; expected values agree with OpenSSL.
const N448 = 'abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq';
const N896 = 'abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu';
const UTF8 = 'héllo wörld ✓ 漢字 🦊';
const VECTORS = {
  md5: {
    empty: 'd41d8cd98f00b204e9800998ecf8427e',
    abc: '900150983cd24fb0d6963f7d28e17f72',
    n448: '8215ef0796a20bcaaae116d3876c664a',
    n896: '03dd8807a93175fb062dfb55dc7d359c',
    million: '7707d6ae4e027c70eea2a935c2296f21',
    utf8: 'a804ab3dfb79769d96b61198ded97000',
  },
  sha1: {
    empty: 'da39a3ee5e6b4b0d3255bfef95601890afd80709',
    abc: 'a9993e364706816aba3e25717850c26c9cd0d89d',
    n448: '84983e441c3bd26ebaae4aa1f95129e5e54670f1',
    n896: 'a49b2446a02c645bf419f995b67091253a04a259',
    million: '34aa973cd4c4daa4f61eeb2bdbad27316534016f',
    utf8: 'dc988b915ec5120f801fd766b6499702c11be951',
  },
  sha256: {
    empty: 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855',
    abc: 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad',
    n448: '248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1',
    n896: 'cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1',
    million: 'cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0',
    utf8: 'c08477022a76516ba06ec9176219a81bab0bbcfe7ed84e56c5619a384f7e7c45',
  },
  sha384: {
    empty: '38b060a751ac96384cd9327eb1b1e36a21fdb71114be07434c0cc7bf63f6e1da274edebfe76f65fbd51ad2f14898b95b',
    abc: 'cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7',
    n448: '3391fdddfc8dc7393707a65b1b4709397cf8b1d162af05abfe8f450de5f36bc6b0455a8520bc4e6f5fe95b1fe3c8452b',
    n896: '09330c33f71147e83d192fc782cd1b4753111b173b3b05d22fa08086e3b0f712fcc7c71a557e2db966c3e9fa91746039',
    million: '9d0e1809716474cb086e834e310a4a1ced149e9c00f248527972cec5704c2a5b07b8b3dc38ecc4ebae97ddd87f3d8985',
    utf8: '4bc7e4bc81e3ef02c34a05f50b4e062caec2a16dce503ebd02c7a98267636bf0676323d2063bc21d58b2ec8c2652837a',
  },
  sha512: {
    empty: 'cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e',
    abc: 'ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f',
    n448: '204a8fc6dda82f0a0ced7beb8e08a41657c16ef468b228a8279be331a703c33596fd15c13b1b07f9aa1d3bea57789ca031ad85c7a71dd70354ec631238ca3445',
    n896: '8e959b75dae313da8cf4f72814fc143f8f7779c6eb9f7fa17299aeadb6889018501d289e4900f7e4331b99dec4b5433ac7d329eeb6dd26545e96e55b874be909',
    million: 'e718483d0ce769644e2e42c7bc15b4638e1f98b13b2044285632a803afa973ebde0ff244877ea60a4cb0432ce577c31beb009c5c2c49aa2e4eadb217ad8cc09b',
    utf8: '66995fbfc00193db0c8962c6b16ab9cd73daa937c69371c1fa5e0632e353c2eb7d2335f5ebb0e8803b286aeb2534dc8293cd8bb261ab03ca58e6c68b1ba3d521',
  },
};

// Evaluates `body` as a plugin bundle and returns its module.exports.
async function evalBundle(page, body) {
  return page.evaluate(src => _evalPlugin(src, 'crypto-probe', '', null), body);
}

test('createHash matches the known vectors, whole and in chunks', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(({ inputs }) => {
    const Buffer = window.__jasperNodePolyfills.Buffer;
    const c = _evalPlugin('module.exports = require("crypto");', 'crypto-probe', '', null);
    const out = { whole: {}, chunked: {}, bufferInput: {} };
    for (const alg of c.getHashes()) {
      out.whole[alg] = {};
      for (const [k, v] of Object.entries(inputs)) out.whole[alg][k] = c.createHash(alg).update(v).digest('hex');
      out.whole[alg].million = c.createHash(alg).update('a'.repeat(1000000)).digest('hex');
      // Every split of the 896-bit input crosses a 64- and a 128-byte block
      // boundary somewhere; repeated, chained updates must equal one update.
      const bytes = new TextEncoder().encode(inputs.n896 + inputs.n448 + inputs.n896);
      const whole = c.createHash(alg).update(bytes).digest('hex');
      const bad = [];
      for (const step of [1, 7, 55, 56, 63, 64, 65, 111, 112, 127, 128, 129]) {
        const h = c.createHash(alg);
        for (let i = 0; i < bytes.length; i += step) h.update(bytes.subarray(i, i + step));
        if (h.digest('hex') !== whole) bad.push(step);
      }
      out.chunked[alg] = bad;
      out.bufferInput[alg] = c.createHash(alg).update(Buffer.from(inputs.abc)).digest('hex')
        === c.createHash(alg).update('616263', 'hex').digest('hex');
    }
    return out;
  }, { inputs: { empty: '', abc: 'abc', n448: N448, n896: N896, utf8: UTF8 } });
  expect(r.whole).toEqual(VECTORS);
  for (const alg of Object.keys(VECTORS)) {
    expect(r.chunked[alg]).toEqual([]);
    expect(r.bufferInput[alg]).toBe(true);
  }
});

test('Hash follows Node: encodings, Buffer digest, chaining, finalization', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(() => {
    const Buffer = window.__jasperNodePolyfills.Buffer;
    const c = _evalPlugin('module.exports = require("node:crypto");', 'crypto-probe', '', null);
    const code = fn => { try { fn(); return 'no throw'; } catch (e) { return e.code || e.name; } };
    const bytes = new Uint8Array([0, 1, 2, 255, 128, 7]);
    const raw = c.createHash('sha256').update(bytes).digest();
    const h = c.createHash('sha1');
    const chained = h.update('a') === h;
    h.update('bc');
    const first = h.digest('hex');
    return {
      hex: c.createHash('sha256').update(bytes).digest('hex'),
      base64: c.createHash('sha256').update(bytes).digest('base64'),
      base64url: c.createHash('sha256').update(bytes).digest('base64url'),
      rawIsLoaderBuffer: raw instanceof Buffer && raw.length === 32,
      rawHex: raw.toString('hex'),
      dataView: c.createHash('md5').update(new DataView(new TextEncoder().encode('abc').buffer)).digest('hex'),
      latin1: c.createHash('md5').update('é', 'latin1').digest('hex')
        === c.createHash('md5').update(new Uint8Array([0xe9])).digest('hex'),
      upperName: c.createHash('SHA256').update('abc').digest('hex') === c.createHash('sha-256').update('abc').digest('hex'),
      chained,
      first,
      digestTwice: code(() => h.digest('hex')),
      updateAfter: code(() => h.update('x')),
      unknownAlg: code(() => c.createHash('sha3-256')),
      badInput: code(() => c.createHash('sha256').update(42)),
    };
  });
  expect(r).toEqual({
    hex: '1193dba7db31d552ad2743412bf24195876b12a9206a1e86efdd9c67e3daeea1',
    base64: 'EZPbp9sx1VKtJ0NBK/JBlYdrEqkgah6G792cZ+Pa7qE=',
    base64url: 'EZPbp9sx1VKtJ0NBK_JBlYdrEqkgah6G792cZ-Pa7qE',
    rawIsLoaderBuffer: true,
    rawHex: '1193dba7db31d552ad2743412bf24195876b12a9206a1e86efdd9c67e3daeea1',
    dataView: '900150983cd24fb0d6963f7d28e17f72',
    latin1: true,
    upperName: true,
    chained: true,
    first: 'a9993e364706816aba3e25717850c26c9cd0d89d',
    digestTwice: 'ERR_CRYPTO_HASH_FINALIZED',
    updateAfter: 'ERR_CRYPTO_HASH_FINALIZED',
    unknownAlg: 'ERR_NOT_SUPPORTED',
    badInput: 'ERR_INVALID_ARG_TYPE',
  });
});

test('randomness, compare and Web Crypto members are the page\'s own', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(async () => {
    const Buffer = window.__jasperNodePolyfills.Buffer;
    const c = _evalPlugin('module.exports = { a: require("crypto"), b: require("node:crypto") };', 'crypto-probe', '', null);
    const { a } = c;
    const code = fn => { try { fn(); return 'no throw'; } catch (e) { return e.code || e.name; } };
    const r1 = a.randomBytes(16), r2 = a.randomBytes(16);
    const big = a.randomBytes(100000);
    const viaCallback = await new Promise(res => a.randomBytes(8, (err, buf) => res(!err && buf.length === 8)));
    const uuids = new Set(Array.from({ length: 50 }, () => a.randomUUID()));
    const fill = new Uint8Array(32);
    a.randomFillSync(fill, 8, 16);
    return {
      sameModule: c.a === c.b,
      frozen: Object.isFrozen(a),
      bytes: [r1 instanceof Buffer, r1.length, r1.toString('hex').length, r1.equals(r2)],
      bigNonZero: big.length === 100000 && big.subarray(70000).some(x => x !== 0),
      viaCallback,
      uuid: [...uuids].every(u => /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(u)) && uuids.size === 50,
      fillEdgesUntouched: fill.subarray(0, 8).every(x => x === 0) && fill.subarray(24).every(x => x === 0),
      getRandomValues: a.getRandomValues(new Uint32Array(4)).length,
      webcrypto: a.webcrypto === window.crypto && a.subtle === window.crypto.subtle,
      safeEqual: [
        a.timingSafeEqual(Buffer.from('abc'), Buffer.from('abc')),
        a.timingSafeEqual(Buffer.from('abc'), Buffer.from('abd')),
        code(() => a.timingSafeEqual(Buffer.from('ab'), Buffer.from('abc'))),
      ],
      badSize: code(() => a.randomBytes(-1)),
    };
  });
  expect(r).toEqual({
    sameModule: true,
    frozen: true,
    bytes: [true, 16, 32, false],
    bigNonZero: true,
    viaCallback: true,
    uuid: true,
    fillEdgesUntouched: true,
    getRandomValues: 4,
    webcrypto: true,
    safeEqual: [true, false, 'ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH'],
    badSize: 'ERR_OUT_OF_RANGE',
  });
});

test('key, cipher and KDF members throw; network and process modules stay refused', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(() => {
    const req = _evalPlugin('module.exports = require;', 'crypto-probe', '', null);
    const c = req('crypto');
    const members = {};
    for (const name of ['createCipheriv', 'createDecipheriv', 'createSign', 'sign',
      'generateKeyPairSync', 'createPrivateKey', 'pbkdf2Sync', 'scryptSync', 'hkdfSync',
      'createECDH', 'publicEncrypt', 'privateDecrypt']) {
      try { c[name](); members[name] = 'no throw'; } catch (e) {
        members[name] = e.code === 'ERR_NOT_SUPPORTED' && e.message.includes('Jasper') ? 'refused' : String(e);
      }
    }
    const modules = {};
    for (const name of ['net', 'node:net', 'tls', 'vm', '@codemirror/collab']) {
      try { req(name); modules[name] = 'loaded'; } catch (e) { modules[name] = e.code; }
    }
    return { members, modules, noKeyStore: typeof c.KeyObject === 'undefined' && typeof c.Cipher === 'undefined' };
  });
  for (const [name, v] of Object.entries(r.members)) expect(v, name).toBe('refused');
  for (const [name, v] of Object.entries(r.modules)) expect(v, name).toBe('JASPER_UNSUPPORTED_MODULE');
  expect(r.noKeyStore).toBe(true);
});

// RFC 2202 / RFC 4231 vectors for pure-JS RFC 2104 HMAC.
test('createHmac matches RFC 2202/4231 vectors, long keys, chunks, and finalization', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(() => {
    const c = _evalPlugin('module.exports = require("crypto");', 'hmac-probe', '', null);
    const code = fn => { try { fn(); return 'no throw'; } catch (e) { return e.code || e.name; } };
    const key20 = new Uint8Array(20).fill(0x0b);
    const longKey = new Uint8Array(131).fill(0xaa);
    const longData = 'Test Using Larger Than Block-Size Key - Hash Key First';
    const h = c.createHmac('sha256', key20);
    h.update('Hi ');
    h.update('There');
    const chunked = h.digest('hex');
    return {
      md5: c.createHmac('md5', new Uint8Array(16).fill(0x0b)).update('Hi There').digest('hex'),
      sha1: c.createHmac('sha1', key20).update('Hi There').digest('hex'),
      sha256: c.createHmac('sha256', key20).update('Hi There').digest('hex'),
      sha384: c.createHmac('sha384', key20).update('Hi There').digest('hex'),
      sha512: c.createHmac('sha512', key20).update('Hi There').digest('hex'),
      sha256Long: c.createHmac('sha256', longKey).update(longData).digest('hex'),
      chunked,
      digestTwice: code(() => h.digest('hex')),
      updateAfter: code(() => h.update('x')),
    };
  });
  expect(r).toEqual({
    md5: '9294727a3638bb1c13f48ef8158bfc9d',
    sha1: 'b617318655057264e28bc0b6fb378c8ef146be00',
    sha256: 'b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7',
    sha384: 'afd03944d84895626b0825f4ab46907f15f9dadbe4101ec682aa034c7cebc59cfaea9ea9076ede7f4af152e8b2fa9cb6',
    sha512: '87aa7cdea5ef619d4ff0b4241a1d6cb02379f4e2ce4ec2787ad0b30545e17cdedaa833b7d6b8a702038b274eaea3f4e4be9d914eeb61f1702e696c203a126854',
    sha256Long: '60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54',
    chunked: 'b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7',
    digestTwice: 'ERR_CRYPTO_HASH_FINALIZED',
    updateAfter: 'ERR_CRYPTO_HASH_FINALIZED',
  });
});

// Copilot's own use, verbatim apart from names (copilot 2026-12 bundle):
// a v5-style id from createHash("sha1") over two updates, a short content
// hash, and a random hex token.
test('Copilot\'s crypto calls run at eval', async ({ page }) => {
  await page.goto('/index.html');
  const r = await evalBundle(page, `
    var o5=require("crypto"),KYt=require("crypto"),i4r=require("crypto");
    function v5(t,e){let n=Buffer.from(e.replace(/-/g,""),"hex"),r=(0,o5.createHash)("sha1").update(n).update(Buffer.from(t,"utf8")).digest();r[6]=r[6]&15|80;r[8]=r[8]&63|128;return r.subarray(0,16).toString("hex")}
    module.exports={
      id: v5("note.md","6ba7b811-9dad-11d1-80b4-00c04fd430c8"),
      tag: (0,KYt.createHash)("sha256").update("x").digest("hex").substring(0,8),
      token: i4r.randomBytes(16).toString("hex").length,
      uuid: typeof o5.randomUUID(),
    };
  `);
  expect(r).toEqual({ id: expect.stringMatching(/^[0-9a-f]{12}5[0-9a-f]{3}[89ab][0-9a-f]{15}$/), tag: '2d711642', token: 32, uuid: 'string' });
});
