/**
 * Internationalization (ADR 0003, P6): Brazilian Portuguese (default), English and Mexican Spanish.
 *
 * - Natural keys: the English source text is the key; each portal registers pt-BR and es-MX catalogues that map it.
 *   English needs no catalogue. A missing translation falls back to the English text (and the i18n check fails).
 * - `t(text, vars)` substitutes `{name}` placeholders, the same format as the Rust service catalogues.
 * - The chosen language lives in the `pb_locale` cookie (not secret, SameSite=Lax), so the BFF renders the server
 *   page in the same language and hydration matches. Without a choice: the browser's languages, then pt-BR.
 * - Switching language remounts the app, so every rendered `t()` re-evaluates.
 * - Money stays exact for any size (BigInt) with the locale's separators; English keeps the historical format.
 */
import {
  createContext,
  useCallback,
  useContext,
  useState,
  type ReactNode,
} from "react";
import enumsEsMx from "./locales/enums.es-MX.json";
import enumsPtBr from "./locales/enums.pt-BR.json";

export type Locale = "pt-BR" | "en" | "es-MX";
export const LOCALES: Locale[] = ["pt-BR", "en", "es-MX"];
export const DEFAULT_LOCALE: Locale = "pt-BR";
export const LOCALE_NAMES: Record<Locale, string> = {
  "pt-BR": "Português (Brasil)",
  en: "English",
  "es-MX": "Español (México)",
};
const COOKIE = "pb_locale";

export type Catalog = Record<string, string>;
let catalogs: Partial<Record<Locale, Catalog>> = {};
let current: Locale = DEFAULT_LOCALE;

/** Each portal registers its catalogues once, at start-up (browser and server render). */
export function registerCatalogs(next: Partial<Record<Locale, Catalog>>) {
  catalogs = { ...catalogs, ...next };
}

export function isLocale(value: unknown): value is Locale {
  return typeof value === "string" && (LOCALES as string[]).includes(value);
}

/** Maps language ranges in preference order to a supported locale: pt* -> pt-BR, es* -> es-MX, en* -> en. */
export function negotiate(preferences: readonly string[]): Locale {
  for (const preference of preferences) {
    const primary = preference.trim().toLowerCase().split(/[-_;]/)[0];
    if (primary === "pt") return "pt-BR";
    if (primary === "es") return "es-MX";
    if (primary === "en") return "en";
  }
  return DEFAULT_LOCALE;
}

export function getLocale(): Locale {
  return current;
}

/** Sets the module locale (used by the provider and by the server renderer before each synchronous render). */
export function setActiveLocale(locale: Locale) {
  current = locale;
}

/** Placeholder values; null and undefined render as empty text. */
export type Vars = Record<string, string | number | bigint | null | undefined>;

function interpolate(text: string, vars?: Vars) {
  if (!vars) return text;
  return text.replace(/\{(\w+)\}/g, (whole, name: string) =>
    name in vars ? String(vars[name] ?? "") : whole,
  );
}

/** Translates English source text for the active locale. */
export function t(text: string, vars?: Vars): string {
  const translated =
    current === "en" ? text : (catalogs[current]?.[text] ?? text);
  return interpolate(translated, vars);
}

/**
 * Marks English text for extraction without translating it: for module-level tables (status labels and the like)
 * that are built once, before any locale is active. Translate where the text is shown, with `t(table[key])`.
 */
export function msg(text: string): string {
  return text;
}

/**
 * API enum codes shown as text (P6c). pt-BR and es-MX labels come from the shared catalogues
 * (`locales/enums.<locale>.json`, keyed by code; `scripts/i18n.py check` requires every enum code in the API contract).
 * English keeps the historical rendering of the code itself, so English screens are unchanged. A code outside the
 * contract falls back to that English rendering.
 */
const enumCatalogs: Partial<Record<Locale, Catalog>> = {
  "pt-BR": enumsPtBr,
  "es-MX": enumsEsMx,
};
function enumText(code: string): string | undefined {
  return current === "en" ? undefined : enumCatalogs[current]?.[code];
}
/** "CONTROLS_PENDING" as a label: "Controls pending" / "Controles pendentes". */
export function enumLabel(code: string | null | undefined): string {
  if (!code) return "";
  const words = code.toLowerCase().replaceAll("_", " ");
  return enumText(code) ?? words.charAt(0).toUpperCase() + words.slice(1);
}
/** Mid-sentence form: "controls pending" / "controles pendentes" (only the first letter is lowered, so TST stays). */
export function enumWords(code: string | null | undefined): string {
  if (!code) return "";
  const text = enumText(code);
  return text
    ? text.charAt(0).toLocaleLowerCase(current) + text.slice(1)
    : code.toLowerCase().replaceAll("_", " ");
}
/** A code shown as is in English ("OUTCOME_UNKNOWN") and as a label elsewhere ("Resultado desconhecido"). */
export function enumCode(code: string | null | undefined): string {
  if (!code) return "";
  return current === "en" ? code : enumLabel(code);
}
/** Capitalized form: "CONTROLS PENDING" / "CONTROLES PENDENTES". */
export function enumCaps(code: string | null | undefined): string {
  if (!code) return "";
  return (enumText(code) ?? code)
    .toLocaleUpperCase(current)
    .replaceAll("_", " ");
}

