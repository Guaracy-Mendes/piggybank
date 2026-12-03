/**
 * Internationalization for the native app (ADR 0003, P6): Brazilian Portuguese (default), English and Mexican Spanish.
 *
 * The same model as the web portals' `@piggybank/web-core` i18n: English source text is the key, `t(text, vars)`
 * substitutes `{name}` placeholders and `msg()` marks module-level tables. `scripts/i18n.py check mobile` keeps the
 * catalogues complete. The starting language is the saved choice, then the device language, then pt-BR. API calls
 * send it as `Accept-Language` and sign-in passes it to the issuer as `ui_locales`.
 */
import * as SecureStore from "expo-secure-store";
import esMX from "./locales/es-MX.json";
import ptBR from "./locales/pt-BR.json";

export type Locale = "pt-BR" | "en" | "es-MX";
export const LOCALES: Locale[] = ["pt-BR", "en", "es-MX"];
export const DEFAULT_LOCALE: Locale = "pt-BR";
/** Each language named in itself, so every reader can find theirs. */
export const LOCALE_NAMES: Record<Locale, string> = { "pt-BR": "Português (Brasil)", en: "English", "es-MX": "Español (México)" };
const catalogs: Partial<Record<Locale, Record<string, string>>> = { "pt-BR": ptBR, "es-MX": esMX };
const SAVED = "pb.locale";
let current: Locale = deviceLocale();

export function isLocale(value: unknown): value is Locale {
  return typeof value === "string" && (LOCALES as string[]).includes(value);
}
/** pt* -> pt-BR, es* -> es-MX, en* -> en; anything else -> pt-BR. */
export function negotiate(tags: readonly string[]): Locale {
  for (const tag of tags) {
    const primary = tag.trim().toLowerCase().split(/[-_]/)[0];
    if (primary === "pt") return "pt-BR";
    if (primary === "es") return "es-MX";
    if (primary === "en") return "en";
  }
  return DEFAULT_LOCALE;
}
export function deviceLocale(): Locale {
  try {
    return negotiate([Intl.DateTimeFormat().resolvedOptions().locale]);
  } catch {
    return DEFAULT_LOCALE;
  }
}
export function getLocale() {
  return current;
}
export function setActiveLocale(locale: Locale) {
  current = locale;
}
/** The saved choice, if any, becomes the active language. */
export async function loadSavedLocale(): Promise<Locale> {
  const saved = await SecureStore.getItemAsync(SAVED).catch(() => null);
  if (isLocale(saved)) current = saved;
  return current;
}
export async function saveLocale(locale: Locale) {
  current = locale;
  await SecureStore.setItemAsync(SAVED, locale);
}

export type Vars = Record<string, string | number | bigint | null | undefined>;
export function t(text: string, vars?: Vars): string {
  const translated = current === "en" ? text : (catalogs[current]?.[text] ?? text);
  if (!vars) return translated;
  return translated.replace(/\{(\w+)\}/g, (whole, name: string) => (name in vars ? String(vars[name] ?? "") : whole));
}
/** Marks English text for extraction; translate where it is shown with `t(table[key])`. */
export function msg(text: string): string {
  return text;
}
/** Intl tag for dates ("en" keeps the historical en-US output). */
export function formattingTag(locale: Locale = current) {
  return locale === "en" ? "en-US" : locale;
}
/** The issuer's code for the active language (its bundles are pt-BR, en and es). */
export function issuerLocale(locale: Locale = current) {
  return locale === "es-MX" ? "es" : locale;
}
/** Exact TST amount from minor units with the language's separators; English keeps "TST 1000.00". */
export function formatTst(minor: bigint): string {
  const negative = minor < 0n;
  const absolute = negative ? -minor : minor;
  const whole = (absolute / 100n).toString();
  const fraction = (absolute % 100n).toString().padStart(2, "0");
  const [group, decimal] = current === "pt-BR" ? [".", ","] : current === "es-MX" ? [",", "."] : ["", "."];
  const grouped = group ? whole.replace(/\B(?=(\d{3})+(?!\d))/g, group) : whole;
  return (negative ? "−" : "") + "TST " + grouped + decimal + fraction;
}
