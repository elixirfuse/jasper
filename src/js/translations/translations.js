/* js/translations.js */
'use strict';

const TRANSLATIONS = {};

(function() {
  const isTest = window.location.pathname.includes('/tests/');
  const prefix = isTest ? '../js/translations/' : 'js/translations/';
  const languages = ['en', 'es', 'zh', 'fr', 'de', 'ja', 'ko', 'pt', 'ru', 'it', 'tr', 'pl', 'hi', 'id', 'vi', 'nl'];
  for (const lang of languages) {
    document.write(`<script src="${prefix}${lang}.js"></script>`);
  }
})();