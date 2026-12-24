// Stands in for the Rust side of plugin loading (commands/plugin_script.rs) in
// headless tests: it writes the same wrapper around a plugin's code. The app
// itself has no way to run plugin text, so this lives with the tests.
// Test pages answer requests without the app's CSP; plugin-csp.spec.js covers
// loading under it.
/* global _PLUGIN_WRAPPER_PARAMS, _runPluginFactory */

function _wrapPluginForTest(code) {
  return `(function(Blob){return function(${_PLUGIN_WRAPPER_PARAMS.join(',')}){\n${code}\nreturn module.exports;};})`;
}

// Runs plugin code right away and returns what it exports.
window._evalPlugin = (code, id, dir, app) =>
  _runPluginFactory((0, eval)(_wrapPluginForTest(code)), id, dir, app);

// The answer of `prepare_trusted_plugin` for this code and manifest.
window._preparedPlugin = ({ code, manifest }) => {
  if (manifest?.jasper?.runtime === 'worker') return { manifest, code };
  const body = `document.currentScript.__jasperFactory=${_wrapPluginForTest(code)};`;
  return { manifest, url: URL.createObjectURL(new Blob([body], { type: 'text/javascript' })) };
};
