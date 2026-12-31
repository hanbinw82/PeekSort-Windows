import React from "react";
import type { AppLanguage, FileCategory } from "../types/peeksort";
import { t } from "../i18n";

export type KeycapVariant =
  | "surface"
  | "primary"
  | "accent"
  | "accentSoft"
  | "danger"
  | "warning"
  | "dangerOutline"
  | "success"
  | "dark"
  | "translucent";

export const PhysicalKeycap: React.FC<{
  label: string;
  variant?: KeycapVariant;
  size?: "xs" | "sm" | "md" | "lg";
  isPressed?: boolean;
  className?: string;
}> = ({ label, variant = "surface", size = "sm", isPressed = false, className = "" }) => {
  // 1:1 macOS DesignSystem.swift PhysicalKeycap solid semantic fills, top specular edge & crisp 1.5px bottom bezel
  const styleMap: Record<KeycapVariant, React.CSSProperties> = {
    surface: {
      background: "var(--ck-surface-container)",
      color: "var(--ck-on-surface)",
      border: "1px solid var(--ck-outline)",
      boxShadow: isPressed
        ? "none"
        : "inset 0 1px 0 rgba(255, 255, 255, 0.72), 0 1.5px 0 rgba(0, 0, 0, 0.13)",
    },
    primary: {
      background: "var(--ck-primary)",
      color: "var(--ck-on-primary)",
      border: "1px solid var(--ck-primary)",
      boxShadow: isPressed
        ? "none"
        : "inset 0 1px 0 rgba(255, 255, 255, 0.16), 0 1.5px 0 rgba(0, 0, 0, 0.24)",
    },
    accent: {
      background: "var(--ck-accent)",
      color: "var(--ck-on-accent)",
      border: "1px solid var(--ck-accent)",
      boxShadow: isPressed
        ? "none"
        : "inset 0 1px 0 rgba(255, 255, 255, 0.24), 0 1.5px 0 rgba(28, 64, 148, 0.38)",
    },
    accentSoft: {
      background: "var(--ck-accent-container)",
      color: "var(--ck-on-accent-container)",
      border: "1px solid var(--ck-accent-border)",
      boxShadow: isPressed
        ? "none"
        : "inset 0 1px 0 rgba(255, 255, 255, 0.6), 0 1.5px 0 rgba(37, 99, 235, 0.18)",
    },
    danger: {
      background: "var(--ck-danger)",
      color: "var(--ck-on-danger)",
      border: "1px solid var(--ck-danger)",
      boxShadow: isPressed
        ? "none"
        : "inset 0 1px 0 rgba(255, 255, 255, 0.22), 0 1.5px 0 rgba(128, 28, 28, 0.38)",
    },
    warning: {
      background: "var(--ck-warning)",
      color: "var(--ck-on-warning)",
      border: "1px solid var(--ck-warning)",
      boxShadow: isPressed
        ? "none"
        : "inset 0 1px 0 rgba(255, 255, 255, 0.22), 0 1.5px 0 rgba(120, 54, 15, 0.34)",
    },
    dangerOutline: {
      background: "var(--ck-surface-container)",
      color: "var(--ck-danger)",
      border: "1px solid color-mix(in srgb, var(--ck-danger) 50%, transparent)",
      boxShadow: isPressed
        ? "none"
        : "inset 0 1px 0 rgba(255, 255, 255, 0.72), 0 1.5px 0 rgba(128, 28, 28, 0.2)",
    },
    success: {
      background: "var(--ck-success)",
      color: "var(--ck-on-success)",
      border: "1px solid var(--ck-success)",
      boxShadow: isPressed
        ? "none"
        : "inset 0 1px 0 rgba(255, 255, 255, 0.2), 0 1.5px 0 rgba(16, 80, 38, 0.32)",
    },
    dark: {
      background: "rgba(255,255,255,0.20)",
      color: "#FFFFFF",
      border: "none",
      boxShadow: "none",
    },
    translucent: {
      background: "rgba(255,255,255,0.20)",
      color: "#FFFFFF",
      border: "none",
      boxShadow: "none",
    },
  };

  const sizeClass =
    size === "xs"
      ? "min-w-[20px] h-[20px] px-1.5 text-[10px]"
      : size === "sm"
        ? "min-w-[24px] h-[24px] px-[7px] text-[11px]"
        : size === "lg"
          ? "min-w-[40px] h-[34px] px-2.5 text-[13px]"
          : "min-w-[28px] h-[28px] px-2 text-[11px]";

  return (
    <kbd
      className={`ck-keycap ${sizeClass} ${isPressed ? "ck-keycap-pressed" : ""} ${className}`}
      style={styleMap[variant]}
    >
      {label}
    </kbd>
  );
};

