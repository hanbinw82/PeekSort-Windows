import JSZip from "jszip";

// 1 inch = 914400 EMU = 96 CSS px => 9525 EMU per CSS px
const EMU_PER_PX = 9525;
// Default widescreen 16:9 (13.333in x 7.5in = 1280 x 720 px)
const DEFAULT_SLIDE_WIDTH_EMU = 12_192_000;
const DEFAULT_SLIDE_HEIGHT_EMU = 6_858_000;
const MAX_PARSED_SLIDES = 120;
const MAX_GROUP_DEPTH = 16;
const MAX_LAYOUT_DEPTH = 6;
const MAX_ELEMENTS_PER_SLIDE = 400;
const MAX_TABLE_ROWS = 100;
const MAX_TABLE_COLS = 50;
const MAX_XML_PART_BYTES = 8 * 1024 * 1024;
const MAX_MEDIA_IMAGE_BYTES = 32 * 1024 * 1024;
const MAX_TOTAL_EXTRACTED_BYTES = 256 * 1024 * 1024;

interface ExtractionBudget {
  remainingBytes: number;
}

function estimatedUncompressedSize(entry: JSZip.JSZipObject): number | null {
  const internal = entry as JSZip.JSZipObject & {
    _data?: { uncompressedSize?: number };
  };
  const sz = internal._data?.uncompressedSize;
  return typeof sz === "number" && Number.isFinite(sz) && sz >= 0 ? sz : null;
}

async function readZipTextSafe(
  entry: JSZip.JSZipObject | null,
  budget: ExtractionBudget
): Promise<string | null> {
  if (!entry || budget.remainingBytes <= 0) return null;
  const est = estimatedUncompressedSize(entry);
  if (est !== null && (est > MAX_XML_PART_BYTES || est > budget.remainingBytes)) {
    return null;
  }
  const text = await entry.async("text");
  if (text.length > MAX_XML_PART_BYTES) return null;
  budget.remainingBytes = Math.max(0, budget.remainingBytes - text.length);
  return text;
}

export interface PptxTextRun {
  text: string;
  fontSizePx: number;
  bold: boolean;
  italic: boolean;
  underline: boolean;
  strikethrough: boolean;
  color?: string;
  fontFamily?: string;
}

export interface PptxParagraph {
  align: "left" | "center" | "right" | "justify";
  level: number;
  bulletChar?: string;
  spaceBeforePx: number;
  spaceAfterPx: number;
  lineHeight: number;
  runs: PptxTextRun[];
}

export interface PptxShapeElement {
  kind: "shape";
  id: string;
  x: number;
  y: number;
  w: number;
  h: number;
  rotationDeg: number;
  flipH: boolean;
  flipV: boolean;
  fillColor?: string;
  fillGradient?: string;
  strokeColor?: string;
  strokeWidthPx: number;
  borderRadius?: string;
  verticalAlign: "top" | "middle" | "bottom";
  insets: { l: number; t: number; r: number; b: number };
  paragraphs: PptxParagraph[];
}

export interface PptxImageElement {
  kind: "image";
  id: string;
  x: number;
  y: number;
  w: number;
  h: number;
  rotationDeg: number;
  flipH: boolean;
  flipV: boolean;
  src: string;
  alt: string;
  objectFit: "fill" | "contain" | "cover";
}

export interface PptxTableCell {
  colSpan: number;
  rowSpan: number;
  hidden: boolean;
  fillColor?: string;
  borderColor?: string;
  verticalAlign: "top" | "middle" | "bottom";
  paragraphs: PptxParagraph[];
}

export interface PptxTableRow {
  heightPx: number;
  cells: PptxTableCell[];
}

export interface PptxTableElement {
  kind: "table";
  id: string;
  x: number;
  y: number;
  w: number;
  h: number;
  colWidthsPx: number[];
  rows: PptxTableRow[];
}

export interface PptxLineElement {
  kind: "line";
  id: string;
  x: number;
  y: number;
  w: number;
  h: number;
  rotationDeg: number;
  flipH: boolean;
  flipV: boolean;
  strokeColor: string;
  strokeWidthPx: number;
}

export interface PptxPlaceholderElement {
  kind: "placeholder";
  id: string;
  x: number;
  y: number;
  w: number;
  h: number;
  badge: "CHART" | "SMARTART" | "OBJECT";
  title: string;
  items?: string[];
}

export type PptxElement =
  | PptxShapeElement
  | PptxImageElement
  | PptxTableElement
  | PptxLineElement
  | PptxPlaceholderElement;

export interface PptxSlide {
  index: number;
  backgroundColor: string;
  backgroundGradient?: string;
  backgroundImageUrl?: string;
  elements: PptxElement[];
  notesText?: string;
}

export interface PptxDeck {
  slideWidthPx: number;
  slideHeightPx: number;
  aspectRatio: number;
  totalSlideCount: number;
  truncatedSlides: boolean;
  slides: PptxSlide[];
  objectUrls: string[];
}

export function revokePptxDeck(deck: PptxDeck | null | undefined): void {
  if (!deck) return;
  for (const url of deck.objectUrls) {
    try {
      URL.revokeObjectURL(url);
    } catch {
      // ignore already-revoked URLs
    }
  }
  deck.objectUrls.length = 0;
}

// MARK: - XML Namespace-Agnostic Helpers

function parseXml(xmlText: string): Document | null {
  try {
    const parser = new DOMParser();
    const doc = parser.parseFromString(xmlText, "application/xml");
    if (doc.getElementsByTagName("parsererror").length > 0) {
      return null;
    }
    return doc;
  } catch {
    return null;
  }
}

function directChildren(parent: Element | Document | null | undefined, localName: string): Element[] {
  if (!parent) return [];
  const out: Element[] = [];
  const children = parent.childNodes;
  for (let i = 0; i < children.length; i++) {
    const node = children[i];
    if (node.nodeType === 1) {
      const el = node as Element;
      if (el.localName === localName) out.push(el);
    }
  }
  return out;
}

function firstDirectChild(parent: Element | Document | null | undefined, localName: string): Element | null {
  if (!parent) return null;
  const children = parent.childNodes;
  for (let i = 0; i < children.length; i++) {
    const node = children[i];
    if (node.nodeType === 1) {
      const el = node as Element;
      if (el.localName === localName) return el;
    }
  }
  return null;
}

function descendantsByLocalName(parent: Element | Document | null | undefined, localName: string): Element[] {
  if (!parent) return [];
  const out: Element[] = [];
  const all = parent.getElementsByTagName("*");
  for (let i = 0; i < all.length; i++) {
    const el = all[i];
    if (el.localName === localName) out.push(el);
  }
  return out;
}

function firstDescendant(parent: Element | Document | null | undefined, localName: string): Element | null {
  if (!parent) return null;
  const all = parent.getElementsByTagName("*");
  for (let i = 0; i < all.length; i++) {
    const el = all[i];
    if (el.localName === localName) return el;
  }
  return null;
}

const OOXML_REL_NS = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

function attrLocal(el: Element | null | undefined, localName: string): string | null {
  if (!el) return null;
  const direct = el.getAttribute(localName);
  if (direct !== null) return direct;
  const attrs = el.attributes;
  for (let i = 0; i < attrs.length; i++) {
    if (attrs[i].localName === localName) {
      return attrs[i].value;
    }
  }
  return null;
}

/**
 * Resolves OOXML relationship attributes (e.g. `r:id`, `r:embed`, `r:link`), preferring
 * relationship-namespaced or prefixed attributes BEFORE falling back to unprefixed ones so
 * `<p:sldId id="256" r:id="rId2"/>` always resolves `"rId2"` instead of `"256"`.
 */
function attrRel(el: Element | null | undefined, localName: string): string | null {
  if (!el) return null;
  const byNs = el.getAttributeNS(OOXML_REL_NS, localName);
  if (byNs !== null) return byNs;
  const attrs = el.attributes;
  for (let i = 0; i < attrs.length; i++) {
    const a = attrs[i];
    const ns = a.namespaceURI ?? "";
    if (
      a.localName === localName &&
      (ns.toLowerCase().includes("relationships") || a.name.endsWith(`:${localName}`))
    ) {
      return a.value;
    }
  }
  return el.getAttribute(localName);
}

function intAttr(el: Element | null | undefined, localName: string, fallback = 0): number {
  const raw = attrLocal(el, localName);
  if (raw === null) return fallback;
  const parsed = Number.parseInt(raw, 10);
  return Number.isFinite(parsed) ? parsed : fallback;
}

// MARK: - Path, ZIP Lookup & Relationship Resolution

