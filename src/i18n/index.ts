import type { AppLanguage } from "../types/peeksort";
import {
  applyPseudoIfNeeded,
  clearExternalLocalePacks,
  ensureLanguageLoaded as ensureConcreteLanguageLoaded,
  getLoadedLanguages,
  getLocaleVersion,
  hasPluralDefinition,
  isLanguageLoaded,
  isPseudoLocalizationEnabled,
  preloadAllLanguages,
  registerExternalLocalePack,
  resolvePluralTemplate,
  resolveStringTemplate,
  selectPluralCategory,
  setPseudoLocalization,
  subscribeLocaleChange,
  type ConcreteLang,
  type LocalePack,
  type LocalePackMeta,
  type PluralCategory,
} from "./loader";
import { ALL_I18N_KEYS, type I18nKey } from "./keys.generated";

export {
  ALL_I18N_KEYS,
  clearExternalLocalePacks,
  getLoadedLanguages,
  getLocaleVersion,
  isLanguageLoaded,
  isPseudoLocalizationEnabled,
  preloadAllLanguages,
  registerExternalLocalePack,
  selectPluralCategory,
  setPseudoLocalization,
  subscribeLocaleChange,
  type ConcreteLang,
  type I18nKey,
  type LocalePack,
  type LocalePackMeta,
  type PluralCategory,
};

export const LANGUAGE_OPTIONS: { code: AppLanguage; nativeName: string }[] = [
  { code: "system", nativeName: "System" },
  { code: "en", nativeName: "English" },
  { code: "ja", nativeName: "日本語" },
  { code: "ko", nativeName: "한국어" },
  { code: "zh-Hant", nativeName: "繁體中文" },
  { code: "de", nativeName: "Deutsch" },
  { code: "fr", nativeName: "Français" },
  { code: "zh-Hans", nativeName: "简体中文" },
];

function matchLangTag(raw: string): ConcreteLang | null {
  const nav = raw.trim().toLowerCase();
  if (!nav) return null;
  if (nav.startsWith("ja")) return "ja";
  if (nav.startsWith("ko")) return "ko";
  if (
    nav.startsWith("zh-hant") ||
    nav.startsWith("zh-tw") ||
    nav.startsWith("zh_tw") ||
    nav.startsWith("zh-hk") ||
    nav.startsWith("zh-mo")
  ) {
    return "zh-Hant";
  }
  if (nav.startsWith("zh")) return "zh-Hans";
  if (nav.startsWith("de")) return "de";
  if (nav.startsWith("fr")) return "fr";
  if (nav.startsWith("en")) return "en";
  return null;
}

export function resolveLanguage(code: AppLanguage): ConcreteLang {
  if (code !== "system") return code;
  if (typeof navigator !== "undefined") {
    const candidates =
      Array.isArray(navigator.languages) && navigator.languages.length > 0
        ? navigator.languages
        : [navigator.language || "en"];
    for (const cand of candidates) {
      const matched = matchLangTag(cand);
      if (matched) return matched;
    }
  }
  return "en";
}

export async function ensureLanguageLoaded(language: AppLanguage): Promise<LocalePack> {
  return ensureConcreteLanguageLoaded(resolveLanguage(language));
}

export function t(key: I18nKey | (string & {}), language: AppLanguage = "system"): string {
  const lang = resolveLanguage(language);
  return applyPseudoIfNeeded(resolveStringTemplate(key, lang));
}

const SPEC_RE = /%(?:(\d+)\$)?(?:\.(\d+))?([@df])/g;

function inferSingleCountArg(
  key: string,
  args: Array<string | number>,
  lang: ConcreteLang
): number | null {
  if (!hasPluralDefinition(key, lang)) return null;
  const base = resolveStringTemplate(key, lang);
  const matches = Array.from(base.matchAll(SPEC_RE));
  const intMatches = matches.filter((m) => m[3] === "d");
  if (intMatches.length !== 1) return null;

  const target = intMatches[0];
  const explicitPos = target[1] ? Number(target[1]) - 1 : null;
  const idx = explicitPos ?? matches.indexOf(target);
  const raw = args[idx];
  return typeof raw === "number" && Number.isFinite(raw) ? raw : null;
}

function interpolateTemplate(template: string, args: Array<string | number>): string {
  let seqIdx = 0;
  return template.replace(
    SPEC_RE,
    (_match, posStr: string | undefined, precStr: string | undefined, spec: string) => {
      const idx = posStr ? Number(posStr) - 1 : seqIdx++;
      const val = args[idx];
      if (val === undefined) return "";
      if (spec === "f" && typeof val === "number") {
        const prec = precStr !== undefined ? Number(precStr) : 1;
        return val.toFixed(prec);
      }
      return String(val);
    }
  );
}

