import yaml from 'js-yaml';

export function load(text, opts) {
  return yaml.load(text, opts);
}

export function dump(obj, opts) {
  return yaml.dump(obj, opts);
}