export function categoryBadgeColors(category: FileCategory): { bg: string; fg: string } {
  switch (category) {
    case "video":
    case "audio":
    case "design":
      return { bg: "var(--ck-accent-container)", fg: "var(--ck-on-accent-container)" };
    case "document":
    case "spreadsheet":
      return { bg: "var(--ck-primary-container)", fg: "var(--ck-on-primary-container)" };
    case "image":
      return { bg: "var(--ck-success-container)", fg: "var(--ck-on-success-container)" };
    case "archive":
    case "installer":
      return { bg: "var(--ck-warning-container)", fg: "var(--ck-on-warning-container)" };
    case "plainText":
    case "other":
    default:
      return { bg: "var(--ck-surface)", fg: "var(--ck-on-surface-variant)" };
  }
}

/** 1:1 macOS CategoryPill in DesignSystem.swift */
export const CategoryPill: React.FC<{
  category: FileCategory;
  language?: AppLanguage;
  className?: string;
}> = ({ category, language = "system", className = "" }) => {
  const { bg, fg } = categoryBadgeColors(category);
  return (
    <span
      className={`inline-flex items-center px-2.5 py-[3px] rounded-full text-[11px] font-medium leading-none shrink-0 ${className}`}
      style={{ background: bg, color: fg }}
    >
      {t(`cat.${category}`, language)}
    </span>
  );
};

/** 1:1 macOS FileFormatIconBadge short label mapping */
function formatShortLabel(extension: string): string {
  const ext = (extension || "").replace(/^\./, "").toUpperCase();
  switch (ext) {
    case "DOCX":
      return "DOC";
    case "XLSX":
    case "XLSM":
      return "XLS";
    case "PPTX":
      return "PPT";
    case "JPEG":
      return "JPG";
    case "MARKDOWN":
      return "MD";
    case "HTML":
    case "XHTML":
      return "HTML";
    case "HTM":
      return "HTM";
    case "WEBARCHIVE":
      return "WEB";
    case "MHTML":
      return "MHT";
    case "SQLITE":
    case "SQLITE3":
      return "DB";
    case "JSONL":
    case "NDJSON":
      return "JSON";
    case "PLIST":
      return "PLST";
    case "WEBLOC":
    case "URL":
      return "URL";
    case "XMIND":
    case "MINDNODE":
      return "MIND";
    case "GOODNOTES":
    case "NOTE":
      return "NOTE";
    case "EXCALIDRAW":
    case "DRAWIO":
      return "DRAW";
    case "IPYNB":
      return "IPYN";
    case "HWPX":
      return "HWP";
    case "PROCREATE":
      return "PROC";
    case "AFDESIGN":
    case "AFPHOTO":
    case "AFPUB":
      return "AFF";
    case "EPUB":
    case "MOBI":
    case "AZW3":
    case "AZW":
    case "FB2":
      return "BOOK";
    case "VMDK":
    case "QCOW2":
    case "OVA":
      return "VM";
    case "GLTF":
      return "GLB";
    case "RTFD":
      return "RTF";
    case "":
      return "FILE";
    default:
      return ext.slice(0, 4);
  }
}

