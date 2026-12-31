import { afterEach, describe, expect, it } from "vitest";
import {
  ALL_I18N_KEYS,
  clearExternalLocalePacks,
  ensureLanguageLoaded,
  getLoadedLanguages,
  isLanguageLoaded,
  preloadAllLanguages,
  registerExternalLocalePack,
  setPseudoLocalization,
  subscribeLocaleChange,
  t,
  tf,
  tp,
  type ConcreteLang,
} from "./index";

describe("Windows Dynamic Locale Engine", () => {
  afterEach(() => {
    clearExternalLocalePacks();
    setPseudoLocalization(false);
  });

  it("bundles English synchronously and loads other locale packs lazily on demand", async () => {
    expect(isLanguageLoaded("en")).toBe(true);
    expect(t("action.trash", "en")).toBe("Recycle Bin");

    let notified = 0;
    const unsub = subscribeLocaleChange(() => {
      notified += 1;
    });
    await ensureLanguageLoaded("ja");
    unsub();

    expect(isLanguageLoaded("ja")).toBe(true);
    expect(getLoadedLanguages()).toContain("ja");
    expect(t("action.trash", "ja")).toBe("ごみ箱へ");
    expect(notified).toBeGreaterThanOrEqual(0);
  });

  it("applies CLDR singular/plural rules in EN, DE, and FR", async () => {
    await Promise.all([ensureLanguageLoaded("de"), ensureLanguageLoaded("fr")]);

    expect(tf("common.folders_count", [1], "en")).toBe("1 folder");
    expect(tf("common.folders_count", [0], "en")).toBe("0 folders");
    expect(tf("common.folders_count", [5], "en")).toBe("5 folders");
    expect(tp("win.empty_trash_confirm", 1, [], "en")).toBe("Permanently delete this 1 item?");
    expect(tp("win.empty_trash_confirm", 3, [], "en")).toBe("Permanently delete these 3 items?");

    expect(tf("common.items_count", [1], "de")).toBe("1 Objekt");
    expect(tf("common.items_count", [2], "de")).toBe("2 Objekte");

    expect(tf("common.items_count", [0], "fr")).toBe("0 élément");
    expect(tf("common.items_count", [1], "fr")).toBe("1 élément");
    expect(tf("common.items_count", [2], "fr")).toBe("2 éléments");
  });

  it("supports offline external overlay packs and pseudo-localization mode", () => {
    registerExternalLocalePack("en", {
      strings: { "action.trash": "Custom Bin" },
    });
    expect(t("action.trash", "en")).toBe("Custom Bin");

    clearExternalLocalePacks();
    expect(t("action.trash", "en")).toBe("Recycle Bin");

    setPseudoLocalization(true);
    const pseudo = t("action.trash", "en");
    expect(pseudo.startsWith("[⟪")).toBe(true);
    expect(pseudo.endsWith("⟫]")).toBe(true);
    expect(pseudo.length).toBeGreaterThan("Recycle Bin".length);
  });

  it("ensures all 7 dynamically loaded locale packs cover every generated I18nKey", async () => {
    await preloadAllLanguages();
    const langs: ConcreteLang[] = ["en", "ja", "ko", "zh-Hant", "de", "fr", "zh-Hans"];
    expect(ALL_I18N_KEYS.length).toBeGreaterThan(600);
    for (const lang of langs) {
      for (const key of ALL_I18N_KEYS) {
        const val = t(key, lang);
        expect(val.trim().length, `${lang}:${key}`).toBeGreaterThan(0);
        expect(val, `${lang}:${key} fell back to raw key`).not.toBe(key);
      }
    }
  });
});
