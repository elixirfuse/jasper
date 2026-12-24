// Transformers.js for Smart Connections, from files that ship with Jasper.
// The plugin's worker imports the library from a CDN and the library then
// fetches its engine and the model from two more hosts. The CSP refuses all
// three. node_standins.js points that import here instead.
//
// Runs in the plugin's Worker, never in the page.
import { env } from '../../vendor/embeddings/transformers.min.js';

export * from '../../vendor/embeddings/transformers.min.js';

const FILES = new URL('../../vendor/embeddings/', import.meta.url).href;
const MODEL = 'TaylorAI/bge-micro-v2';
const MODEL_FILES = new Set([
  'config.json', 'tokenizer.json', 'tokenizer_config.json', 'onnx/model_quantized.onnx',
]);

// The CPU engine. One thread: more need cross-origin isolation.
env.backends.onnx.wasm.wasmPaths = {
  mjs: `${FILES}ort-wasm-simd-threaded.mjs`,
  wasm: `${FILES}ort-wasm-simd-threaded.wasm`,
};
env.backends.onnx.wasm.numThreads = 1;

// The files are local, so a cache would only store them twice. The plugin
// switches one on after its import, hence a property that stays off.
for (const name of ['useBrowserCache', 'useWasmCache']) {
  Object.defineProperty(env, name, { get: () => false, set() {} });
}

// The library asks for `<host>/<model>/resolve/<revision>/<file>`. Checked by
// name here because the app answers a missing file with index.html.
env.fetch = async (input, init) => {
  const url = String(input?.url ?? input);
  const [, model, file] = url.match(/^https:\/\/huggingface\.co\/([^/]+\/[^/]+)\/resolve\/[^/]+\/([^?]+)/) || [];
  if (model !== MODEL) {
    throw new Error(`Jasper includes only the embedding model ${MODEL}, not ${model || url}`);
  }
  if (!MODEL_FILES.has(file)) return new Response(null, { status: 404 });
  return fetch(`${FILES}bge-micro-v2/${file}`, init);
};