/**
 * Format localized template supporting `%@`, `%d`, `%.Nf`, and positional `%1$@` / `%2$d`.
 * Automatically applies CLDR singular/plural rules when the key defines plural forms and takes a single integer count.
 */
export function tf(
  key: I18nKey | (string & {}),
  args: Array<string | number>,
  language: AppLanguage = "system"
): string {
  const lang = resolveLanguage(language);
  const inferredCount = inferSingleCountArg(key, args, lang);
  const template =
    inferredCount !== null
      ? resolvePluralTemplate(key, inferredCount, lang)
      : resolveStringTemplate(key, lang);
  return applyPseudoIfNeeded(interpolateTemplate(template, args));
}

/**
 * Explicit CLDR plural formatter (e.g. `tp("common.folders_count", 1, [], "en")` -> `"1 folder"`).
 */
export function tp(
  key: I18nKey | (string & {}),
  count: number,
  extraArgs: Array<string | number> = [],
  language: AppLanguage = "system"
): string {
  const lang = resolveLanguage(language);
  const template = resolvePluralTemplate(key, count, lang);
  return applyPseudoIfNeeded(interpolateTemplate(template, [count, ...extraArgs]));
}

/**
 * Translate structured Rust backend error strings (`ERR:*` / `LOCKED_BY:*` / known parser & FS errors)
 * into idiomatic localized UI messages.
 */
export function localizeBackendError(raw: unknown, language: AppLanguage = "system"): string {
  const msg = String(raw ?? "").replace(/^Error:\s*/i, "").trim();
  if (msg.includes("LOCKED_BY:")) {
    const locker = msg.split("LOCKED_BY:")[1]?.trim() || "App";
    return tf("win.file_locked_by", [locker], language);
  }
  if (msg === "ERR:INVALID_FILENAME") return t("err.invalid_filename", language);
  if (msg.startsWith("ERR:RESERVED_FILENAME:")) {
    return tf("err.reserved_filename", [msg.slice("ERR:RESERVED_FILENAME:".length)], language);
  }
  if (msg === "ERR:SAME_NAME") return t("err.same_name", language);
  if (msg.startsWith("ERR:DEST_EXISTS:")) {
    return tf("err.dest_exists", [msg.slice("ERR:DEST_EXISTS:".length)], language);
  }
  if (msg.startsWith("ERR:FILE_NOT_FOUND")) return t("err.file_not_found", language);
  if (msg === "ERR:TX_NOT_FOUND") return t("err.tx_not_found", language);
  if (msg === "ERR:EVICT_UNAVAILABLE") return t("cloud.evict_unavailable", language);
  if (msg === "ERR:RECYCLE_BIN_UNAVAILABLE" || msg.startsWith("ERR:RECYCLE_BIN_UNAVAILABLE:")) {
    return t("err.recycle_bin_unavailable", language);
  }
  if (msg === "ERR:RECYCLE_BIN_ABORTED") return t("err.recycle_bin_aborted", language);
  if (msg === "ERR:RESTORE_FAILED") return t("err.restore_failed", language);
  if (msg === "ERR:ALREADY_IN_DESTINATION") return t("err.already_in_destination", language);

  // Known Rust backend filesystem / parser error phrases
  if (/^Cross-volume copy/i.test(msg)) return t("err.cross_volume_failed", language);
  if (/^Failed creating (destination )?folder/i.test(msg)) return t("err.create_folder_failed", language);
  if (/^Failed moving item/i.test(msg)) return t("err.move_failed", language);
  if (/^Cannot read folder/i.test(msg)) return t("err.folder_read_failed", language);
  if (/^Failed to open Explorer/i.test(msg)) return t("err.open_explorer_failed", language);
  if (/^Cloud dehydrate failed/i.test(msg)) return t("err.cloud_dehydrate_failed", language);
  if (/^Cloud hydrate failed/i.test(msg)) return t("err.cloud_hydrate_failed", language);
  if (msg === "Encrypted archive — direct preview unavailable" || msg === "Encrypted archive entry cannot be previewed") {
    return t("entry_error.encrypted_archive", language);
  }
  if (msg === "Unable to preview this archive entry safely") {
    return t("entry_error.generic_unsafe", language);
  }
  if (msg.startsWith("TIFF color space / compression could not be decoded")) {
    return t("entry_error.tiff_unreadable", language);
  }
  return msg;
}

