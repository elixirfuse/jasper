/* js/translations.js */
'use strict';

const TRANSLATIONS = {};
const SUPPORTED_LOCALES = ['en', 'es', 'zh', 'fr', 'de', 'ja', 'ko', 'pt', 'ru', 'it', 'tr', 'pl', 'hi', 'id', 'vi', 'nl'];

(function() {
  const isTest = window.location.pathname.includes('/tests/');
  if (!isTest) return;
  const prefix = '../js/translations/';
  for (const lang of SUPPORTED_LOCALES) {
    document.write(`<script src="${prefix}${lang}.js"></script>`);
  }
})();