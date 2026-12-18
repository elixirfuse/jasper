import yaml from 'js-yaml';

export function load(text, opts) {
  return yaml.load(text, opts);
}

export function dump(obj, opts) {
  return yaml.dump(obj, opts);
}

// No timestamp type: parseYaml (utils.js) loads frontmatter with it so a
// date stays the string Obsidian gives plugins, not a JS Date.
export const CORE_SCHEMA = yaml.CORE_SCHEMA;