const BACKEND_LABEL_KEYS: Record<string, I18nKey> = {
  "Target URL": "parser.field.target_url",
  Domain: "parser.field.domain",
  Starts: "parser.field.start_time",
  Ends: "parser.field.end_time",
  Location: "parser.field.location",
  Organizer: "parser.field.organizer",
  Events: "parser.field.event_count_label",
  Notes: "parser.field.notes",
  "Company / Org": "parser.field.org",
  Title: "parser.field.job_title",
  Phone: "parser.field.phone",
  Email: "parser.field.email",
  "Canvas Elements": "parser.field.elements_total",
  Breakdown: "parser.field.breakdown",
  Labels: "parser.field.canvas_text",
  "Nodes / Edges": "parser.field.nodes_edges",
  "Node Labels": "parser.field.node_labels",
  "Package Type": "parser.field.package_type",
  "File Size": "parser.field.file_size",
  "Installed Status": "parser.field.installed_status",
  Format: "preview.font.format",
  "Software Installer / Disk Image": "parser.field.installer_subtitle",
  "Windows Web Shortcut (.url)": "parser.format.win_url",
  "Web Shortcut": "parser.format.webloc",
  "Calendar Event (ICS)": "parser.format.ics",
  "Contact Card (vCard)": "parser.format.vcard",
  "Excalidraw Diagram": "parser.format.excalidraw",
  "draw.io Diagram": "parser.format.drawio",
};

/**
 * Localize known Rust backend metadata labels, values, and archive format notes into the active locale.
 */
export function localizeBackendText(raw: string | null | undefined, language: AppLanguage = "system"): string {
  if (!raw) return "";
  const trimmed = raw.trim();
  const directKey = BACKEND_LABEL_KEYS[trimmed];
  if (directKey) return t(directKey, language);

  let m = trimmed.match(/^Pages \((\d+)\)$/);
  if (m) return tf("parser.field.canvas_pages", [Number(m[1])], language);

  m = trimmed.match(/^(\d+) visible objects$/);
  if (m) return tf("parser.field.visible_elements", [Number(m[1])], language);

  m = trimmed.match(/^(\d+) diagram cells$/);
  if (m) return tf("parser.field.diagram_cells", [Number(m[1])], language);

  m = trimmed.match(/^Detected:\s*(.+)$/);
  if (m) return tf("parser.field.detected_app", [m[1]], language);

  m = trimmed.match(/^([A-Z0-9]+) \(encrypted headers\)$/);
  if (m) return tf("archive_note.encrypted_headers", [m[1]], language);

  m = trimmed.match(/^([A-Z0-9]+) compressed binary stream$/);
  if (m) return tf("archive_note.compressed_binary_stream", [m[1]], language);

  m = trimmed.match(/^([A-Z0-9.]+) \(streaming preview · first (\d+) entries\)$/);
  if (m) return tf("archive_note.fast_preview", [m[1], Number(m[2])], language);

  m = trimmed.match(/^([A-Z0-9]+) \(\d+ entries · showing first (\d+)\)$/);
  if (m) return tf("archive_note.fast_preview", [m[1], Number(m[2])], language);

  return localizeBackendError(trimmed, language);
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0.0 MB";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let val = bytes;
  let u = 0;
  while (val >= 1024 && u < units.length - 1) {
    val /= 1024;
    u++;
  }
  if (u === 0) return `${Math.round(val)} B`;
  if (u === 1) return `${Math.round(val)} KB`;
  return `${val.toFixed(val >= 100 ? 0 : 1)} ${units[u]}`;
}

export function formatDuration(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "00:00";
  const total = Math.round(seconds);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s)}` : `${pad(m)}:${pad(s)}`;
}

/** Monospaced `YYYY-MM-DD HH:mm` timestamp matching macOS SimilarComparisonStageView */
export function formatTimestamp(unixSeconds: number): string {
  if (!Number.isFinite(unixSeconds) || unixSeconds <= 0) return "—";
  const d = new Date(unixSeconds * 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function dormantDays(modifiedAt: number, lastOpenedAt?: number | null): number {
  const ref = lastOpenedAt ?? modifiedAt;
  if (!ref) return 0;
  const diffSec = Math.max(0, Math.floor(Date.now() / 1000) - ref);
  return Math.floor(diffSec / 86400);
}

export function formatDormantDescription(
  modifiedAt: number,
  lastOpenedAt: number | null | undefined,
  language: AppLanguage
): string {
  const days = dormantDays(modifiedAt, lastOpenedAt);
  if (days <= 0) return t("dormant.today", language);
  const lang = resolveLanguage(language);
  try {
    const rtf = new Intl.RelativeTimeFormat(lang, { style: "short" });
    const rel =
      days >= 365
        ? rtf.format(-Math.floor(days / 365), "year")
        : days >= 30
          ? rtf.format(-Math.floor(days / 30), "month")
          : rtf.format(-days, "day");
    return tf("dormant.last_opened", [rel], language);
  } catch {
    return tf("queue.days_ago", [days], language);
  }
}