/** Intl tag used for number and date formatting ("en" keeps the historical en-US output). */
export function formattingTag(locale: Locale = current): string {
  return locale === "en" ? "en-US" : locale;
}

const separators = new Map<Locale, { group: string; decimal: string }>();
function separatorsFor(locale: Locale) {
  let found = separators.get(locale);
  if (!found) {
    const parts = new Intl.NumberFormat(formattingTag(locale)).formatToParts(
      12345.6,
    );
    found = {
      group: parts.find((p) => p.type === "group")?.value ?? ",",
      decimal: parts.find((p) => p.type === "decimal")?.value ?? ".",
    };
    separators.set(locale, found);
  }
  return found;
}

/** Exact decimal formatting of an integer number of minor units (scale 2 by default). */
export function formatMinor(minor: bigint, scale = 2): string {
  const { group, decimal } = separatorsFor(current);
  const negative = minor < 0n;
  const absolute = negative ? -minor : minor;
  const base = 10n ** BigInt(scale);
  const whole = (absolute / base)
    .toString()
    .replace(/\B(?=(\d{3})+(?!\d))/g, group);
  const fraction = (absolute % base).toString().padStart(scale, "0");
  return `${negative ? "−" : ""}${whole}${scale > 0 ? decimal + fraction : ""}`;
}

export function formatDateTime(
  value: string | number | Date,
  options?: Intl.DateTimeFormatOptions,
) {
  return new Date(value).toLocaleString(formattingTag(), options);
}

export function formatDate(
  value: string | number | Date,
  options?: Intl.DateTimeFormatOptions,
) {
  return new Date(value).toLocaleDateString(formattingTag(), options);
}

function readCookie(): Locale | null {
  if (typeof document === "undefined") return null;
  const found = document.cookie
    .split(";")
    .map((c) => c.trim())
    .find((c) => c.startsWith(COOKIE + "="))
    ?.slice(COOKIE.length + 1);
  return isLocale(found) ? found : null;
}

/** The browser's starting locale: the server's decision for this page, the saved choice, the browser's languages. */
export function browserLocale(server?: Locale | null): Locale {
  if (isLocale(server)) return server;
  const saved = readCookie();
  if (saved) return saved;
  if (typeof navigator !== "undefined")
    return negotiate(navigator.languages ?? [navigator.language]);
  return DEFAULT_LOCALE;
}

type LocaleContext = { locale: Locale; setLocale: (locale: Locale) => void };
const Context = createContext<LocaleContext>({
  locale: DEFAULT_LOCALE,
  setLocale: () => {},
});

export function useLocale() {
  return useContext(Context);
}

export function I18nProvider({
  initial,
  children,
}: {
  initial: Locale;
  children: ReactNode;
}) {
  const [locale, setState] = useState<Locale>(() => {
    setActiveLocale(initial);
    return initial;
  });
  const setLocale = useCallback((next: Locale) => {
    setActiveLocale(next);
    document.cookie = `${COOKIE}=${next}; Path=/; Max-Age=31536000; SameSite=Lax`;
    document.documentElement.lang = next;
    setState(next);
  }, []);
  setActiveLocale(locale);
  return (
    <Context.Provider value={{ locale, setLocale }}>
      <div key={locale} style={{ display: "contents" }}>
        {children}
      </div>
    </Context.Provider>
  );
}

/** A labelled language selector (each language named in itself). */
export function LanguageSwitcher({ className = "" }: { className?: string }) {
  const { locale, setLocale } = useLocale();
  return (
    <label className={"language-switcher " + className}>
      <span className="visually-hidden">{t("Language")}</span>
      <select
        value={locale}
        onChange={(e) => isLocale(e.target.value) && setLocale(e.target.value)}
      >
        {LOCALES.map((l) => (
          <option key={l} value={l} lang={l}>
            {LOCALE_NAMES[l]}
          </option>
        ))}
      </select>
    </label>
  );
}
