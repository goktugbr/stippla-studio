// Metinler i18n/*.json tablolarında; Rust tarafı da aynı dosyaları kullanır.
import en from './i18n/en.json' with { type: 'json' };
import tr from './i18n/tr.json' with { type: 'json' };
import de from './i18n/de.json' with { type: 'json' };

const TABLES = { en, tr, de };
const LOCALES = { en: 'en-GB', tr: 'tr-TR', de: 'de-DE' };
export const LANGUAGES = Object.keys(TABLES);
let language = 'en';
let plural = new Intl.PluralRules(LOCALES.en);

/** Dili değiştirir ve index.html içindeki sabit metinleri yazar. */
export function setLanguage(next) {
  language = TABLES[next] ? next : 'en';
  plural = new Intl.PluralRules(LOCALES[language]);
  document.documentElement.lang = language;
  for (const el of document.querySelectorAll('[data-i18n]')) el.textContent = t(el.dataset.i18n);
  for (const el of document.querySelectorAll('[data-i18n-label]')) el.setAttribute('aria-label', t(el.dataset.i18nLabel));
}

const number = (n, digits) => n.toLocaleString(LOCALES[language], { maximumFractionDigits: digits });
export function bytes(n) {
  if (n >= 1e12) return `${number(n / 1e12, 2)} TB`;
  if (n >= 1e9) return `${number(n / 1e9, 1)} GB`;
  if (n >= 1e6) return `${number(n / 1e6, 1)} MB`;
  return `${number(n / 1e3, 0)} KB`;
}
export const date = (seconds) => new Date(seconds * 1000).toLocaleString(LOCALES[language], { day: '2-digit', month: '2-digit', year: 'numeric', hour: '2-digit', minute: '2-digit' });

/** Özellik adları (`ai_fill`, `smart_fill`, `smart_remove`) her dilde yalnızca tabloda yazar; diğer metinler {ai_fill} ile kullanır. */
const named = (text) => text.replace(/\{(ai_fill|smart_fill|smart_remove)\}/g, (all, key) => TABLES[language][key] ?? all);

/** Katalog metni: düz yazı ya da { en, tr, de } nesnesi. */
export function pick(text) {
  if (text === null || typeof text !== 'object') return named(String(text ?? ''));
  return named(text[language] ?? text.en ?? Object.values(text)[0] ?? '');
}

/** Rust'tan gelen `{"t":"kod",...}` mesajını çevirir; başka her yazıyı olduğu gibi bırakır. */
export function message(text) {
  const raw = pick(text);
  if (!raw.startsWith('{')) return raw;
  try {
    const { t: key, ...values } = JSON.parse(raw);
    return key ? t(key, values) : raw;
  } catch {
    return raw;
  }
}

const FORMATS = { bytes, date };
/** Tablodan metin: {ad} değeri, {ad:bytes} ve {ad:date} biçimlenmiş değeri koyar. `n` varsa çoğul seçilir. */
export function t(key, values = {}) {
  const find = (k) => TABLES[language][k] ?? en[k];
  const text = find(key) ?? find(`${key}_${plural.select(values.n ?? 0)}`) ?? find(`${key}_other`);
  if (text === undefined) {
    console.error(`missing text: ${key}`);
    return key;
  }
  return named(text).replace(/\{(\w+)(?::(\w+))?\}/g, (_, name, format) => (format ? FORMATS[format](values[name]) : message(values[name])));
}