/** 1:1 macOS DesignSystem.swift FileFormatIconBadge restrained low-saturation ink color (zero rainbow blocks) */
function formatExtensionInk(extension: string): string {
  const ext = (extension || "").replace(/^\./, "").toLowerCase();
  if (["pdf", "epub", "mobi", "azw3", "azw", "fb2"].includes(ext)) {
    return "var(--ck-fmt-ink-crimson)";
  }
  if (["xls", "xlsx", "xlsm", "csv", "tsv", "numbers", "ods", "et", "sqlite", "sqlite3", "db"].includes(ext)) {
    return "var(--ck-fmt-ink-emerald)";
  }
  if (
    [
      "doc",
      "docx",
      "pages",
      "rtf",
      "rtfd",
      "odt",
      "wps",
      "hwp",
      "hwpx",
      "jtd",
      "goodnotes",
      "note",
      "mov",
      "mp4",
      "mkv",
      "webm",
      "m4v",
      "avi",
      "flv",
      "wmv",
      "mts",
      "m2ts",
      "3gp",
      "mpg",
      "mpeg",
      "rmvb",
      "md",
      "markdown",
      "mdx",
      "ipynb",
      "json",
      "jsonl",
      "ndjson",
      "plist",
      "srt",
      "vtt",
      "ass",
      "lrc",
      "ics",
      "vcf",
      "webloc",
      "url",
      "bib",
      "org",
    ].includes(ext)
  ) {
    return "var(--ck-fmt-ink-cobalt)";
  }
  if (
    [
      "ppt",
      "pptx",
      "key",
      "odp",
      "dps",
      "xmind",
      "mindnode",
      "drawio",
      "excalidraw",
      "zip",
      "rar",
      "7z",
      "tar",
      "gz",
      "tgz",
      "bz2",
      "tbz2",
      "tbz",
      "xz",
      "txz",
      "cbz",
      "cbr",
      "lzh",
      "lha",
      "zst",
      "cab",
      "cpio",
      "jar",
      "war",
      "whl",
      "vsix",
      "crx",
      "dmg",
      "iso",
      "pkg",
      "mpkg",
      "xip",
      "apk",
      "ipa",
      "exe",
      "msi",
      "msix",
      "appx",
      "ipsw",
      "ova",
      "vmdk",
      "qcow2",
      "html",
      "htm",
      "xhtml",
      "webarchive",
      "mhtml",
      "mht",
      "eml",
      "emlx",
      "msg",
    ].includes(ext)
  ) {
    return "var(--ck-fmt-ink-amber)";
  }
  if (
    [
      "png",
      "jpg",
      "jpeg",
      "heic",
      "heif",
      "webp",
      "gif",
      "svg",
      "svgz",
      "tiff",
      "tif",
      "bmp",
      "raw",
      "dng",
      "cr2",
      "cr3",
      "nef",
      "arw",
      "avif",
      "jxl",
      "ico",
      "icns",
      "m4a",
      "mp3",
      "wav",
      "aac",
      "flac",
      "ogg",
      "aiff",
      "aif",
      "opus",
      "wma",
      "alac",
      "amr",
      "caf",
      "mid",
      "midi",
    ].includes(ext)
  ) {
    return "var(--ck-fmt-ink-teal)";
  }
  return "var(--ck-on-surface-variant)";
}

export const FileFormatIconBadge: React.FC<{
  extension: string;
  category: FileCategory;
  size?: "sm" | "md" | "lg";
  isSelected?: boolean;
}> = ({ extension, size = "md", isSelected = false }) => {
  const label = formatShortLabel(extension);
  const ink = isSelected ? "var(--ck-on-accent-container)" : formatExtensionInk(extension);

  const dim =
    size === "sm"
      ? "w-7 h-7 rounded-[7px]"
      : size === "lg"
        ? "w-12 h-12 rounded-[12px]"
        : "w-[34px] h-[34px] rounded-[8px]";

  const fontSize =
    size === "sm"
      ? label.length >= 4
        ? "text-[8px]"
        : "text-[9px]"
      : size === "lg"
        ? "text-[11px]"
        : label.length >= 4
          ? "text-[9px]"
          : "text-[10px]";

  return (
    <div
      className={`font-mono-ck font-semibold flex items-center justify-center shrink-0 tracking-tight select-none ${dim} ${fontSize}`}
      style={{
        background: isSelected ? "var(--ck-surface-container)" : "var(--ck-fmt-tile-bg)",
        color: ink,
        border: isSelected
          ? "1px solid var(--ck-accent-border)"
          : "1px solid var(--ck-fmt-tile-border)",
      }}
    >
      {label}
    </div>
  );
};

export const PeekSortAppLogo: React.FC<{ size?: number; dark?: boolean }> = ({
  size = 24,
  dark = false,
}) => (
  <img
    src={dark ? "/peeksort-icon-dark.svg" : "/peeksort-icon-light.svg"}
    alt="PeekSort"
    width={size}
    height={size}
    className="shrink-0 select-none"
    draggable={false}
  />
);
