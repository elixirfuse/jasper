/* js/l10n.js */
'use strict';

const _localeLoads = Object.create(null);

const I18n = {
  currentLocale: "en",
  
  init(locale) {
    if (locale === "auto" || !locale) {
      const systemLocale = (navigator.language || navigator.userLanguage || "en").split("-")[0].toLowerCase();
      if (TRANSLATIONS[systemLocale]) {
        this.currentLocale = systemLocale;
      } else {
        this.currentLocale = "en";
      }
    } else if (TRANSLATIONS[locale]) {
      this.currentLocale = locale;
    } else {
      this.currentLocale = "en";
    }
    document.documentElement.setAttribute("lang", this.currentLocale);
  },

  ensureLocale(locale) {
    const code = (locale === "auto" || !locale)
      ? (navigator.language || navigator.userLanguage || "en").split("-")[0].toLowerCase()
      : String(locale).toLowerCase();
    if (TRANSLATIONS[code] || (typeof SUPPORTED_LOCALES !== "undefined" && !SUPPORTED_LOCALES.includes(code))) {
      this.init(locale);
      return Promise.resolve(this.currentLocale);
    }
    if (_localeLoads[code]) {
      return _localeLoads[code].then(() => {
        this.init(locale);
        return this.currentLocale;
      });
    }
    const isTest = window.location.pathname.includes("/tests/");
    const prefix = isTest ? "../js/translations/" : "js/translations/";
    const loadPromise = new Promise((resolve) => {
      const script = document.createElement("script");
      script.src = `${prefix}${code}.js`;
      script.async = true;
      script.onload = () => {
        this.init(locale);
        resolve(this.currentLocale);
      };
      script.onerror = () => {
        delete _localeLoads[code];
        this.init("en");
        resolve("en");
      };
      document.head.appendChild(script);
    });
    _localeLoads[code] = loadPromise;
    return loadPromise;
  },
  
  t(key, variables = {}) {
    const dict = TRANSLATIONS[this.currentLocale] || TRANSLATIONS["en"];
    // Fall back to English before the raw key: a key missing from one locale
    // file would otherwise render as "menu.pin" in the UI.
    let template = dict[key] || TRANSLATIONS["en"][key] || key;
    
    Object.keys(variables).forEach(v => {
      // split/join, not String.replace: replace() expands the regex engine's
      // special patterns ($& matched text, $` before, $' after) inside the
      // interpolated value. A user filename containing "$&" (reachable via the
      // confirm-delete dialog) would corrupt the rendered text and is a latent
      // injection primitive. Array.join does no $-substitution, so this is
      // literal on both the needle and the replacement.
      template = template.split("${" + v + "}").join(variables[v]);
    });
    return template;
  }
};

function translateDOMTree(containerEl = document.body) {
  if (!containerEl) return;

  // Translate title tooltips
  containerEl.querySelectorAll("[data-i18n-title]").forEach(el => {
    const key = el.dataset.i18nTitle;
    el.setAttribute("title", I18n.t(key));
  });

  // Translate interactive text segments
  containerEl.querySelectorAll("[data-i18n-text]").forEach(el => {
    const key = el.dataset.i18nText;
    el.textContent = I18n.t(key);
  });
  
  // Translate placeholders
  containerEl.querySelectorAll("[data-i18n-placeholder]").forEach(el => {
    const key = el.dataset.i18nPlaceholder;
    el.setAttribute("placeholder", I18n.t(key));
  });

  // Translate aria-labels
  containerEl.querySelectorAll("[data-i18n-aria-label]").forEach(el => {
    const key = el.dataset.i18nAriaLabel;
    el.setAttribute("aria-label", I18n.t(key));
  });
}