const zipLookupCache = new WeakMap<JSZip, Map<string, JSZip.JSZipObject>>();

function normalizeZipKey(path: string): string {
  return path.replace(/\\/g, "/").replace(/^\/+/, "").toLowerCase();
}

function findZipEntry(zip: JSZip, path: string): JSZip.JSZipObject | null {
  if (!path) return null;
  const normalized = path.replace(/\\/g, "/").replace(/^\/+/, "");
  const exact = zip.file(normalized) ?? zip.file(path);
  if (exact) return exact;

  let index = zipLookupCache.get(zip);
  if (!index) {
    index = new Map<string, JSZip.JSZipObject>();
    for (const [key, entry] of Object.entries(zip.files)) {
      if (!entry.dir) {
        index.set(normalizeZipKey(key), entry);
      }
    }
    zipLookupCache.set(zip, index);
  }
  return index.get(normalized.toLowerCase()) ?? null;
}

export function resolveOoxmlTarget(basePartPath: string, target: string): string {
  if (!target) return "";
  const normTarget = target.replace(/\\/g, "/");
  const normBase = basePartPath.replace(/\\/g, "/");
  if (normTarget.startsWith("/")) {
    return normTarget.replace(/^\/+/, "");
  }
  const baseParts = normBase.split("/");
  baseParts.pop(); // remove filename
  const relParts = normTarget.split("/");
  for (const part of relParts) {
    if (!part || part === ".") continue;
    if (part === "..") {
      baseParts.pop();
    } else {
      baseParts.push(part);
    }
  }
  return baseParts.join("/");
}

function relsPathForPart(partPath: string): string {
  const norm = partPath.replace(/\\/g, "/").replace(/^\/+/, "");
  const idx = norm.lastIndexOf("/");
  if (idx < 0) return `_rels/${norm}.rels`;
  const dir = norm.slice(0, idx);
  const file = norm.slice(idx + 1);
  return `${dir}/_rels/${file}.rels`;
}

interface RelEntry {
  id: string;
  type: string;
  target: string;
  resolvedPath: string;
  external: boolean;
}

async function readRels(
  zip: JSZip,
  partPath: string,
  budget: ExtractionBudget
): Promise<Map<string, RelEntry>> {
  const map = new Map<string, RelEntry>();
  const rPath = relsPathForPart(partPath);
  const file = findZipEntry(zip, rPath);
  if (!file) return map;
  const xmlText = await readZipTextSafe(file, budget);
  if (!xmlText) return map;
  const doc = parseXml(xmlText);
  if (!doc) return map;
  for (const rel of descendantsByLocalName(doc, "Relationship")) {
    const id = attrLocal(rel, "Id");
    const type = attrLocal(rel, "Type") ?? "";
    const target = attrLocal(rel, "Target") ?? "";
    const targetMode = attrLocal(rel, "TargetMode") ?? "";
    if (!id || !target) continue;
    const external = targetMode.toLowerCase() === "external";
    map.set(id, {
      id,
      type,
      target,
      resolvedPath: external ? target : resolveOoxmlTarget(partPath, target),
      external,
    });
  }
  return map;
}

function mimeFromMediaPath(mediaPath: string): string {
  const ext = mediaPath.split(".").pop()?.toLowerCase() ?? "";
  switch (ext) {
    case "png":
      return "image/png";
    case "jpg":
    case "jpeg":
      return "image/jpeg";
    case "gif":
      return "image/gif";
    case "webp":
      return "image/webp";
    case "svg":
      return "image/svg+xml";
    case "bmp":
      return "image/bmp";
    case "tif":
    case "tiff":
      return "image/tiff";
    case "ico":
      return "image/x-icon";
    default:
      return "application/octet-stream";
  }
}

// MARK: - OOXML Color & Theme Resolution

const DEFAULT_THEME_COLORS: Record<string, string> = {
  dk1: "18181B",
  lt1: "FFFFFF",
  dk2: "3F3F46",
  lt2: "F4F4F5",
  tx1: "18181B",
  tx2: "52525B",
  bg1: "FFFFFF",
  bg2: "F4F4F5",
  accent1: "2563EB",
  accent2: "EA580C",
  accent3: "71717A",
  accent4: "D97706",
  accent5: "0284C7",
  accent6: "16A34A",
  hlink: "2563EB",
  folHlink: "1D4ED8",
};

const PRESET_COLOR_HEX: Record<string, string> = {
  black: "000000",
  white: "FFFFFF",
  red: "DC2626",
  green: "16A34A",
  blue: "2563EB",
  yellow: "EAB308",
  orange: "EA580C",
  gray: "71717A",
  grey: "71717A",
  darkGray: "3F3F46",
  lightGray: "D4D4D8",
  silver: "D4D4D8",
  navy: "1E3A8A",
  teal: "0D9488",
  cyan: "06B6D4",
  brown: "78350F",
};

function clampByte(n: number): number {
  return Math.max(0, Math.min(255, Math.round(n)));
}

