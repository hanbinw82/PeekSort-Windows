import enPackRaw from "./locales/en.json";
import type { AppLanguage } from "../types/peeksort";

export type ConcreteLang = Exclude<AppLanguage, "system">;
export type PluralCategory = "zero" | "one" | "two" | "few" | "many" | "other";

export interface LocalePackMeta {
  code: string;
  nativeName: string;
  platform?: string;
  schemaVersion?: number;
  keyCount?: number;
}

export interface LocalePack {
  meta?: LocalePackMeta;
  strings: Record<string, string>;
  plurals?: Record<string, Partial<Record<PluralCategory, string>>>;
}

const enPack = enPackRaw as LocalePack;

const bundledCache = new Map<ConcreteLang, LocalePack>([["en", enPack]]);
const externalOverlays = new Map<ConcreteLang, LocalePack>();
const inFlightLoads = new Map<ConcreteLang, Promise<LocalePack>>();
const listeners = new Set<() => void>();

let localeVersion = 0;
let pseudoLocalizationEnabled = false;

const DYNAMIC_LOADERS: Record<Exclude<ConcreteLang, "en">, () => Promise<{ default: LocalePack }>> = {
  ja: () => import("./locales/ja.json") as Promise<{ default: LocalePack }>,
  ko: () => import("./locales/ko.json") as Promise<{ default: LocalePack }>,
  "zh-Hant": () => import("./locales/zh-Hant.json") as Promise<{ default: LocalePack }>,
  de: () => import("./locales/de.json") as Promise<{ default: LocalePack }>,
  fr: () => import("./locales/fr.json") as Promise<{ default: LocalePack }>,
  "zh-Hans": () => import("./locales/zh-Hans.json") as Promise<{ default: LocalePack }>,
};

function notifyListeners(): void {
  localeVersion += 1;
  for (const listener of listeners) {
    listener();
  }
}

export function subscribeLocaleChange(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function getLocaleVersion(): number {
  return localeVersion;
}

export function getLoadedLanguages(): ConcreteLang[] {
  return Array.from(bundledCache.keys());
}

export function isLanguageLoaded(lang: ConcreteLang): boolean {
  return bundledCache.has(lang);
}

export async function ensureLanguageLoaded(lang: ConcreteLang): Promise<LocalePack> {
  const cached = bundledCache.get(lang);
  if (cached) return cached;

  const existing = inFlightLoads.get(lang);
  if (existing) return existing;

  const loader = DYNAMIC_LOADERS[lang as Exclude<ConcreteLang, "en">];
  if (!loader) return enPack;

  const promise = loader()
    .then((mod) => {
      const pack = mod.default;
      bundledCache.set(lang, pack);
      inFlightLoads.delete(lang);
      notifyListeners();
      return pack;
    })
    .catch(() => {
      inFlightLoads.delete(lang);
      return enPack;
    });

  inFlightLoads.set(lang, promise);
  return promise;
}

export async function preloadAllLanguages(): Promise<void> {
  const langs: ConcreteLang[] = ["en", "ja", "ko", "zh-Hant", "de", "fr", "zh-Hans"];
  await Promise.all(langs.map((lang) => ensureLanguageLoaded(lang)));
}

export function registerExternalLocalePack(lang: ConcreteLang, pack: LocalePack): void {
  externalOverlays.set(lang, pack);
  notifyListeners();
}

export function clearExternalLocalePacks(): void {
  externalOverlays.clear();
  notifyListeners();
}

export function setPseudoLocalization(enabled: boolean): void {
  if (pseudoLocalizationEnabled === enabled) return;
  pseudoLocalizationEnabled = enabled;
  notifyListeners();
}

export function isPseudoLocalizationEnabled(): boolean {
  return pseudoLocalizationEnabled;
}

export function selectPluralCategory(count: number, lang: ConcreteLang): PluralCategory {
  const absCount = Math.abs(count);
  switch (lang) {
    case "en":
    case "de":
      return absCount === 1 ? "one" : "other";
    case "fr":
      return absCount === 0 || absCount === 1 ? "one" : "other";
    case "ja":
    case "ko":
    case "zh-Hans":
    case "zh-Hant":
      return "other";
  }
}

export function getPackFor(lang: ConcreteLang): LocalePack | undefined {
  return bundledCache.get(lang);
}

export function getFallbackPack(): LocalePack {
  return enPack;
}

export function resolveStringTemplate(key: string, lang: ConcreteLang): string {
  const overlay = externalOverlays.get(lang)?.strings[key];
  if (overlay !== undefined) return overlay;

  const pack = bundledCache.get(lang);
  if (pack) {
    const hit = pack.strings[key];
    if (hit !== undefined) return hit;
  } else if (lang !== "en") {
    // Trigger lazy chunk download in background; React subscribes and re-renders once ready
    void ensureLanguageLoaded(lang);
  }

  const enOverlay = externalOverlays.get("en")?.strings[key];
  if (enOverlay !== undefined) return enOverlay;

  return enPack.strings[key] ?? key;
}

function lookupPluralInPack(
  pack: LocalePack | undefined,
  key: string,
  count: number,
  lang: ConcreteLang
): string | undefined {
  const forms = pack?.plurals?.[key];
  if (!forms) return undefined;
  const cat = selectPluralCategory(count, lang);
  return forms[cat] ?? forms.other;
}

export function hasPluralDefinition(key: string, lang: ConcreteLang): boolean {
  if (externalOverlays.get(lang)?.plurals?.[key]) return true;
  const pack = bundledCache.get(lang);
  if (pack?.plurals?.[key]) return true;
  if (!pack && lang !== "en") {
    return Boolean(enPack.plurals?.[key]);
  }
  return false;
}

export function resolvePluralTemplate(key: string, count: number, lang: ConcreteLang): string {
  const overlayHit = lookupPluralInPack(externalOverlays.get(lang), key, count, lang);
  if (overlayHit !== undefined) return overlayHit;

  const pack = bundledCache.get(lang);
  if (pack) {
    const bundledHit = lookupPluralInPack(pack, key, count, lang);
    if (bundledHit !== undefined) return bundledHit;
    // Non-inflected locale (e.g. CJK) has a regular string entry
    const regular = pack.strings[key];
    if (regular !== undefined) return regular;
  } else if (lang !== "en") {
    void ensureLanguageLoaded(lang);
  }

  const enOverlayPlural = lookupPluralInPack(externalOverlays.get("en"), key, count, "en");
  if (enOverlayPlural !== undefined) return enOverlayPlural;

  const enBundledPlural = lookupPluralInPack(enPack, key, count, "en");
  if (enBundledPlural !== undefined) return enBundledPlural;

  return enPack.strings[key] ?? key;
}

const PSEUDO_MAP: Record<string, string> = {
  a: "å", e: "ë", i: "ï", o: "ö", u: "ü",
  A: "Å", E: "Ë", I: "Ï", O: "Ö", U: "Ü",
  c: "ç", n: "ñ", y: "ÿ",
};

export function applyPseudoIfNeeded(text: string): string {
  if (!pseudoLocalizationEnabled || !text) return text;
  let out = "";
  for (const ch of text) {
    out += PSEUDO_MAP[ch] ?? ch;
  }
  const pad = "~".repeat(Math.min(12, Math.max(2, Math.floor(text.length * 0.3))));
  return `[⟪${out}${pad}⟫]`;
}