function hexToRgb(hex: string): [number, number, number] {
  const clean = hex.replace(/^#/, "").trim();
  if (clean.length !== 6) return [24, 24, 27];
  const r = Number.parseInt(clean.slice(0, 2), 16);
  const g = Number.parseInt(clean.slice(2, 4), 16);
  const b = Number.parseInt(clean.slice(4, 6), 16);
  if (!Number.isFinite(r) || !Number.isFinite(g) || !Number.isFinite(b)) {
    return [24, 24, 27];
  }
  return [r, g, b];
}

function rgbToHsl(r: number, g: number, b: number): [number, number, number] {
  const rn = r / 255;
  const gn = g / 255;
  const bn = b / 255;
  const max = Math.max(rn, gn, bn);
  const min = Math.min(rn, gn, bn);
  const l = (max + min) / 2;
  if (max === min) return [0, 0, l];
  const d = max - min;
  const s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
  let h = 0;
  if (max === rn) h = (gn - bn) / d + (gn < bn ? 6 : 0);
  else if (max === gn) h = (bn - rn) / d + 2;
  else h = (rn - gn) / d + 4;
  return [h / 6, s, l];
}

function hslToRgb(h: number, s: number, l: number): [number, number, number] {
  if (s === 0) {
    const v = clampByte(l * 255);
    return [v, v, v];
  }
  const hue2rgb = (p: number, q: number, tVal: number) => {
    let t = tVal;
    if (t < 0) t += 1;
    if (t > 1) t -= 1;
    if (t < 1 / 6) return p + (q - p) * 6 * t;
    if (t < 1 / 2) return q;
    if (t < 2 / 3) return p + (q - p) * (2 / 3 - t) * 6;
    return p;
  };
  const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
  const p = 2 * l - q;
  return [
    clampByte(hue2rgb(p, q, h + 1 / 3) * 255),
    clampByte(hue2rgb(p, q, h) * 255),
    clampByte(hue2rgb(p, q, h - 1 / 3) * 255),
  ];
}

function applyColorTransforms(
  baseHex: string,
  colorNode: Element
): string {
  let [r, g, b] = hexToRgb(baseHex);
  let alpha = 1;

  const children = colorNode.childNodes;
  for (let i = 0; i < children.length; i++) {
    const node = children[i];
    if (node.nodeType !== 1) continue;
    const mod = node as Element;
    const val = intAttr(mod, "val", 0) / 100000;
    switch (mod.localName) {
      case "alpha":
        alpha = Math.max(0, Math.min(1, val));
        break;
      case "tint":
        r = clampByte(r * val + 255 * (1 - val));
        g = clampByte(g * val + 255 * (1 - val));
        b = clampByte(b * val + 255 * (1 - val));
        break;
      case "shade":
        r = clampByte(r * val);
        g = clampByte(g * val);
        b = clampByte(b * val);
        break;
      case "lumMod": {
        const [h, s, l] = rgbToHsl(r, g, b);
        [r, g, b] = hslToRgb(h, s, Math.max(0, Math.min(1, l * val)));
        break;
      }
      case "lumOff": {
        const [h, s, l] = rgbToHsl(r, g, b);
        [r, g, b] = hslToRgb(h, s, Math.max(0, Math.min(1, l + val)));
        break;
      }
      default:
        break;
    }
  }

  if (alpha < 0.999) {
    return `rgba(${r}, ${g}, ${b}, ${Number(alpha.toFixed(3))})`;
  }
  return `rgb(${r}, ${g}, ${b})`;
}

function parseColorFromContainer(
  container: Element | null | undefined,
  themeColors: Record<string, string>
): string | undefined {
  if (!container) return undefined;
  const srgb = firstDirectChild(container, "srgbClr");
  if (srgb) {
    const val = attrLocal(srgb, "val");
    if (val && /^[0-9a-fA-F]{6}$/.test(val)) {
      return applyColorTransforms(val, srgb);
    }
  }
  const scheme = firstDirectChild(container, "schemeClr");
  if (scheme) {
    const val = attrLocal(scheme, "val") ?? "";
    const mapped = themeColors[val] ?? DEFAULT_THEME_COLORS[val];
    if (mapped) {
      return applyColorTransforms(mapped, scheme);
    }
  }
  const sys = firstDirectChild(container, "sysClr");
  if (sys) {
    const lastClr = attrLocal(sys, "lastClr");
    if (lastClr && /^[0-9a-fA-F]{6}$/.test(lastClr)) {
      return applyColorTransforms(lastClr, sys);
    }
  }
  const prst = firstDirectChild(container, "prstClr");
  if (prst) {
    const val = attrLocal(prst, "val") ?? "";
    const mapped = PRESET_COLOR_HEX[val];
    if (mapped) {
      return applyColorTransforms(mapped, prst);
    }
  }
  return undefined;
}

function parseGradientFill(
  gradFill: Element | null | undefined,
  themeColors: Record<string, string>
): string | undefined {
  if (!gradFill) return undefined;
  const gsLst = firstDirectChild(gradFill, "gsLst");
  if (!gsLst) return undefined;
  const stops: Array<{ pos: number; color: string }> = [];
  for (const gs of directChildren(gsLst, "gs")) {
    const pos = Math.max(0, Math.min(100, intAttr(gs, "pos", 0) / 1000));
    const color = parseColorFromContainer(gs, themeColors);
    if (color) stops.push({ pos, color });
  }
  if (stops.length < 2) return undefined;
  stops.sort((a, b) => a.pos - b.pos);
  const lin = firstDirectChild(gradFill, "lin");
  // OOXML angle: 0 = left-to-right (CSS 90deg), 5400000 = 90deg top-to-bottom (CSS 180deg)
  const ooxmlDeg = lin ? intAttr(lin, "ang", 5400000) / 60000 : 90;
  const cssDeg = (ooxmlDeg + 90) % 360;
  const stopStr = stops.map((s) => `${s.color} ${s.pos.toFixed(1)}%`).join(", ");
  return `linear-gradient(${cssDeg.toFixed(0)}deg, ${stopStr})`;
}

function extractThemeEaFont(fontGroup: Element | null | undefined): string | undefined {
  if (!fontGroup) return undefined;
  const ea = firstDirectChild(fontGroup, "ea");
  const eaFace = attrLocal(ea, "typeface");
  if (eaFace && eaFace.trim() && !eaFace.startsWith("+")) {
    return eaFace.trim();
  }
  const preferredScripts = ["Hans", "Hant", "Jpan", "Hang"];
  for (const script of preferredScripts) {
    for (const f of directChildren(fontGroup, "font")) {
      if (attrLocal(f, "script") === script) {
        const tf = attrLocal(f, "typeface");
        if (tf && tf.trim() && !tf.startsWith("+")) {
          return tf.trim();
        }
      }
    }
  }
  return undefined;
}

async function parseThemeColors(
  zip: JSZip,
  budget: ExtractionBudget
): Promise<{
  colors: Record<string, string>;
  majorFont?: string;
  minorFont?: string;
  majorEaFont?: string;
  minorEaFont?: string;
}> {
  const colors: Record<string, string> = { ...DEFAULT_THEME_COLORS };
  let majorFont: string | undefined;
  let minorFont: string | undefined;
  let majorEaFont: string | undefined;
  let minorEaFont: string | undefined;

  const themeCandidates = Object.keys(zip.files).filter((k) =>
    /^ppt\/theme\/theme\d*\.xml$/i.test(k.replace(/\\/g, "/").replace(/^\/+/, ""))
  );
  themeCandidates.sort();
  const themePath = themeCandidates[0];
  if (!themePath) return { colors, majorFont, minorFont, majorEaFont, minorEaFont };

  const file = findZipEntry(zip, themePath);
  if (!file) return { colors, majorFont, minorFont, majorEaFont, minorEaFont };
  const themeXml = await readZipTextSafe(file, budget);
  if (!themeXml) return { colors, majorFont, minorFont, majorEaFont, minorEaFont };
  const doc = parseXml(themeXml);
  if (!doc) return { colors, majorFont, minorFont, majorEaFont, minorEaFont };

  const clrScheme = firstDescendant(doc, "clrScheme");
  if (clrScheme) {
    const keys = [
      "dk1",
      "lt1",
      "dk2",
      "lt2",
      "accent1",
      "accent2",
      "accent3",
      "accent4",
      "accent5",
      "accent6",
      "hlink",
      "folHlink",
    ];
    for (const k of keys) {
      const node = firstDirectChild(clrScheme, k);
      if (!node) continue;
      const srgb = firstDirectChild(node, "srgbClr");
      const sys = firstDirectChild(node, "sysClr");
      const hex = attrLocal(srgb, "val") ?? attrLocal(sys, "lastClr");
      if (hex && /^[0-9a-fA-F]{6}$/.test(hex)) {
        colors[k] = hex;
      }
    }
    colors.tx1 = colors.dk1;
    colors.tx2 = colors.dk2;
    colors.bg1 = colors.lt1;
    colors.bg2 = colors.lt2;
  }

  const fontScheme = firstDescendant(doc, "fontScheme");
  if (fontScheme) {
    const major = firstDirectChild(fontScheme, "majorFont");
    const minor = firstDirectChild(fontScheme, "minorFont");
    const majLatin = firstDirectChild(major, "latin");
    const minLatin = firstDirectChild(minor, "latin");
    const majFace = attrLocal(majLatin, "typeface");
    const minFace = attrLocal(minLatin, "typeface");
    if (majFace && !majFace.startsWith("+")) majorFont = majFace;
    if (minFace && !minFace.startsWith("+")) minorFont = minFace;
    majorEaFont = extractThemeEaFont(major);
    minorEaFont = extractThemeEaFont(minor);
  }

  return { colors, majorFont, minorFont, majorEaFont, minorEaFont };
}

const CLR_MAP_KEYS = [
  "bg1",
  "tx1",
  "bg2",
  "tx2",
  "accent1",
  "accent2",
  "accent3",
  "accent4",
  "accent5",
  "accent6",
  "hlink",
  "folHlink",
] as const;

function extractColorMapFromDoc(doc: Document): Record<string, string> | undefined {
  const clrMap = firstDescendant(doc, "clrMap");
  const override = firstDescendant(doc, "overrideClrMapping");
  const node = override ?? clrMap;
  if (!node) return undefined;
  const map: Record<string, string> = {};
  let found = false;
  for (const key of CLR_MAP_KEYS) {
    const mapped = attrLocal(node, key);
    if (mapped) {
      map[key] = mapped;
      found = true;
    }
  }
  return found ? map : undefined;
}

function applyColorMap(
  baseTheme: Record<string, string>,
  colorMap?: Record<string, string>
): Record<string, string> {
  if (!colorMap) return baseTheme;
  const resolved: Record<string, string> = { ...baseTheme };
  for (const [logical, target] of Object.entries(colorMap)) {
    if (baseTheme[target]) {
      resolved[logical] = baseTheme[target];
    }
  }
  return resolved;
}

// MARK: - Layout Placeholder Geometry Lookup

interface BoxRect {
  x: number;
  y: number;
  w: number;
  h: number;
  rotationDeg: number;
  flipH: boolean;
  flipV: boolean;
}

interface LayoutInfo {
  backgroundColor?: string;
  backgroundGradient?: string;
  backgroundImagePath?: string;
  colorMap?: Record<string, string>;
  placeholdersByType: Map<string, BoxRect>;
  placeholdersByIdx: Map<string, BoxRect>;
}

function parseXfrm(xfrm: Element | null | undefined): BoxRect | null {
  if (!xfrm) return null;
  const off = firstDirectChild(xfrm, "off");
  const ext = firstDirectChild(xfrm, "ext");
  if (!off || !ext) return null;
  const w = intAttr(ext, "cx", 0) / EMU_PER_PX;
  const h = intAttr(ext, "cy", 0) / EMU_PER_PX;
  if (w <= 0 && h <= 0) return null;
  return {
    x: intAttr(off, "x", 0) / EMU_PER_PX,
    y: intAttr(off, "y", 0) / EMU_PER_PX,
    w,
    h,
    rotationDeg: intAttr(xfrm, "rot", 0) / 60000,
    flipH: attrLocal(xfrm, "flipH") === "1" || attrLocal(xfrm, "flipH") === "true",
    flipV: attrLocal(xfrm, "flipV") === "1" || attrLocal(xfrm, "flipV") === "true",
  };
}

function extractPlaceholderMeta(sp: Element): { type?: string; idx?: string } {
  const nvSpPr = firstDirectChild(sp, "nvSpPr");
  const nvPr = firstDirectChild(nvSpPr, "nvPr");
  const ph = firstDirectChild(nvPr, "ph");
  if (!ph) return {};
  return {
    type: attrLocal(ph, "type") ?? undefined,
    idx: attrLocal(ph, "idx") ?? undefined,
  };
}

function extractBackground(
  rootDoc: Document,
  rels: Map<string, RelEntry>,
  themeColors: Record<string, string>
): { color?: string; gradient?: string; imagePath?: string } {
  const cSld = firstDescendant(rootDoc, "cSld");
  const bg = firstDirectChild(cSld, "bg");
  if (!bg) return {};
  const bgPr = firstDirectChild(bg, "bgPr");
  if (bgPr) {
    const solid = firstDirectChild(bgPr, "solidFill");
    if (solid) {
      const color = parseColorFromContainer(solid, themeColors);
      if (color) return { color };
    }
    const grad = firstDirectChild(bgPr, "gradFill");
    if (grad) {
      const gradient = parseGradientFill(grad, themeColors);
      if (gradient) return { gradient };
    }
    const blipFill = firstDirectChild(bgPr, "blipFill");
    const blip = firstDirectChild(blipFill, "blip");
    const rId = attrRel(blip, "embed") ?? attrRel(blip, "link");
    if (rId) {
      const rel = rels.get(rId);
      if (rel && !rel.external) {
        return { imagePath: rel.resolvedPath };
      }
    }
  }
  const bgRef = firstDirectChild(bg, "bgRef");
  if (bgRef) {
    const color = parseColorFromContainer(bgRef, themeColors);
    if (color) return { color };
  }
  return {};
}

async function parseLayoutPart(
  zip: JSZip,
  partPath: string,
  themeColors: Record<string, string>,
  cache: Map<string, LayoutInfo>,
  budget: ExtractionBudget,
  depth = 0
): Promise<LayoutInfo> {
  const cacheKey = normalizeZipKey(partPath);
  const cached = cache.get(cacheKey);
  if (cached) return cached;

  const info: LayoutInfo = {
    placeholdersByType: new Map(),
    placeholdersByIdx: new Map(),
  };
  cache.set(cacheKey, info);
  if (depth >= MAX_LAYOUT_DEPTH) return info;

  const file = findZipEntry(zip, partPath);
  if (!file) return info;
  const layoutXml = await readZipTextSafe(file, budget);
  if (!layoutXml) return info;
  const doc = parseXml(layoutXml);
  if (!doc) return info;

  const rels = await readRels(zip, partPath, budget);

  // Inherit from slideMaster if this is a slideLayout
  for (const rel of rels.values()) {
    if (!rel.external && rel.type.toLowerCase().includes("slidemaster")) {
      const master = await parseLayoutPart(
        zip,
        rel.resolvedPath,
        themeColors,
        cache,
        budget,
        depth + 1
      );
      info.backgroundColor = master.backgroundColor;
      info.backgroundGradient = master.backgroundGradient;
      info.backgroundImagePath = master.backgroundImagePath;
      if (master.colorMap) info.colorMap = { ...master.colorMap };
      for (const [k, v] of master.placeholdersByType) info.placeholdersByType.set(k, v);
      for (const [k, v] of master.placeholdersByIdx) info.placeholdersByIdx.set(k, v);
      break;
    }
  }

  const ownColorMap = extractColorMapFromDoc(doc);
  if (ownColorMap) {
    info.colorMap = { ...(info.colorMap ?? {}), ...ownColorMap };
  }
  const effectiveColors = applyColorMap(themeColors, info.colorMap);

  const bg = extractBackground(doc, rels, effectiveColors);
  if (bg.color) info.backgroundColor = bg.color;
  if (bg.gradient) info.backgroundGradient = bg.gradient;
  if (bg.imagePath) info.backgroundImagePath = bg.imagePath;

  const spTree = firstDescendant(doc, "spTree");
  for (const sp of directChildren(spTree, "sp")) {
    const ph = extractPlaceholderMeta(sp);
    if (!ph.type && !ph.idx) continue;
    const spPr = firstDirectChild(sp, "spPr");
    const box = parseXfrm(firstDirectChild(spPr, "xfrm"));
    if (!box) continue;
    if (ph.type) info.placeholdersByType.set(ph.type, box);
    if (ph.idx) info.placeholdersByIdx.set(ph.idx, box);
  }

  return info;
}

// MARK: - Text & Paragraph Parsing

function resolveDefaultFontSizePx(placeholderType?: string): number {
  switch (placeholderType) {
    case "ctrTitle":
    case "title":
      return 42;
    case "subTitle":
      return 24;
    case "sldNum":
    case "ftr":
    case "dt":
      return 12;
    default:
      return 18;
  }
}

function parseNormAutofit(bodyPr: Element | null | undefined): {
  fontScale: number;
  lnSpcReduction: number;
} {
  if (!bodyPr) return { fontScale: 1, lnSpcReduction: 0 };
  const normAutofit = firstDirectChild(bodyPr, "normAutofit");
  if (!normAutofit) return { fontScale: 1, lnSpcReduction: 0 };
  const rawFontScale = attrLocal(normAutofit, "fontScale");
  const rawLnRed = attrLocal(normAutofit, "lnSpcReduction");
  const fontScale = rawFontScale
    ? Math.max(0.35, Math.min(1.0, intAttr(normAutofit, "fontScale", 100000) / 100000))
    : 1;
  const lnSpcReduction = rawLnRed
    ? Math.max(0, Math.min(0.4, intAttr(normAutofit, "lnSpcReduction", 0) / 100000))
    : 0;
  return { fontScale, lnSpcReduction };
}

function resolveFontToken(
  raw: string | null | undefined,
  majorFont?: string,
  minorFont?: string,
  majorEaFont?: string,
  minorEaFont?: string
): string | undefined {
  if (!raw) return undefined;
  const trimmed = raw.trim();
  if (!trimmed) return undefined;
  if (trimmed === "+mj-lt") return majorFont;
  if (trimmed === "+mn-lt") return minorFont;
  if (trimmed === "+mj-ea") return majorEaFont ?? majorFont;
  if (trimmed === "+mn-ea") return minorEaFont ?? minorFont;
  if (trimmed.startsWith("+")) return undefined;
  return trimmed;
}

function buildRunFontFamily(
  rPr: Element | null | undefined,
  pDefRPr: Element | null | undefined,
  lvlDefRPr: Element | null | undefined,
  majorFont?: string,
  minorFont?: string,
  majorEaFont?: string,
  minorEaFont?: string,
  isTitle = false
): string | undefined {
  const latinRaw =
    attrLocal(firstDirectChild(rPr, "latin"), "typeface") ??
    attrLocal(firstDirectChild(pDefRPr, "latin"), "typeface") ??
    attrLocal(firstDirectChild(lvlDefRPr, "latin"), "typeface");
  const eaRaw =
    attrLocal(firstDirectChild(rPr, "ea"), "typeface") ??
    attrLocal(firstDirectChild(pDefRPr, "ea"), "typeface") ??
    attrLocal(firstDirectChild(lvlDefRPr, "ea"), "typeface");

  const latinFace = resolveFontToken(latinRaw, majorFont, minorFont, majorEaFont, minorEaFont);
  const eaFace =
    resolveFontToken(eaRaw, majorFont, minorFont, majorEaFont, minorEaFont) ??
    (isTitle ? majorEaFont : minorEaFont);

  const faces: string[] = [];
  if (latinFace) faces.push(latinFace);
  if (eaFace && !faces.includes(eaFace)) faces.push(eaFace);
  if (faces.length === 0) return undefined;
  return faces
    .map((f) => `"${f.replace(/["\\;{}\r\n]/g, "").trim()}"`)
    .filter((f) => f !== '""')
    .join(", ") || undefined;
}

function parseParagraphs(
  txBody: Element | null | undefined,
  themeColors: Record<string, string>,
  defaultFontSizePx: number,
  defaultTextColor: string,
  minorFont?: string,
  majorFont?: string,
  isTitle = false,
  minorEaFont?: string,
  majorEaFont?: string
): PptxParagraph[] {
  if (!txBody) return [];
  const paragraphs: PptxParagraph[] = [];
  const bodyPr = firstDirectChild(txBody, "bodyPr");
  const { fontScale, lnSpcReduction } = parseNormAutofit(bodyPr);
  const lstStyle = firstDirectChild(txBody, "lstStyle");
  let autoNumCounter = 1;

  for (const p of directChildren(txBody, "p")) {
    const pPr = firstDirectChild(p, "pPr");
    const lvl = Math.max(0, Math.min(8, intAttr(pPr, "lvl", 0)));

    // Alignment
    const algn = attrLocal(pPr, "algn") ?? "";
    let align: PptxParagraph["align"] = isTitle ? "center" : "left";
    if (algn === "ctr") align = "center";
    else if (algn === "r") align = "right";
    else if (algn === "just" || algn === "dist") align = "justify";
    else if (algn === "l") align = "left";

    // Level default style from lstStyle (lvl1pPr .. lvl9pPr)
    const lvlStyle = lstStyle ? firstDirectChild(lstStyle, `lvl${lvl + 1}pPr`) : null;
    const lvlDefRPr = firstDirectChild(lvlStyle, "defRPr");
    const pDefRPr = firstDirectChild(pPr, "defRPr");

    const baseSzAttr = attrLocal(pDefRPr, "sz") ?? attrLocal(lvlDefRPr, "sz");
    const parsedBaseSz = baseSzAttr ? Number.parseInt(baseSzAttr, 10) : NaN;
    const rawParaFontPx =
      Number.isFinite(parsedBaseSz) && parsedBaseSz > 0
        ? Math.max(8, Math.min(200, (parsedBaseSz / 100) * (96 / 72)))
        : Math.max(11, defaultFontSizePx * Math.pow(0.9, lvl));
    const paraDefaultFontPx = Math.max(8, rawParaFontPx * fontScale);

    // Bullets
    let bulletChar: string | undefined;
    const buNone = firstDirectChild(pPr, "buNone");
    const buChar = firstDirectChild(pPr, "buChar");
    const buAutoNum = firstDirectChild(pPr, "buAutoNum");
    if (!buNone) {
      if (buChar) {
        const ch = attrLocal(buChar, "char");
        bulletChar = ch && ch.trim() ? ch : "•";
        autoNumCounter = 1;
      } else if (buAutoNum) {
        bulletChar = `${autoNumCounter++}.`;
      } else {
        autoNumCounter = 1;
      }
    } else {
      autoNumCounter = 1;
    }

    // Spacing
    const spcBef = firstDirectChild(pPr, "spcBef");
    const spcAft = firstDirectChild(pPr, "spcAft");
    const spcBefPts = firstDirectChild(spcBef, "spcPts");
    const spcAftPts = firstDirectChild(spcAft, "spcPts");
    const spaceBeforePx = spcBefPts ? (intAttr(spcBefPts, "val", 0) / 100) * (96 / 72) : 0;
    const spaceAfterPx = spcAftPts ? (intAttr(spcAftPts, "val", 0) / 100) * (96 / 72) : 4;

    const lnSpc = firstDirectChild(pPr, "lnSpc");
    const spcPct = firstDirectChild(lnSpc, "spcPct");
    const baseLineHeight = spcPct
      ? Math.max(1.0, Math.min(2.4, intAttr(spcPct, "val", 120000) / 100000))
      : 1.25;
    const lineHeight = Math.max(1.0, baseLineHeight - lnSpcReduction);

    const runs: PptxTextRun[] = [];
    const childNodes = p.childNodes;
    for (let i = 0; i < childNodes.length; i++) {
      const node = childNodes[i];
      if (node.nodeType !== 1) continue;
      const el = node as Element;
      if (el.localName === "r" || el.localName === "fld") {
        const tNode = firstDirectChild(el, "t");
        const text = tNode?.textContent ?? "";
        if (!text) continue;

        const rPr = firstDirectChild(el, "rPr");
        const szRaw = attrLocal(rPr, "sz");
        const parsedSz = szRaw ? Number.parseInt(szRaw, 10) : NaN;
        const fontSizePx =
          Number.isFinite(parsedSz) && parsedSz > 0
            ? Math.max(8, Math.min(200, (parsedSz / 100) * (96 / 72) * fontScale))
            : paraDefaultFontPx;

        const bAttr = attrLocal(rPr, "b") ?? attrLocal(pDefRPr, "b") ?? attrLocal(lvlDefRPr, "b");
        const iAttr = attrLocal(rPr, "i") ?? attrLocal(pDefRPr, "i") ?? attrLocal(lvlDefRPr, "i");
        const uAttr = attrLocal(rPr, "u");
        const sAttr = attrLocal(rPr, "strike");

        const solidFill =
          firstDirectChild(rPr, "solidFill") ??
          firstDirectChild(pDefRPr, "solidFill") ??
          firstDirectChild(lvlDefRPr, "solidFill");
        const color = parseColorFromContainer(solidFill, themeColors) ?? defaultTextColor;

        const fontFamily = buildRunFontFamily(
          rPr,
          pDefRPr,
          lvlDefRPr,
          majorFont,
          minorFont,
          majorEaFont,
          minorEaFont,
          isTitle
        );

        runs.push({
          text,
          fontSizePx,
          bold: bAttr === "1" || bAttr === "true" || (isTitle && bAttr !== "0"),
          italic: iAttr === "1" || iAttr === "true",
          underline: Boolean(uAttr && uAttr !== "none"),
          strikethrough: Boolean(sAttr && sAttr !== "noStrike"),
          color,
          fontFamily,
        });
      } else if (el.localName === "br") {
        runs.push({
          text: "\n",
          fontSizePx: paraDefaultFontPx,
          bold: false,
          italic: false,
          underline: false,
          strikethrough: false,
        });
      }
    }

    if (runs.length > 0) {
      paragraphs.push({
        align,
        level: lvl,
        bulletChar,
        spaceBeforePx,
        spaceAfterPx,
        lineHeight,
        runs,
      });
    }
  }

  return paragraphs;
}

// MARK: - Shape / Picture / Table / Group Parsing

interface GroupTransform {
  offsetX: number;
  offsetY: number;
  scaleX: number;
  scaleY: number;
}

const IDENTITY_TRANSFORM: GroupTransform = {
  offsetX: 0,
  offsetY: 0,
  scaleX: 1,
  scaleY: 1,
};

function applyGroupTransform(box: BoxRect, tf: GroupTransform): BoxRect {
  return {
    ...box,
    x: tf.offsetX + box.x * tf.scaleX,
    y: tf.offsetY + box.y * tf.scaleY,
    w: box.w * tf.scaleX,
    h: box.h * tf.scaleY,
  };
}

function borderRadiusFromGeometry(prstGeom: Element | null): string | undefined {
  const prst = attrLocal(prstGeom, "prst");
  if (!prst) return undefined;
  if (prst === "ellipse" || prst === "oval") return "9999px";
  if (prst === "roundRect" || prst === "snipRoundRect" || prst === "round2SameRect") {
    return "10px";
  }
  return undefined;
}

function parseAnchor(bodyPr: Element | null | undefined): "top" | "middle" | "bottom" {
  const anchor = attrLocal(bodyPr, "anchor");
  if (anchor === "ctr") return "middle";
  if (anchor === "b") return "bottom";
  return "top";
}

function parseBodyInsets(bodyPr: Element | null | undefined): { l: number; t: number; r: number; b: number } {
  return {
    l: bodyPr && attrLocal(bodyPr, "lIns") !== null ? intAttr(bodyPr, "lIns") / EMU_PER_PX : 8,
    t: bodyPr && attrLocal(bodyPr, "tIns") !== null ? intAttr(bodyPr, "tIns") / EMU_PER_PX : 5,
    r: bodyPr && attrLocal(bodyPr, "rIns") !== null ? intAttr(bodyPr, "rIns") / EMU_PER_PX : 8,
    b: bodyPr && attrLocal(bodyPr, "bIns") !== null ? intAttr(bodyPr, "bIns") / EMU_PER_PX : 5,
  };
}

async function resolveMediaUrl(
  zip: JSZip,
  mediaPath: string,
  mediaUrlCache: Map<string, string>,
  objectUrls: string[],
  budget: ExtractionBudget,
  signal?: AbortSignal
): Promise<string | null> {
  if (signal?.aborted || budget.remainingBytes <= 0) return null;
  const cacheKey = normalizeZipKey(mediaPath);
  const cached = mediaUrlCache.get(cacheKey);
  if (cached) return cached;

  const entry = findZipEntry(zip, mediaPath);
  if (!entry) return null;

  // Skip vector WMF/EMF binaries that browsers cannot decode directly
  const ext = mediaPath.split(".").pop()?.toLowerCase() ?? "";
  if (ext === "wmf" || ext === "emf") return null;

  const est = estimatedUncompressedSize(entry);
  if (est !== null && (est > MAX_MEDIA_IMAGE_BYTES || est > budget.remainingBytes)) {
    return null;
  }

  const ab = await entry.async("arraybuffer");
  if (signal?.aborted) return null;
  if (ab.byteLength === 0 || ab.byteLength > MAX_MEDIA_IMAGE_BYTES || ab.byteLength > budget.remainingBytes) {
    return null;
  }
  budget.remainingBytes = Math.max(0, budget.remainingBytes - ab.byteLength);

  const blob = new Blob([ab], { type: mimeFromMediaPath(mediaPath) });
  const url = URL.createObjectURL(blob);
  mediaUrlCache.set(cacheKey, url);
  objectUrls.push(url);
  return url;
}

async function parseTreeNodes(
  container: Element,
  tf: GroupTransform,
  ctx: {
    zip: JSZip;
    rels: Map<string, RelEntry>;
    layout: LayoutInfo | null;
    themeColors: Record<string, string>;
    defaultTextColor: string;
    majorFont?: string;
    minorFont?: string;
    majorEaFont?: string;
    minorEaFont?: string;
    mediaUrlCache: Map<string, string>;
    objectUrls: string[];
    budget: ExtractionBudget;
    signal?: AbortSignal;
    idCounter: { n: number };
    elementBudget: { count: number };
  },
  depth = 0
): Promise<PptxElement[]> {
  if (depth > MAX_GROUP_DEPTH || ctx.elementBudget.count >= MAX_ELEMENTS_PER_SLIDE) {
    return [];
  }
  const elements: PptxElement[] = [];
  const children = container.childNodes;

  for (let i = 0; i < children.length; i++) {
    if (ctx.signal?.aborted || ctx.elementBudget.count >= MAX_ELEMENTS_PER_SLIDE) {
      return elements;
    }
    const node = children[i];
    if (node.nodeType !== 1) continue;
    const el = node as Element;

    if (el.localName === "sp") {
      const spPr = firstDirectChild(el, "spPr");
      const ph = extractPlaceholderMeta(el);
      let rawBox = parseXfrm(firstDirectChild(spPr, "xfrm"));
      if (!rawBox && ctx.layout) {
        if (ph.idx && ctx.layout.placeholdersByIdx.has(ph.idx)) {
          rawBox = ctx.layout.placeholdersByIdx.get(ph.idx)!;
        } else if (ph.type && ctx.layout.placeholdersByType.has(ph.type)) {
          rawBox = ctx.layout.placeholdersByType.get(ph.type)!;
        }
      }
      if (!rawBox) continue;
      const box = applyGroupTransform(rawBox, tf);

      // Shape fill
      const noFill = firstDirectChild(spPr, "noFill");
      let fillColor: string | undefined;
      let fillGradient: string | undefined;
      if (!noFill) {
        const solidFill = firstDirectChild(spPr, "solidFill");
        const gradFill = firstDirectChild(spPr, "gradFill");
        if (solidFill) fillColor = parseColorFromContainer(solidFill, ctx.themeColors);
        else if (gradFill) fillGradient = parseGradientFill(gradFill, ctx.themeColors);
        else {
          // Check p:style/a:fillRef when shape has a preset geometry without explicit fill
          const styleNode = firstDirectChild(el, "style");
          const fillRef = firstDirectChild(styleNode, "fillRef");
          if (fillRef && intAttr(fillRef, "idx", 0) > 0) {
            fillColor = parseColorFromContainer(fillRef, ctx.themeColors);
          }
        }
      }

      // Stroke
      const ln = firstDirectChild(spPr, "ln");
      const lnNoFill = firstDirectChild(ln, "noFill");
      let strokeColor: string | undefined;
      let strokeWidthPx = 0;
      if (ln && !lnNoFill) {
        const lnSolid = firstDirectChild(ln, "solidFill");
        strokeColor = parseColorFromContainer(lnSolid, ctx.themeColors);
        const wEmu = intAttr(ln, "w", 12700);
        strokeWidthPx = strokeColor ? Math.max(1, wEmu / EMU_PER_PX) : 0;
      }

      const txBody = firstDirectChild(el, "txBody");
      const bodyPr = firstDirectChild(txBody, "bodyPr");
      const isTitle = ph.type === "title" || ph.type === "ctrTitle";
      const styleNodeForFont = firstDirectChild(el, "style");
      const fontRefNode = firstDirectChild(styleNodeForFont, "fontRef");
      const fontRefColor = parseColorFromContainer(fontRefNode, ctx.themeColors);
      const surfaceFill = fillColor ?? fillGradient;
      const shapeDefaultTextColor =
        fontRefColor ??
        (surfaceFill
          ? isDarkCssColor(surfaceFill)
            ? `#${ctx.themeColors.lt1 ?? "FFFFFF"}`
            : `#${ctx.themeColors.dk1 ?? "18181B"}`
          : ctx.defaultTextColor);
      const paragraphs = parseParagraphs(
        txBody,
        ctx.themeColors,
        resolveDefaultFontSizePx(ph.type),
        shapeDefaultTextColor,
        ctx.minorFont,
        ctx.majorFont,
        isTitle,
        ctx.minorEaFont,
        ctx.majorEaFont
      );

      // Skip invisible empty decorative placeholders
      if (!fillColor && !fillGradient && !strokeColor && paragraphs.length === 0) {
        continue;
      }

      ctx.elementBudget.count++;
      elements.push({
        kind: "shape",
        id: `sp-${ctx.idCounter.n++}`,
        x: box.x,
        y: box.y,
        w: box.w,
        h: box.h,
        rotationDeg: box.rotationDeg,
        flipH: box.flipH,
        flipV: box.flipV,
        fillColor,
        fillGradient,
        strokeColor,
        strokeWidthPx,
        borderRadius: borderRadiusFromGeometry(firstDirectChild(spPr, "prstGeom")),
        verticalAlign: parseAnchor(bodyPr),
        insets: parseBodyInsets(bodyPr),
        paragraphs,
      });
    } else if (el.localName === "pic") {
      const spPr = firstDirectChild(el, "spPr");
      const rawBox = parseXfrm(firstDirectChild(spPr, "xfrm"));
      if (!rawBox) continue;
      const box = applyGroupTransform(rawBox, tf);

      const blipFill = firstDirectChild(el, "blipFill");
      const blip = firstDirectChild(blipFill, "blip");
      const rId = attrRel(blip, "embed") ?? attrRel(blip, "link");
      if (!rId) continue;
      const rel = ctx.rels.get(rId);
      if (!rel || rel.external) continue;

      const src = await resolveMediaUrl(
        ctx.zip,
        rel.resolvedPath,
        ctx.mediaUrlCache,
        ctx.objectUrls,
        ctx.budget,
        ctx.signal
      );
      if (!src) continue;

      const nvPicPr = firstDirectChild(el, "nvPicPr");
      const cNvPr = firstDirectChild(nvPicPr, "cNvPr");
      const alt = attrLocal(cNvPr, "descr") ?? attrLocal(cNvPr, "name") ?? "Slide image";
      const srcRect = firstDirectChild(blipFill, "srcRect");
      const hasCrop = Boolean(
        srcRect &&
          (attrLocal(srcRect, "l") ||
            attrLocal(srcRect, "t") ||
            attrLocal(srcRect, "r") ||
            attrLocal(srcRect, "b"))
      );

      ctx.elementBudget.count++;
      elements.push({
        kind: "image",
        id: `pic-${ctx.idCounter.n++}`,
        x: box.x,
        y: box.y,
        w: box.w,
        h: box.h,
        rotationDeg: box.rotationDeg,
        flipH: box.flipH,
        flipV: box.flipV,
        src,
        alt,
        objectFit: hasCrop ? "cover" : "fill",
      });
    } else if (el.localName === "graphicFrame") {
      const rawBox = parseXfrm(firstDirectChild(el, "xfrm"));
      if (!rawBox) continue;
      const box = applyGroupTransform(rawBox, tf);
      const tbl = firstDescendant(el, "tbl");

      if (!tbl) {
        const chartNode = firstDescendant(el, "chart");
        const dgmRelIds = firstDescendant(el, "relIds");
        if (chartNode) {
          let chartTitle = "Chart";
          const rId = attrRel(chartNode, "id");
          const rel = rId ? ctx.rels.get(rId) : undefined;
          if (rel && !rel.external) {
            const chartFile = findZipEntry(ctx.zip, rel.resolvedPath);
            const chartXml = await readZipTextSafe(chartFile, ctx.budget);
            if (chartXml) {
              const chartDoc = parseXml(chartXml);
              const titleEl = firstDescendant(chartDoc, "title");
              const tParts = descendantsByLocalName(titleEl, "t")
                .map((t) => (t.textContent ?? "").trim())
                .filter(Boolean);
              if (tParts.length > 0) {
                chartTitle = tParts.join(" ").slice(0, 120);
              }
            }
          }
          ctx.elementBudget.count++;
          elements.push({
            kind: "placeholder",
            id: `chart-${ctx.idCounter.n++}`,
            x: box.x,
            y: box.y,
            w: box.w,
            h: box.h,
            badge: "CHART",
            title: chartTitle,
          });
        } else if (dgmRelIds) {
          const items: string[] = [];
          const dmId = attrRel(dgmRelIds, "dm");
          const rel = dmId ? ctx.rels.get(dmId) : undefined;
          if (rel && !rel.external) {
            const dmFile = findZipEntry(ctx.zip, rel.resolvedPath);
            const dmXml = await readZipTextSafe(dmFile, ctx.budget);
            if (dmXml) {
              const dmDoc = parseXml(dmXml);
              for (const t of descendantsByLocalName(dmDoc, "t")) {
                const text = (t.textContent ?? "").trim();
                if (text && !items.includes(text)) {
                  items.push(text.slice(0, 80));
                  if (items.length >= 6) break;
                }
              }
            }
          }
          ctx.elementBudget.count++;
          elements.push({
            kind: "placeholder",
            id: `dgm-${ctx.idCounter.n++}`,
            x: box.x,
            y: box.y,
            w: box.w,
            h: box.h,
            badge: "SMARTART",
            title: items[0] ?? "SmartArt Diagram",
            items: items.length > 1 ? items : undefined,
          });
        }
        continue;
      }

      const tblGrid = firstDirectChild(tbl, "tblGrid");
      const colWidthsPx = directChildren(tblGrid, "gridCol")
        .slice(0, MAX_TABLE_COLS)
        .map((c) => Math.max(24, (intAttr(c, "w", 914400) / EMU_PER_PX) * tf.scaleX));

      const rows: PptxTableRow[] = [];
      for (const tr of directChildren(tbl, "tr").slice(0, MAX_TABLE_ROWS)) {
        const heightPx = Math.max(24, (intAttr(tr, "h", 370840) / EMU_PER_PX) * tf.scaleY);
        const cells: PptxTableCell[] = [];
        for (const tc of directChildren(tr, "tc").slice(0, MAX_TABLE_COLS)) {
          const colSpan = Math.max(1, intAttr(tc, "gridSpan", 1));
          const rowSpan = Math.max(1, intAttr(tc, "rowSpan", 1));
          const hMerge = attrLocal(tc, "hMerge") === "1" || attrLocal(tc, "hMerge") === "true";
          const vMerge = attrLocal(tc, "vMerge") === "1" || attrLocal(tc, "vMerge") === "true";

          const tcPr = firstDirectChild(tc, "tcPr");
          const solidFill = firstDirectChild(tcPr, "solidFill");
          const fillColor = parseColorFromContainer(solidFill, ctx.themeColors);
          const lnB = firstDirectChild(tcPr, "lnB") ?? firstDirectChild(tcPr, "lnL");
          const borderColor = parseColorFromContainer(
            firstDirectChild(lnB, "solidFill"),
            ctx.themeColors
          );
          const anchor = attrLocal(tcPr, "anchor");
          const verticalAlign: "top" | "middle" | "bottom" =
            anchor === "ctr" ? "middle" : anchor === "b" ? "bottom" : "top";

          const cellDefaultTextColor = fillColor
            ? isDarkCssColor(fillColor)
              ? `#${ctx.themeColors.lt1 ?? "FFFFFF"}`
              : `#${ctx.themeColors.dk1 ?? "18181B"}`
            : ctx.defaultTextColor;

          const txBody = firstDirectChild(tc, "txBody");
          const paragraphs = parseParagraphs(
            txBody,
            ctx.themeColors,
            14,
            cellDefaultTextColor,
            ctx.minorFont,
            ctx.majorFont,
            false,
            ctx.minorEaFont,
            ctx.majorEaFont
          );

          cells.push({
            colSpan,
            rowSpan,
            hidden: hMerge || vMerge,
            fillColor,
            borderColor,
            verticalAlign,
            paragraphs,
          });
        }
        rows.push({ heightPx, cells });
      }

      if (rows.length > 0) {
        ctx.elementBudget.count++;
        elements.push({
          kind: "table",
          id: `tbl-${ctx.idCounter.n++}`,
          x: box.x,
          y: box.y,
          w: box.w,
          h: box.h,
          colWidthsPx,
          rows,
        });
      }
    } else if (el.localName === "cxnSp") {
      const spPr = firstDirectChild(el, "spPr");
      const rawBox = parseXfrm(firstDirectChild(spPr, "xfrm"));
      if (!rawBox) continue;
      const box = applyGroupTransform(rawBox, tf);
      const ln = firstDirectChild(spPr, "ln");
      const strokeColor =
        parseColorFromContainer(firstDirectChild(ln, "solidFill"), ctx.themeColors) ?? "#71717A";
      const strokeWidthPx = Math.max(1, intAttr(ln, "w", 12700) / EMU_PER_PX);
      ctx.elementBudget.count++;
      elements.push({
        kind: "line",
        id: `ln-${ctx.idCounter.n++}`,
        x: box.x,
        y: box.y,
        w: Math.max(0, box.w),
        h: Math.max(0, box.h),
        rotationDeg: box.rotationDeg,
        flipH: box.flipH,
        flipV: box.flipV,
        strokeColor,
        strokeWidthPx,
      });
    } else if (el.localName === "grpSp") {
      const grpSpPr = firstDirectChild(el, "grpSpPr");
      const xfrm = firstDirectChild(grpSpPr, "xfrm");
      const off = firstDirectChild(xfrm, "off");
      const ext = firstDirectChild(xfrm, "ext");
      const chOff = firstDirectChild(xfrm, "chOff");
      const chExt = firstDirectChild(xfrm, "chExt");

      let childTf = tf;
      if (off && ext && chOff && chExt) {
        const gX = intAttr(off, "x", 0) / EMU_PER_PX;
        const gY = intAttr(off, "y", 0) / EMU_PER_PX;
        const gW = intAttr(ext, "cx", 0) / EMU_PER_PX;
        const gH = intAttr(ext, "cy", 0) / EMU_PER_PX;
        const cX = intAttr(chOff, "x", 0) / EMU_PER_PX;
        const cY = intAttr(chOff, "y", 0) / EMU_PER_PX;
        const cW = intAttr(chExt, "cx", 0) / EMU_PER_PX;
        const cH = intAttr(chExt, "cy", 0) / EMU_PER_PX;
        if (cW > 0 && cH > 0) {
          const sx = (gW / cW) * tf.scaleX;
          const sy = (gH / cH) * tf.scaleY;
          childTf = {
            offsetX: tf.offsetX + gX * tf.scaleX - cX * sx,
            offsetY: tf.offsetY + gY * tf.scaleY - cY * sy,
            scaleX: sx,
            scaleY: sy,
          };
        }
      }

      const nested = await parseTreeNodes(el, childTf, ctx, depth + 1);
      elements.push(...nested);
    }
  }

  return elements;
}

// MARK: - Main Entry Point

function isDarkCssColor(css: string | undefined): boolean {
  if (!css) return false;
  const m = css.match(/rgba?\((\d+),\s*(\d+),\s*(\d+)/i);
  if (m) {
    const r = Number(m[1]);
    const g = Number(m[2]);
    const b = Number(m[3]);
    const luminance = (0.299 * r + 0.587 * g + 0.114 * b) / 255;
    return luminance < 0.42;
  }
  const hexMatch = css.match(/#([0-9a-fA-F]{6}|[0-9a-fA-F]{3})\b/);
  if (hexMatch) {
    let hex = hexMatch[1];
    if (hex.length === 3) {
      hex = hex[0] + hex[0] + hex[1] + hex[1] + hex[2] + hex[2];
    }
    const [r, g, b] = hexToRgb(hex);
    const luminance = (0.299 * r + 0.587 * g + 0.114 * b) / 255;
    return luminance < 0.42;
  }
  return false;
}

export async function parsePptxBytes(
  bytes: Uint8Array,
  signal?: AbortSignal,
  onProgress?: (partialDeck: PptxDeck) => void
): Promise<PptxDeck> {
  const objectUrls: string[] = [];
  const mediaUrlCache = new Map<string, string>();
  const budget: ExtractionBudget = { remainingBytes: MAX_TOTAL_EXTRACTED_BYTES };

  const cleanupOnAbort = () => {
    for (const url of objectUrls) {
      try {
        URL.revokeObjectURL(url);
      } catch {
        // ignore
      }
    }
    objectUrls.length = 0;
  };

  try {
    const zip = await JSZip.loadAsync(bytes);
    if (signal?.aborted) {
      cleanupOnAbort();
      throw new DOMException("Aborted", "AbortError");
    }

    const theme = await parseThemeColors(zip, budget);
    const presFile = findZipEntry(zip, "ppt/presentation.xml");
    const presRels = await readRels(zip, "ppt/presentation.xml", budget);

    let slideWidthEmu = DEFAULT_SLIDE_WIDTH_EMU;
    let slideHeightEmu = DEFAULT_SLIDE_HEIGHT_EMU;
    const orderedSlidePaths: string[] = [];

    if (presFile) {
      const presXml = await readZipTextSafe(presFile, budget);
      const presDoc = presXml ? parseXml(presXml) : null;
      if (presDoc) {
        const sldSz = firstDescendant(presDoc, "sldSz");
        if (sldSz) {
          const cx = intAttr(sldSz, "cx", 0);
          const cy = intAttr(sldSz, "cy", 0);
          if (cx > 0 && cy > 0) {
            slideWidthEmu = cx;
            slideHeightEmu = cy;
          }
        }
        const sldIdLst = firstDescendant(presDoc, "sldIdLst");
        for (const sldId of directChildren(sldIdLst, "sldId")) {
          const rId = attrRel(sldId, "id");
          if (!rId) continue;
          const rel = presRels.get(rId);
          if (rel && !rel.external && findZipEntry(zip, rel.resolvedPath)) {
            orderedSlidePaths.push(rel.resolvedPath);
          }
        }
      }
    }

    // Fallback to natural-sorted ppt/slides/slide*.xml if sldIdLst is absent
    if (orderedSlidePaths.length === 0) {
      const fallbackSlides = Object.keys(zip.files)
        .filter((k) => /^ppt\/slides\/slide\d+\.xml$/i.test(k.replace(/\\/g, "/").replace(/^\/+/, "")))
        .sort((a, b) => {
          const na = Number.parseInt(a.match(/slide(\d+)\.xml/i)?.[1] ?? "0", 10);
          const nb = Number.parseInt(b.match(/slide(\d+)\.xml/i)?.[1] ?? "0", 10);
          return na - nb;
        });
      orderedSlidePaths.push(...fallbackSlides);
    }

    if (orderedSlidePaths.length === 0) {
      throw new Error("No slides found in PPTX archive");
    }

    const totalSlideCount = orderedSlidePaths.length;
    const truncatedSlides = totalSlideCount > MAX_PARSED_SLIDES;
    const slicePaths = orderedSlidePaths.slice(0, MAX_PARSED_SLIDES);

    const slideWidthPx = Math.max(200, Math.min(4096, slideWidthEmu / EMU_PER_PX));
    const slideHeightPx = Math.max(200, Math.min(4096, slideHeightEmu / EMU_PER_PX));
    const layoutCache = new Map<string, LayoutInfo>();
    const slides: PptxSlide[] = [];

    for (let idx = 0; idx < slicePaths.length; idx++) {
      if (signal?.aborted) {
        cleanupOnAbort();
        throw new DOMException("Aborted", "AbortError");
      }

      const slidePath = slicePaths[idx];
      const slideFile = findZipEntry(zip, slidePath);
      const slideXml = await readZipTextSafe(slideFile, budget);
      if (!slideXml) continue;

      const slideDoc = parseXml(slideXml);
      if (!slideDoc) continue;

      const rels = await readRels(zip, slidePath, budget);

      // Resolve slideLayout (for inherited background & placeholder geometry)
      let layout: LayoutInfo | null = null;
      let notesPath: string | null = null;
      for (const rel of rels.values()) {
        if (rel.external) continue;
        const lowerType = rel.type.toLowerCase();
        if (lowerType.includes("slidelayout")) {
          layout = await parseLayoutPart(zip, rel.resolvedPath, theme.colors, layoutCache, budget);
        } else if (lowerType.includes("notesslide")) {
          notesPath = rel.resolvedPath;
        }
      }

      // Apply slideMaster / slideLayout / slide clrMap overrides
      const slideColorMapOverride = extractColorMapFromDoc(slideDoc);
      const mergedColorMap =
        layout?.colorMap || slideColorMapOverride
          ? { ...(layout?.colorMap ?? {}), ...(slideColorMapOverride ?? {}) }
          : undefined;
      const slideThemeColors = applyColorMap(theme.colors, mergedColorMap);

      // Slide background (slide -> layout -> master -> theme bg1 -> white)
      const slideBg = extractBackground(slideDoc, rels, slideThemeColors);
      const backgroundColor =
        slideBg.color ??
        layout?.backgroundColor ??
        `#${slideThemeColors.bg1 ?? "FFFFFF"}`;
      const backgroundGradient = slideBg.gradient ?? layout?.backgroundGradient;
      const bgImagePath = slideBg.imagePath ?? layout?.backgroundImagePath;
      const backgroundImageUrl = bgImagePath
        ? (await resolveMediaUrl(zip, bgImagePath, mediaUrlCache, objectUrls, budget, signal)) ?? undefined
        : undefined;

      const bgSample = backgroundGradient ?? backgroundColor;
      const defaultTextColor = isDarkCssColor(bgSample)
        ? `#${slideThemeColors.lt1 ?? "FFFFFF"}`
        : `#${slideThemeColors.tx1 ?? slideThemeColors.dk1 ?? "18181B"}`;

      const spTree = firstDescendant(slideDoc, "spTree");
      const elements = spTree
        ? await parseTreeNodes(spTree, IDENTITY_TRANSFORM, {
            zip,
            rels,
            layout,
            themeColors: slideThemeColors,
            defaultTextColor,
            majorFont: theme.majorFont,
            minorFont: theme.minorFont,
            majorEaFont: theme.majorEaFont,
            minorEaFont: theme.minorEaFont,
            mediaUrlCache,
            objectUrls,
            budget,
            signal,
            idCounter: { n: 1 },
            elementBudget: { count: 0 },
          })
        : [];

      // Optional speaker notes
      let notesText: string | undefined;
      if (notesPath) {
        const notesFile = findZipEntry(zip, notesPath);
        const notesXml = await readZipTextSafe(notesFile, budget);
        if (notesXml) {
          const notesDoc = parseXml(notesXml);
          if (notesDoc) {
            const chunks: string[] = [];
            for (const sp of descendantsByLocalName(notesDoc, "sp")) {
              const ph = extractPlaceholderMeta(sp);
              if (ph.type === "sldNum" || ph.type === "sldImg") continue;
              const tx = firstDirectChild(sp, "txBody");
              if (!tx) continue;
              for (const p of directChildren(tx, "p")) {
                const line = descendantsByLocalName(p, "t")
                  .map((tEl) => tEl.textContent ?? "")
                  .join("")
                  .trim();
                if (line) chunks.push(line);
              }
            }
            if (chunks.length > 0) {
              notesText = chunks.join("\n");
            }
          }
        }
      }

      slides.push({
        index: idx + 1,
        backgroundColor,
        backgroundGradient,
        backgroundImageUrl,
        elements,
        notesText,
      });

      // Emit Slide 1 immediately (and progressive batches for huge decks) so first visual render is < 250 ms!
      if (onProgress && (slides.length === 1 || slides.length === 8 || slides.length % 20 === 0)) {
        onProgress({
          slideWidthPx,
          slideHeightPx,
          aspectRatio: slideWidthPx / slideHeightPx,
          totalSlideCount,
          truncatedSlides,
          slides: slides.slice(),
          objectUrls,
        });
      }
    }

    if (signal?.aborted) {
      cleanupOnAbort();
      throw new DOMException("Aborted", "AbortError");
    }

    return {
      slideWidthPx,
      slideHeightPx,
      aspectRatio: slideWidthPx / slideHeightPx,
      totalSlideCount,
      truncatedSlides,
      slides,
      objectUrls,
    };
  } catch (err) {
    cleanupOnAbort();
    throw err;
  }
}
