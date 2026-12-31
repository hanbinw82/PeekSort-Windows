import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { OBJLoader } from "three/examples/jsm/loaders/OBJLoader.js";
import { STLLoader } from "three/examples/jsm/loaders/STLLoader.js";
import { GLTFLoader } from "three/examples/jsm/loaders/GLTFLoader.js";
import { ColladaLoader } from "three/examples/jsm/loaders/ColladaLoader.js";
import { PLYLoader } from "three/examples/jsm/loaders/PLYLoader.js";
import { RoomEnvironment } from "three/examples/jsm/environments/RoomEnvironment.js";
import {
  AlertTriangle,
  Box,
  ExternalLink,
  Grid3x3,
  Layers,
  Loader2,
  RefreshCw,
  RotateCcw,
  RotateCw,
} from "lucide-react";
import type { AppLanguage } from "../../types/peeksort";
import { isTauriRuntime, tauriApi, toAssetUrl } from "../../services/tauriBridge";
import { useWorkbenchStore } from "../../store/workbenchStore";
import { t, tf } from "../../i18n";
import { extFromPath } from "./previewHelpers";

export interface Model3DStageProps {
  path: string;
  format: string;
  vertexCount?: number | null;
  faceCount?: number | null;
  compact?: boolean;
}

const MAX_EXTERNAL_TEXTURE_BYTES = 16 * 1024 * 1024;

export const SUPPORTED_3D_EXTENSIONS = new Set([
  "obj",
  "stl",
  "glb",
  "gltf",
  "dae",
  "ply",
]);

const LOCAL_IMAGE_EXT_MIME: Record<string, string> = {
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  webp: "image/webp",
  gif: "image/gif",
  bmp: "image/bmp",
  avif: "image/avif",
  ktx2: "image/ktx2",
};

type StageStatus =
  | { kind: "loading" }
  | { kind: "ready" }
  | { kind: "unsupported" }
  | { kind: "webgl_unavailable" }
  | { kind: "error"; detail?: string };

interface LiveMeshStats {
  vertices: number;
  faces: number;
  meshes: number;
}

interface CameraPreset {
  position: THREE.Vector3;
  target: THREE.Vector3;
}

interface SceneHandles {
  scene: THREE.Scene;
  camera: THREE.PerspectiveCamera;
  controls: OrbitControls;
  renderer: THREE.WebGLRenderer;
  modelRoot: THREE.Object3D;
  grid: THREE.GridHelper | null;
  hemiLight: THREE.HemisphereLight;
  keyLight: THREE.DirectionalLight;
  fillLight: THREE.DirectionalLight;
  rimLight: THREE.DirectionalLight;
  studioMaterials: THREE.MeshStandardMaterial[];
  originalWireframe: WeakMap<THREE.Material, boolean>;
  defaultCamera: CameraPreset;
  requestRender: () => void;
}

function isDocumentDark(): boolean {
  if (typeof document === "undefined") return false;
  return document.documentElement.classList.contains("dark");
}

function resolveRelativeLocalPath(baseFilePath: string, rawUri: string): string | null {
  if (!baseFilePath || !rawUri) return null;
  if (/^(https?:|ftp:|ws:|wss:|data:|blob:|\/\/)/i.test(rawUri)) return null;

  let clean = rawUri.split(/[?#]/)[0];
  try {
    clean = decodeURIComponent(clean);
  } catch {
    // keep raw segment if malformed percent-encoding
  }
  clean = clean.replace(/\\/g, "/").trim();
  if (!clean || clean.startsWith("/") || /^[A-Za-z]:/.test(clean)) return null;

  const useBackslash = baseFilePath.includes("\\");
  const normalizedBase = baseFilePath.replace(/\\/g, "/");
  const lastSlash = normalizedBase.lastIndexOf("/");
  if (lastSlash < 0) return null;
  const dirParts = normalizedBase.slice(0, lastSlash).split("/");
  const relParts = clean.split("/");

  for (const seg of relParts) {
    if (!seg || seg === ".") continue;
    if (seg === "..") {
      if (dirParts.length > 1) dirParts.pop();
    } else {
      dirParts.push(seg);
    }
  }
  return dirParts.join(useBackslash ? "\\" : "/");
}

function decodeDataUriBytes(dataUri: string): Uint8Array | null {
  try {
    const commaIdx = dataUri.indexOf(",");
    if (commaIdx < 0) return null;
    const header = dataUri.slice(0, commaIdx);
    const body = dataUri.slice(commaIdx + 1);
    if (/;base64/i.test(header)) {
      const cleaned = body.replace(/\s+/g, "");
      const binary = atob(cleaned);
      const out = new Uint8Array(binary.length);
      for (let i = 0; i < binary.length; i++) {
        out[i] = binary.charCodeAt(i);
      }
      return out;
    }
    const decoded = decodeURIComponent(body);
    return new TextEncoder().encode(decoded);
  } catch {
    return null;
  }
}

function packGltfToGlb(gltfJson: Record<string, unknown>, binChunk: Uint8Array): ArrayBuffer {
  const jsonBytesRaw = new TextEncoder().encode(JSON.stringify(gltfJson));
  const jsonPad = (4 - (jsonBytesRaw.byteLength % 4)) % 4;
  const jsonChunkLen = jsonBytesRaw.byteLength + jsonPad;

  const binPad = (4 - (binChunk.byteLength % 4)) % 4;
  const binChunkLen = binChunk.byteLength + binPad;

  const totalLength = 12 + 8 + jsonChunkLen + (binChunk.byteLength > 0 ? 8 + binChunkLen : 0);
  const out = new ArrayBuffer(totalLength);
  const view = new DataView(out);
  const u8 = new Uint8Array(out);

  // 12-byte GLB header
  view.setUint32(0, 0x46546c67, true); // "glTF"
  view.setUint32(4, 2, true); // version 2
  view.setUint32(8, totalLength, true);

  // JSON chunk
  let offset = 12;
  view.setUint32(offset, jsonChunkLen, true);
  view.setUint32(offset + 4, 0x4e4f534a, true); // "JSON"
  offset += 8;
  u8.set(jsonBytesRaw, offset);
  for (let i = 0; i < jsonPad; i++) {
    u8[offset + jsonBytesRaw.byteLength + i] = 0x20;
  }
  offset += jsonChunkLen;

  // BIN chunk
  if (binChunk.byteLength > 0) {
    view.setUint32(offset, binChunkLen, true);
    view.setUint32(offset + 4, 0x004e4942, true); // "BIN\0"
    offset += 8;
    u8.set(binChunk, offset);
  }

  return out;
}

function createOfflineLoadingManager(baseFilePath: string): THREE.LoadingManager {
  const manager = new THREE.LoadingManager();
  manager.setURLModifier((url) => {
    if (!url) return "";
    // Allow already-resolved in-memory blobs/data URIs
    if (/^(data:|blob:)/i.test(url)) return url;
    // Strictly block any remote network URL (100% offline guarantee)
    if (/^(https?:|ftp:|ws:|wss:|\/\/)/i.test(url)) return "";
    // Allow local relative image textures for formats like .dae via Tauri asset protocol (img-src allows asset:)
    if (isTauriRuntime()) {
      const cleanExt = url.split(/[?#]/)[0].split(".").pop()?.toLowerCase() ?? "";
      if (cleanExt in LOCAL_IMAGE_EXT_MIME) {
        const resolved = resolveRelativeLocalPath(baseFilePath, url);
        if (resolved) return toAssetUrl(resolved);
      }
    }
    return "";
  });
  return manager;
}

function createStudioMaterial(isDark: boolean, hasVertexColors: boolean): THREE.MeshStandardMaterial {
  return new THREE.MeshStandardMaterial({
    color: hasVertexColors ? 0xffffff : isDark ? 0xa8b3c2 : 0x9aa6b8,
    roughness: isDark ? 0.42 : 0.46,
    metalness: isDark ? 0.16 : 0.12,
    vertexColors: hasVertexColors,
    side: THREE.DoubleSide,
  });
}

function createThemedGrid(isDark: boolean): THREE.GridHelper {
  const centerColor = isDark ? 0x52525b : 0xa1a1aa;
  const gridColor = isDark ? 0x27272e : 0xd4d4d8;
  const grid = new THREE.GridHelper(6.4, 16, centerColor, gridColor);
  const mats = Array.isArray(grid.material) ? grid.material : [grid.material];
  for (const m of mats) {
    m.transparent = true;
    m.opacity = isDark ? 0.72 : 0.62;
    m.depthWrite = false;
  }
  return grid;
}

function applyThemeToScene(handles: SceneHandles, isDark: boolean, showGrid: boolean): void {
  // Update studio lighting intensities (Restrained Graphite & Cobalt — zero purple)
  handles.hemiLight.color.setHex(isDark ? 0xe4e4e7 : 0xffffff);
  handles.hemiLight.groundColor.setHex(isDark ? 0x18181b : 0xd4d4d8);
  handles.hemiLight.intensity = isDark ? 0.95 : 1.15;
  handles.keyLight.intensity = isDark ? 1.55 : 1.4;
  handles.fillLight.color.setHex(isDark ? 0xbfdbfe : 0xdbeafe);
  handles.fillLight.intensity = isDark ? 0.72 : 0.6;
  handles.rimLight.intensity = isDark ? 0.6 : 0.42;

  if ("environmentIntensity" in handles.scene) {
    (handles.scene as THREE.Scene & { environmentIntensity: number }).environmentIntensity = isDark
      ? 0.65
      : 0.78;
  }

  for (const mat of handles.studioMaterials) {
    if (!mat.vertexColors) {
      mat.color.setHex(isDark ? 0xa8b3c2 : 0x9aa6b8);
      mat.roughness = isDark ? 0.42 : 0.46;
      mat.metalness = isDark ? 0.16 : 0.12;
      mat.needsUpdate = true;
    }
  }

  // Replace GridHelper cleanly for theme color adaptation
  if (handles.grid) {
    handles.scene.remove(handles.grid);
    handles.grid.geometry.dispose();
    const mats = Array.isArray(handles.grid.material)
      ? handles.grid.material
      : [handles.grid.material];
    for (const m of mats) m.dispose();
  }
  const nextGrid = createThemedGrid(isDark);
  nextGrid.visible = showGrid;
  handles.scene.add(nextGrid);
  handles.grid = nextGrid;
}

function disposeMaterial(mat: THREE.Material): void {
  for (const val of Object.values(mat)) {
    if (val instanceof THREE.Texture) {
      val.dispose();
    }
  }
  mat.dispose();
}

function disposeObject3D(root: THREE.Object3D): void {
  root.traverse((obj) => {
    const mesh = obj as THREE.Mesh & {
      geometry?: THREE.BufferGeometry;
      material?: THREE.Material | THREE.Material[];
      dispose?: () => void;
    };
    if (mesh.geometry && typeof mesh.geometry.dispose === "function") {
      mesh.geometry.dispose();
    }
    if (mesh.material) {
      if (Array.isArray(mesh.material)) {
        for (const m of mesh.material) disposeMaterial(m);
      } else {
        disposeMaterial(mesh.material);
      }
    }
    if (obj instanceof THREE.Light && typeof obj.dispose === "function") {
      obj.dispose();
    }
  });
}

function computeModelStats(root: THREE.Object3D): LiveMeshStats {
  let vertices = 0;
  let faces = 0;
  let meshes = 0;

  root.traverse((obj) => {
    if (obj instanceof THREE.Mesh) {
      meshes += 1;
      const geom = obj.geometry;
      const pos = geom?.attributes?.position;
      if (pos) {
        vertices += pos.count;
        if (geom.index) {
          faces += Math.floor(geom.index.count / 3);
        } else {
          faces += Math.floor(pos.count / 3);
        }
      }
    } else if (obj instanceof THREE.Points) {
      meshes += 1;
      const pos = obj.geometry?.attributes?.position;
      if (pos) {
        vertices += pos.count;
      }
    }
  });

  return { vertices, faces, meshes };
}

function recordAndApplyWireframe(
  root: THREE.Object3D,
  originalMap: WeakMap<THREE.Material, boolean>,
  wireframe: boolean,
  recordOnly = false
): void {
  root.traverse((obj) => {
    if (!(obj instanceof THREE.Mesh)) return;
    const mats = Array.isArray(obj.material) ? obj.material : [obj.material];
    for (const mat of mats) {
      if (!mat || !("wireframe" in mat)) continue;
      const wfMat = mat as THREE.Material & { wireframe: boolean };
      if (!originalMap.has(mat)) {
        originalMap.set(mat, Boolean(wfMat.wireframe));
      }
      if (!recordOnly) {
        wfMat.wireframe = wireframe ? true : (originalMap.get(mat) ?? false);
        wfMat.needsUpdate = true;
      }
    }
  });
}

async function parseGltfOffline(
  bytes: Uint8Array,
  filePath: string,
  manager: THREE.LoadingManager,
  blobUrls: string[],
  isCancelled: () => boolean
): Promise<THREE.Object3D> {
  const text = new TextDecoder("utf-8").decode(bytes);
  const gltfJson = JSON.parse(text) as Record<string, unknown>;

  // Resolve local relative textures to Blob URLs (img-src allows blob:, zero network requests)
  if (Array.isArray(gltfJson.images)) {
    for (const rawImg of gltfJson.images) {
      if (isCancelled()) throw new Error("Cancelled");
      const img = rawImg as Record<string, unknown>;
      if (typeof img.uri !== "string" || !img.uri) continue;
      if (/^(data:|blob:)/i.test(img.uri)) continue;
      if (/^(https?:|ftp:|ws:|wss:|\/\/)/i.test(img.uri)) {
        delete img.uri;
        continue;
      }
      const localImgPath = resolveRelativeLocalPath(filePath, img.uri);
      if (!localImgPath) {
        delete img.uri;
        continue;
      }
      try {
        const rawBuf = await tauriApi.readLocalFileBinary(localImgPath, MAX_EXTERNAL_TEXTURE_BYTES);
        if (isCancelled()) throw new Error("Cancelled");
        if (rawBuf.byteLength > 0) {
          const imgExt = extFromPath(localImgPath);
          const mime = LOCAL_IMAGE_EXT_MIME[imgExt] ?? "application/octet-stream";
          const url = URL.createObjectURL(new Blob([rawBuf], { type: mime }));
          blobUrls.push(url);
          img.uri = url;
        } else {
          delete img.uri;
        }
      } catch {
        delete img.uri;
      }
    }
  }

  // Pack local / data-URI buffers directly into an in-memory GLB so GLTFLoader never calls fetch()
  let glbBuffer: ArrayBuffer | null = null;
  if (Array.isArray(gltfJson.buffers) && gltfJson.buffers.length > 0) {
    const chunks: Uint8Array[] = [];
    const offsets: number[] = [];
    let totalBin = 0;

    for (const rawBuf of gltfJson.buffers) {
      if (isCancelled()) throw new Error("Cancelled");
      const buf = rawBuf as Record<string, unknown>;
      const uri = typeof buf.uri === "string" ? buf.uri : "";
      let chunkBytes: Uint8Array | null = null;

      if (!uri) {
        chunkBytes = new Uint8Array(0);
      } else if (/^data:/i.test(uri)) {
        chunkBytes = decodeDataUriBytes(uri);
        if (!chunkBytes) throw new Error("Invalid embedded glTF buffer URI");
      } else if (/^(https?:|ftp:|ws:|wss:|\/\/)/i.test(uri)) {
        throw new Error("Remote network glTF buffers are disabled in offline mode");
      } else {
        const localBinPath = resolveRelativeLocalPath(filePath, uri);
        if (!localBinPath) throw new Error("Invalid relative glTF buffer path");
        const rawArrBuf = await tauriApi.readLocalFileBinary(localBinPath);
        if (isCancelled()) throw new Error("Cancelled");
        chunkBytes = new Uint8Array(rawArrBuf);
      }

      const alignedOffset = (totalBin + 3) & ~3;
      offsets.push(alignedOffset);
      chunks.push(chunkBytes);
      totalBin = alignedOffset + chunkBytes.byteLength;
    }

    const combinedBin = new Uint8Array(totalBin);
    for (let i = 0; i < chunks.length; i++) {
      combinedBin.set(chunks[i], offsets[i]);
    }

    if (Array.isArray(gltfJson.bufferViews)) {
      for (const rawBv of gltfJson.bufferViews) {
        const bv = rawBv as Record<string, unknown>;
        const bufIdx = typeof bv.buffer === "number" ? bv.buffer : 0;
        const baseOff = typeof bv.byteOffset === "number" ? bv.byteOffset : 0;
        bv.byteOffset = baseOff + (offsets[bufIdx] ?? 0);
        bv.buffer = 0;
      }
    }

    gltfJson.buffers = [{ byteLength: combinedBin.byteLength }];
    glbBuffer = packGltfToGlb(gltfJson, combinedBin);
  }

  const loader = new GLTFLoader(manager);
  const payload = glbBuffer ?? JSON.stringify(gltfJson);
  return new Promise<THREE.Object3D>((resolve, reject) => {
    loader.parse(
      payload,
      "",
      (gltf) => resolve(gltf.scene),
      (err) => reject(err instanceof Error ? err : new Error(String(err)))
    );
  });
}

async function parseModelBytes(
  ext: string,
  bytes: Uint8Array,
  filePath: string,
  isDark: boolean,
  studioMaterials: THREE.MeshStandardMaterial[],
  blobUrls: string[],
  isCancelled: () => boolean
): Promise<THREE.Object3D> {
  const manager = createOfflineLoadingManager(filePath);
  const arrayBuffer = new ArrayBuffer(bytes.byteLength);
  new Uint8Array(arrayBuffer).set(bytes);

  if (ext === "glb") {
    const loader = new GLTFLoader(manager);
    return new Promise<THREE.Object3D>((resolve, reject) => {
      loader.parse(
        arrayBuffer,
        "",
        (gltf) => resolve(gltf.scene),
        (err) => reject(err instanceof Error ? err : new Error(String(err)))
      );
    });
  }

  if (ext === "gltf") {
    return parseGltfOffline(bytes, filePath, manager, blobUrls, isCancelled);
  }

  if (ext === "stl") {
    const loader = new STLLoader(manager);
    const geometry = loader.parse(arrayBuffer);
    if (geometry.attributes?.position && !geometry.attributes.normal) {
      geometry.computeVertexNormals();
    }
    const hasColors = geometry.hasAttribute("color");
    const mat = createStudioMaterial(isDark, hasColors);
    studioMaterials.push(mat);
    return new THREE.Mesh(geometry, mat);
  }

  if (ext === "ply") {
    const loader = new PLYLoader(manager);
    const geometry = loader.parse(arrayBuffer);
    const hasColors = geometry.hasAttribute("color");
    // PLYLoader sets an index buffer whenever the PLY contains face elements; otherwise it's a point cloud.
    const hasFaces = Boolean(geometry.index && geometry.index.count >= 3);
    if (hasFaces) {
      if (geometry.attributes?.position && !geometry.attributes.normal) {
        geometry.computeVertexNormals();
      }
      const mat = createStudioMaterial(isDark, hasColors);
      studioMaterials.push(mat);
      return new THREE.Mesh(geometry, mat);
    }
    const pointsMat = new THREE.PointsMaterial({
      size: 0.025,
      sizeAttenuation: true,
      vertexColors: hasColors,
      color: hasColors ? 0xffffff : isDark ? 0x93c5fd : 0x2563eb,
    });
    return new THREE.Points(geometry, pointsMat);
  }

  if (ext === "obj") {
    const text = new TextDecoder("utf-8").decode(bytes);
    const loader = new OBJLoader(manager);
    const group = loader.parse(text);
    let sharedStudioMat: THREE.MeshStandardMaterial | null = null;
    let sharedVertexColorMat: THREE.MeshStandardMaterial | null = null;

    group.traverse((obj) => {
      if (!(obj instanceof THREE.Mesh)) return;
      if (obj.geometry?.attributes?.position && !obj.geometry.attributes.normal) {
        obj.geometry.computeVertexNormals();
      }
      const hasVertexColors = obj.geometry.hasAttribute("color");
      const getStudioMat = () => {
        if (hasVertexColors) {
          if (!sharedVertexColorMat) {
            sharedVertexColorMat = createStudioMaterial(isDark, true);
            studioMaterials.push(sharedVertexColorMat);
          }
          return sharedVertexColorMat;
        }
        if (!sharedStudioMat) {
          sharedStudioMat = createStudioMaterial(isDark, false);
          studioMaterials.push(sharedStudioMat);
        }
        return sharedStudioMat;
      };

      const replaceIfUntextured = (mat: THREE.Material): THREE.Material => {
        // Model3DStage does not load external .mtl files, so any untextured MeshPhongMaterial
        // created by OBJLoader (including named `usemtl` placeholders) is pure-white FrontSide clay.
        if (mat instanceof THREE.MeshPhongMaterial && !mat.map) {
          mat.dispose();
          return getStudioMat();
        }
        return mat;
      };

      const currentMat = obj.material;
      if (Array.isArray(currentMat)) {
        obj.material = currentMat.map(replaceIfUntextured);
      } else if (currentMat) {
        obj.material = replaceIfUntextured(currentMat);
      }
    });
    return group;
  }

  if (ext === "dae") {
    const text = new TextDecoder("utf-8").decode(bytes);
    const loader = new ColladaLoader(manager);
    const collada = loader.parse(text, "");
    if (!collada || !collada.scene) {
      throw new Error("Invalid Collada (.dae) document");
    }
    collada.scene.traverse((obj) => {
      if (
        obj instanceof THREE.Mesh &&
        obj.geometry?.attributes?.position &&
        !obj.geometry.attributes.normal
      ) {
        obj.geometry.computeVertexNormals();
      }
    });
    return collada.scene;
  }

  throw new Error(`Unsupported 3D format: .${ext}`);
}

export const Model3DStage: React.FC<Model3DStageProps> = ({
  path,
  format,
  vertexCount,
  faceCount,
  compact = false,
}) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const appearanceMode = useWorkbenchStore((s) => s.settings.appearanceMode);
  const stageSignal = useWorkbenchStore((s) => s.stageSignal);
  const openActiveInDefaultApp = useWorkbenchStore((s) => s.openActiveInDefaultApp);

  const viewportRef = useRef<HTMLDivElement | null>(null);
  const handlesRef = useRef<SceneHandles | null>(null);

  const [status, setStatus] = useState<StageStatus>({ kind: "loading" });
  const [liveStats, setLiveStats] = useState<LiveMeshStats | null>(null);
  const [shellThumb, setShellThumb] = useState<string | null>(null);
  const [wireframe, setWireframe] = useState(false);
  const [showGrid, setShowGrid] = useState(true);
  const [autoRotate, setAutoRotate] = useState(false);
  const [reloadNonce, setReloadNonce] = useState(0);
  const [isDark, setIsDark] = useState<boolean>(() => isDocumentDark());

  // Keep latest toggle values readable inside the async setup effect without re-loading the model
  const wireframeRef = useRef(wireframe);
  const showGridRef = useRef(showGrid);
  const autoRotateRef = useRef(autoRotate);
  const isDarkRef = useRef(isDark);
  wireframeRef.current = wireframe;
  showGridRef.current = showGrid;
  autoRotateRef.current = autoRotate;
  isDarkRef.current = isDark;

  const normalizedExt = useMemo(() => {
    const fromPath = extFromPath(path);
    if (fromPath) return fromPath;
    return format.trim().toLowerCase().replace(/^\./, "");
  }, [path, format]);

  const displayFormat = useMemo(
    () => (format || normalizedExt || "3D").toUpperCase(),
    [format, normalizedExt]
  );

  // Sync dark/light theme changes dynamically without recreating WebGL context
  useEffect(() => {
    setIsDark(isDocumentDark());
    if (typeof MutationObserver === "undefined") return;
    const observer = new MutationObserver(() => {
      setIsDark(isDocumentDark());
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class"],
    });
    return () => observer.disconnect();
  }, [appearanceMode]);

  useEffect(() => {
    if (handlesRef.current) {
      applyThemeToScene(handlesRef.current, isDark, showGridRef.current);
      handlesRef.current.requestRender();
    }
  }, [isDark]);

  // Apply interactive toggles directly to active Three.js scene
  useEffect(() => {
    const h = handlesRef.current;
    if (!h) return;
    recordAndApplyWireframe(h.modelRoot, h.originalWireframe, wireframe, false);
    h.requestRender();
  }, [wireframe]);

  useEffect(() => {
    const h = handlesRef.current;
    if (!h || !h.grid) return;
    h.grid.visible = showGrid;
    h.requestRender();
  }, [showGrid]);

  useEffect(() => {
    const h = handlesRef.current;
    if (!h) return;
    h.controls.autoRotate = autoRotate;
    h.requestRender();
  }, [autoRotate]);

  const resetCamera = useCallback(() => {
    const h = handlesRef.current;
    if (!h) return;
    h.camera.position.copy(h.defaultCamera.position);
    h.controls.target.copy(h.defaultCamera.target);
    h.controls.update();
    h.requestRender();
  }, []);

  const zoomCameraBy = useCallback((factor: number) => {
    const h = handlesRef.current;
    if (!h) return;
    const offset = h.camera.position.clone().sub(h.controls.target);
    const nextLen = THREE.MathUtils.clamp(
      offset.length() * factor,
      h.controls.minDistance,
      h.controls.maxDistance
    );
    offset.setLength(nextLen);
    h.camera.position.copy(h.controls.target).add(offset);
    h.controls.update();
    h.requestRender();
  }, []);

  const lastHandledSignalSeqRef = useRef<number>(stageSignal.seq);

  // Respond to PeekSort global stage signals (0 = reset camera, +/- = zoom, Space = toggle auto-rotate)
  useEffect(() => {
    if (
      stageSignal.seq === 0 ||
      stageSignal.seq === lastHandledSignalSeqRef.current ||
      compact
    ) {
      return;
    }
    lastHandledSignalSeqRef.current = stageSignal.seq;
    if (status.kind !== "ready") return;
    if (stageSignal.kind === "resetZoom") {
      resetCamera();
    } else if (stageSignal.kind === "zoomIn") {
      zoomCameraBy(0.82);
    } else if (stageSignal.kind === "zoomOut") {
      zoomCameraBy(1.22);
    } else if (stageSignal.kind === "primary") {
      setAutoRotate((v) => !v);
    }
  }, [stageSignal, compact, status.kind, resetCamera, zoomCameraBy]);

  // Main lifecycle: load bytes -> parse -> build WebGL scene -> strict disposal on unmount/path change
  useEffect(() => {
    lastHandledSignalSeqRef.current = useWorkbenchStore.getState().stageSignal.seq;
    setWireframe(false);
    setAutoRotate(false);
    setLiveStats(null);

    if (!path || !SUPPORTED_3D_EXTENSIONS.has(normalizedExt)) {
      setStatus({ kind: "unsupported" });
      return;
    }

    let cancelled = false;
    const blobUrls: string[] = [];
    let debounceTimer: number | null = null;
    let rafId = 0;
    let resizeObserver: ResizeObserver | null = null;
    let renderer: THREE.WebGLRenderer | null = null;
    let controls: OrbitControls | null = null;
    let scene: THREE.Scene | null = null;
    let envRenderTarget: THREE.WebGLRenderTarget | null = null;
    let onContextLost: ((e: Event) => void) | null = null;
    let onVisibilityChange: (() => void) | null = null;
    let onControlsStart: (() => void) | null = null;
    let onControlsChange: (() => void) | null = null;
    let onControlsEnd: (() => void) | null = null;

    setStatus({ kind: "loading" });

    const cleanup = () => {
      cancelled = true;
      handlesRef.current = null;
      if (debounceTimer !== null) {
        window.clearTimeout(debounceTimer);
        debounceTimer = null;
      }
      if (rafId) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      if (resizeObserver) {
        resizeObserver.disconnect();
        resizeObserver = null;
      }
      if (onVisibilityChange) {
        document.removeEventListener("visibilitychange", onVisibilityChange);
        onVisibilityChange = null;
      }
      if (renderer && onContextLost) {
        renderer.domElement.removeEventListener("webglcontextlost", onContextLost);
        onContextLost = null;
      }
      if (controls) {
        if (onControlsStart) controls.removeEventListener("start", onControlsStart);
        if (onControlsChange) controls.removeEventListener("change", onControlsChange);
        if (onControlsEnd) controls.removeEventListener("end", onControlsEnd);
        onControlsStart = null;
        onControlsChange = null;
        onControlsEnd = null;
        controls.dispose();
        controls = null;
      }
      if (scene) {
        disposeObject3D(scene);
        scene.environment = null;
        scene.clear();
        scene = null;
      }
      if (envRenderTarget) {
        envRenderTarget.dispose();
        envRenderTarget = null;
      }
      if (renderer) {
        renderer.renderLists?.dispose();
        renderer.dispose();
        try {
          renderer.forceContextLoss();
        } catch {
          // ignore if context was already lost
        }
        renderer.domElement.width = 0;
        renderer.domElement.height = 0;
        if (renderer.domElement.parentNode) {
          renderer.domElement.parentNode.removeChild(renderer.domElement);
        }
        renderer = null;
      }
      for (const url of blobUrls) {
        try {
          URL.revokeObjectURL(url);
        } catch {
          // ignore
        }
      }
      blobUrls.length = 0;
    };

    const run = async () => {
      try {
        // Raw-binary IPC with Rust-side strided STL decimation & bounded OBJ streaming for > 32 MB models (zero size limit!)
        const rawBuf = await tauriApi.prepare3dPreviewBytes(path);
        if (cancelled) return;

        if (rawBuf.byteLength === 0) {
          setStatus({ kind: "error", detail: "Empty file" });
          return;
        }

        const bytes = new Uint8Array(rawBuf);
        const studioMaterials: THREE.MeshStandardMaterial[] = [];
        const loadedRoot = await parseModelBytes(
          normalizedExt,
          bytes,
          path,
          isDarkRef.current,
          studioMaterials,
          blobUrls,
          () => cancelled
        );

        if (cancelled) {
          disposeObject3D(loadedRoot);
          for (const url of blobUrls) URL.revokeObjectURL(url);
          blobUrls.length = 0;
          return;
        }

        const stats = computeModelStats(loadedRoot);
        loadedRoot.updateMatrixWorld(true);
        const rawBox = new THREE.Box3().setFromObject(loadedRoot);
        const rawCenterCheck = rawBox.getCenter(new THREE.Vector3());
        const rawSizeCheck = rawBox.getSize(new THREE.Vector3());
        if (
          stats.vertices === 0 ||
          rawBox.isEmpty() ||
          !Number.isFinite(rawCenterCheck.x) ||
          !Number.isFinite(rawCenterCheck.y) ||
          !Number.isFinite(rawCenterCheck.z) ||
          !Number.isFinite(rawSizeCheck.x) ||
          !Number.isFinite(rawSizeCheck.y) ||
          !Number.isFinite(rawSizeCheck.z)
        ) {
          disposeObject3D(loadedRoot);
          setStatus({ kind: "error", detail: "No valid renderable geometry found" });
          return;
        }

        // Ensure React has committed the viewport container when transitioning from a fallback card
        if (!viewportRef.current) {
          await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
        }
        const host = viewportRef.current;
        if (!host || cancelled) {
          disposeObject3D(loadedRoot);
          return;
        }

        // Create WebGLRenderer ONLY after bytes & geometry are validated (prevents context churn on rapid J/K flipping)
        try {
          renderer = new THREE.WebGLRenderer({
            antialias: true,
            alpha: true,
            powerPreference: "high-performance",
          });
        } catch {
          disposeObject3D(loadedRoot);
          setStatus({ kind: "webgl_unavailable" });
          return;
        }

        if (cancelled) {
          disposeObject3D(loadedRoot);
          renderer.dispose();
          try {
            renderer.forceContextLoss();
          } catch {
            // ignore
          }
          renderer = null;
          return;
        }

        const initW = Math.max(1, host.clientWidth);
        const initH = Math.max(1, host.clientHeight);
        renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
        renderer.setSize(initW, initH, false);
        renderer.toneMapping = THREE.ACESFilmicToneMapping;
        renderer.toneMappingExposure = 1.04;
        renderer.outputColorSpace = THREE.SRGBColorSpace;
        renderer.domElement.style.width = "100%";
        renderer.domElement.style.height = "100%";
        renderer.domElement.style.display = "block";
        renderer.domElement.style.outline = "none";

        onContextLost = (e: Event) => {
          e.preventDefault();
          if (!cancelled) {
            setStatus({ kind: "webgl_unavailable" });
          }
        };
        renderer.domElement.addEventListener("webglcontextlost", onContextLost, false);

        host.innerHTML = "";
        host.appendChild(renderer.domElement);

        scene = new THREE.Scene();

        // Procedural offline studio environment (ensures metallic PBR GLB/GLTF models never render black)
        let pmrem: THREE.PMREMGenerator | null = null;
        let roomEnv: RoomEnvironment | null = null;
        try {
          pmrem = new THREE.PMREMGenerator(renderer);
          roomEnv = new RoomEnvironment();
          envRenderTarget = pmrem.fromScene(roomEnv, 0.04);
          scene.environment = envRenderTarget.texture;
        } catch {
          // Graceful fallback to direct studio lights if PMREM unavailable
        } finally {
          roomEnv?.dispose();
          pmrem?.dispose();
        }

        // Normalize model scale into studio stage (~2.4 units max extent) & rest bottom on y = 0
        const modelPivot = new THREE.Group();
        const boxCenter = rawBox.getCenter(new THREE.Vector3());
        const boxSize = rawBox.getSize(new THREE.Vector3());
        const maxDim = Math.max(boxSize.x, boxSize.y, boxSize.z, 1e-4);
        const normScale = 2.4 / maxDim;

        loadedRoot.scale.multiplyScalar(normScale);
        loadedRoot.position.set(
          -boxCenter.x * normScale,
          -rawBox.min.y * normScale,
          -boxCenter.z * normScale
        );
        modelPivot.add(loadedRoot);
        scene.add(modelPivot);

        modelPivot.updateMatrixWorld(true);
        const fittedBox = new THREE.Box3().setFromObject(modelPivot);
        const fittedSphere = fittedBox.getBoundingSphere(new THREE.Sphere());
        const radius = Math.max(fittedSphere.radius, 0.25);

        const camera = new THREE.PerspectiveCamera(42, initW / initH, 0.01, 500);
        const fovRad = THREE.MathUtils.degToRad(camera.fov);
        const fitDist = (radius / Math.sin(fovRad / 2)) * 1.32;

        // Classic 3/4 studio camera angle
        const azimuth = THREE.MathUtils.degToRad(36);
        const elevation = THREE.MathUtils.degToRad(22);
        const defaultTarget = fittedSphere.center.clone();
        const defaultPos = new THREE.Vector3(
          defaultTarget.x + fitDist * Math.cos(elevation) * Math.sin(azimuth),
          defaultTarget.y + fitDist * Math.sin(elevation),
          defaultTarget.z + fitDist * Math.cos(elevation) * Math.cos(azimuth)
        );

        camera.near = Math.max(0.01, fitDist * 0.01);
        camera.far = Math.max(200, fitDist * 30);
        camera.position.copy(defaultPos);
        camera.lookAt(defaultTarget);
        camera.updateProjectionMatrix();

        // Focus-safe OrbitControls: never attach keyboard listeners so PeekSort J/K/D/M/Z hotkeys stay untouched
        controls = new OrbitControls(camera, renderer.domElement);
        controls.enableDamping = true;
        controls.dampingFactor = 0.08;
        controls.enablePan = true;
        controls.enableZoom = true;
        controls.enableRotate = true;
        controls.screenSpacePanning = true;
        controls.minDistance = Math.max(0.15, radius * 0.45);
        controls.maxDistance = fitDist * 5.5;
        controls.autoRotate = autoRotateRef.current;
        controls.autoRotateSpeed = 1.4;
        controls.target.copy(defaultTarget);
        controls.update();

        // Clean neutral studio lighting rig (Restrained Graphite & Cobalt — zero purple)
        const hemiLight = new THREE.HemisphereLight(0xffffff, 0xd4d4d8, 1.15);
        hemiLight.position.set(0, 10, 0);
        scene.add(hemiLight);

        const keyLight = new THREE.DirectionalLight(0xffffff, 1.4);
        keyLight.position.set(4.5, 7.5, 5.5);
        scene.add(keyLight);

        const fillLight = new THREE.DirectionalLight(0xdbeafe, 0.6);
        fillLight.position.set(-5.0, 3.5, -3.5);
        scene.add(fillLight);

        const rimLight = new THREE.DirectionalLight(0xf4f4f5, 0.42);
        rimLight.position.set(0, 4.0, -6.5);
        scene.add(rimLight);

        const originalWireframe = new WeakMap<THREE.Material, boolean>();
        recordAndApplyWireframe(modelPivot, originalWireframe, wireframeRef.current, !wireframeRef.current);

        // On-demand render scheduler: 0% idle GPU usage when static; 60fps only while interacting, damping, or auto-rotating
        let isPointerInteracting = false;
        let dampingFramesLeft = 0;

        const scheduleRender = () => {
          if (cancelled || rafId !== 0 || !renderer || !scene || !controls) return;
          rafId = requestAnimationFrame(renderFrame);
        };

        const renderFrame = () => {
          rafId = 0;
          if (cancelled || !renderer || !scene || !controls) return;
          if (document.hidden) return;

          const moved = controls.update();
          renderer.render(scene, camera);

          if (autoRotateRef.current || isPointerInteracting) {
            rafId = requestAnimationFrame(renderFrame);
          } else if (moved) {
            dampingFramesLeft = Math.max(dampingFramesLeft - 1, 0);
            if (dampingFramesLeft > 0) {
              rafId = requestAnimationFrame(renderFrame);
            }
          }
        };

        const requestRender = () => {
          if (cancelled) return;
          dampingFramesLeft = Math.max(dampingFramesLeft, 24);
          scheduleRender();
        };

        onControlsStart = () => {
          isPointerInteracting = true;
          dampingFramesLeft = 45;
          scheduleRender();
        };
        onControlsChange = () => {
          dampingFramesLeft = Math.max(dampingFramesLeft, 36);
          scheduleRender();
        };
        onControlsEnd = () => {
          isPointerInteracting = false;
          dampingFramesLeft = 45;
          scheduleRender();
        };
        controls.addEventListener("start", onControlsStart);
        controls.addEventListener("change", onControlsChange);
        controls.addEventListener("end", onControlsEnd);

        const handles: SceneHandles = {
          scene,
          camera,
          controls,
          renderer,
          modelRoot: modelPivot,
          grid: null,
          hemiLight,
          keyLight,
          fillLight,
          rimLight,
          studioMaterials,
          originalWireframe,
          defaultCamera: {
            position: defaultPos,
            target: defaultTarget,
          },
          requestRender,
        };

        applyThemeToScene(handles, isDarkRef.current, showGridRef.current);
        handlesRef.current = handles;

        // ResizeObserver for crisp layout resizing (sidebar collapse / comparison pane resize)
        resizeObserver = new ResizeObserver((entries) => {
          if (cancelled || !renderer) return;
          for (const entry of entries) {
            const w = Math.max(1, Math.floor(entry.contentRect.width));
            const h = Math.max(1, Math.floor(entry.contentRect.height));
            camera.aspect = w / h;
            camera.updateProjectionMatrix();
            renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
            renderer.setSize(w, h, false);
          }
          requestRender();
        });
        resizeObserver.observe(host);

        onVisibilityChange = () => {
          if (!document.hidden && !cancelled) {
            requestRender();
          }
        };
        document.addEventListener("visibilitychange", onVisibilityChange);

        // Render first frame synchronously before marking ready
        controls.update();
        renderer.render(scene, camera);
        if (autoRotateRef.current) {
          scheduleRender();
        }

        setLiveStats(stats);
        setStatus({ kind: "ready" });
      } catch (err) {
        if (cancelled) return;
        setStatus({
          kind: "error",
          detail: err instanceof Error ? err.message : String(err),
        });
      }
    };

    // Short debounce on rapid J/K switching while keeping first render snappy (< 1s!)
    debounceTimer = window.setTimeout(() => {
      debounceTimer = null;
      if (!cancelled) {
        void run();
      }
    }, compact ? 20 : 35);
    return cleanup;
  }, [path, normalizedExt, reloadNonce, compact]);

  const effectiveVertices = liveStats?.vertices ?? vertexCount ?? null;
  const effectiveFaces = liveStats?.faces ?? faceCount ?? null;
  const effectiveMeshes = liveStats?.meshes ?? null;

  const isFallback =
    status.kind === "unsupported" ||
    status.kind === "webgl_unavailable" ||
    status.kind === "error";

  const fallbackMessage = useMemo(() => {
    if (status.kind === "unsupported") {
      return tf("preview.model3d_unsupported", [displayFormat], lang);
    }
    if (status.kind === "webgl_unavailable") {
      return t("preview.model3d_webgl_error", lang);
    }
    if (status.kind === "error") {
      return tf("preview.model3d_parse_error", [displayFormat], lang);
    }
    return "";
  }, [status, displayFormat, lang]);

  // Fetch Windows Shell thumbnail for non-WebGL 3D formats (e.g. Blender `.blend`, `.usdz`)
  useEffect(() => {
    setShellThumb(null);
    if (!path || status.kind !== "unsupported" || !isTauriRuntime()) return;
    let cancelled = false;
    void tauriApi
      .getShellThumbnail(path, 1024)
      .then((url) => {
        if (!cancelled && url) setShellThumb(url);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [path, status.kind]);

  // Fallback Info Card (unsupported format, WebGL failure, or decode error)
  if (isFallback) {
    const isWarning = status.kind === "webgl_unavailable" || status.kind === "error";
    return (
      <div
        className={`w-full h-full flex items-center justify-center ${
          compact ? "p-4" : "p-8 pb-24"
        }`}
      >
        <div
          className="w-[440px] max-w-full rounded-[18px] p-6 flex flex-col items-center gap-3 text-center"
          style={{
            background: "var(--ck-surface)",
            border: "1px solid var(--ck-outline-variant)",
          }}
        >
          {shellThumb ? (
            <img
              src={shellThumb}
              alt={displayFormat}
              className="max-w-full max-h-[260px] object-contain rounded-[12px] shadow-sm"
              style={{ border: "1px solid var(--ck-outline-variant)" }}
            />
          ) : (
            <div
              className="w-12 h-12 rounded-[14px] flex items-center justify-center"
              style={{
                background: isWarning ? "var(--ck-warning-container)" : "var(--ck-accent-container)",
                color: isWarning ? "var(--ck-on-warning-container)" : "var(--ck-accent)",
              }}
            >
              {isWarning ? <AlertTriangle size={22} /> : <Box size={24} />}
            </div>
          )}

          <h3 className="text-[16px] font-semibold" style={{ color: "var(--ck-on-surface)" }}>
            {tf("preview.model_3d", [displayFormat], lang)}
          </h3>

          {(effectiveVertices !== null || effectiveFaces !== null) &&
            ((effectiveVertices ?? 0) > 0 || (effectiveFaces ?? 0) > 0) && (
              <div
                className="font-mono-ck text-[12px] px-2.5 py-1 rounded-[7px]"
                style={{
                  background: "var(--ck-surface-container)",
                  color: "var(--ck-on-surface-variant)",
                  border: "1px solid var(--ck-outline-variant)",
                }}
              >
                {tf("preview.vertices_faces", [effectiveVertices ?? 0, effectiveFaces ?? 0], lang)}
              </div>
            )}

          <p
            className="text-[13px] leading-relaxed max-w-[360px]"
            style={{ color: "var(--ck-on-surface-muted)" }}
          >
            {fallbackMessage}
          </p>

          {!compact && path && (
            <div className="flex items-center gap-2 mt-1.5 flex-wrap justify-center">
              <button
                type="button"
                onClick={(e) => {
                  e.currentTarget.blur();
                  void openActiveInDefaultApp(path);
                }}
                className="ck-pressable inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-full text-[12px] font-medium cursor-pointer"
                style={{
                  background: "var(--ck-accent-container)",
                  color: "var(--ck-on-accent-container)",
                  border: "1px solid var(--ck-accent-border)",
                }}
              >
                <ExternalLink size={12.5} />
                <span>{t("action.open_default", lang)}</span>
              </button>

              {(status.kind === "webgl_unavailable" || status.kind === "error") && (
                <button
                  type="button"
                  onClick={(e) => {
                    e.currentTarget.blur();
                    setReloadNonce((n) => n + 1);
                  }}
                  className="ck-pressable inline-flex items-center gap-1.5 px-3 py-1.5 rounded-full text-[12px] font-medium cursor-pointer"
                  style={{
                    background: "var(--ck-surface-container)",
                    color: "var(--ck-on-surface-variant)",
                    border: "1px solid var(--ck-outline-variant)",
                  }}
                >
                  <RefreshCw size={12} />
                  <span>{t("preview.retry", lang)}</span>
                </button>
              )}
            </div>
          )}
        </div>
      </div>
    );
  }

  const toggleBtnStyle = (active: boolean): React.CSSProperties => ({
    background: active ? "var(--ck-accent-container)" : "var(--ck-surface-container)",
    color: active ? "var(--ck-on-accent-container)" : "var(--ck-on-surface-variant)",
    border: active ? "1px solid var(--ck-accent-border)" : "1px solid var(--ck-outline-variant)",
  });

  return (
    <div className="w-full h-full flex flex-col overflow-hidden select-none">
      {/* Top Metadata & Controls Bar */}
      <div
        className={`${
          compact ? "px-3 py-1.5" : "px-5 py-2"
        } flex items-center justify-between gap-2 shrink-0 flex-wrap`}
        style={{
          background: "var(--ck-surface)",
          borderBottom: "1px solid var(--ck-outline-variant)",
        }}
      >
        {/* Left: Format badge & live computed mesh statistics */}
        <div className="flex items-center gap-2 min-w-0">
          <span
            className="font-mono-ck text-[11px] font-semibold px-2 py-0.5 rounded-[6px] shrink-0"
            style={{
              background: "var(--ck-accent-container)",
              color: "var(--ck-on-accent-container)",
            }}
          >
            {displayFormat}
          </span>

          {(effectiveVertices !== null || effectiveFaces !== null) && (
            <span
              className="font-mono-ck text-[11px] truncate"
              style={{ color: "var(--ck-on-surface-muted)" }}
            >
              {tf("preview.vertices_faces", [effectiveVertices ?? 0, effectiveFaces ?? 0], lang)}
            </span>
          )}

          {!compact && effectiveMeshes !== null && effectiveMeshes > 1 && (
            <span
              className="font-mono-ck text-[11px] shrink-0"
              style={{ color: "var(--ck-on-surface-muted)" }}
            >
              · {tf("preview.model3d_meshes", [effectiveMeshes], lang)}
            </span>
          )}
        </div>

        {/* Right: Compact viewer toggles */}
        <div className="flex items-center gap-1.5 shrink-0">
          <button
            type="button"
            onClick={(e) => {
              e.currentTarget.blur();
              setWireframe((v) => !v);
            }}
            className="ck-pressable inline-flex items-center gap-1 px-2 py-1 rounded-[7px] text-[11px] font-medium cursor-pointer transition-colors"
            style={toggleBtnStyle(wireframe)}
            title={t("preview.model3d_wireframe", lang)}
          >
            <Layers size={11.5} />
            {!compact && <span>{t("preview.model3d_wireframe", lang)}</span>}
          </button>

          {!compact && (
            <button
              type="button"
              onClick={(e) => {
                e.currentTarget.blur();
                setShowGrid((v) => !v);
              }}
              className="ck-pressable inline-flex items-center gap-1 px-2 py-1 rounded-[7px] text-[11px] font-medium cursor-pointer transition-colors"
              style={toggleBtnStyle(showGrid)}
              title={t("preview.model3d_grid", lang)}
            >
              <Grid3x3 size={11.5} />
              <span>{t("preview.model3d_grid", lang)}</span>
            </button>
          )}

          {!compact && (
            <button
              type="button"
              onClick={(e) => {
                e.currentTarget.blur();
                setAutoRotate((v) => !v);
              }}
              className="ck-pressable inline-flex items-center gap-1 px-2 py-1 rounded-[7px] text-[11px] font-medium cursor-pointer transition-colors"
              style={toggleBtnStyle(autoRotate)}
              title={t("preview.model3d_autorotate", lang)}
            >
              <RotateCw size={11.5} />
              <span>{t("preview.model3d_autorotate", lang)}</span>
            </button>
          )}

          <button
            type="button"
            onClick={(e) => {
              e.currentTarget.blur();
              resetCamera();
            }}
            className="ck-pressable inline-flex items-center gap-1 px-2 py-1 rounded-[7px] text-[11px] font-medium cursor-pointer transition-colors"
            style={{
              background: "var(--ck-surface-container)",
              color: "var(--ck-on-surface-variant)",
              border: "1px solid var(--ck-outline-variant)",
            }}
            title={t("preview.model3d_reset_camera", lang)}
          >
            <RotateCcw size={11.5} />
            {!compact && <span>{t("preview.model3d_reset_camera", lang)}</span>}
          </button>
        </div>
      </div>

      {/* Interactive WebGL Viewport (Opaque calm neutral studio canvas, zero purple, never steals focus) */}
      <div
        className="relative flex-1 min-h-0 w-full overflow-hidden"
        style={{
          background:
            "radial-gradient(circle at 50% 44%, var(--ck-surface-container) 0%, var(--ck-surface) 100%)",
          touchAction: "none",
        }}
        onContextMenu={(e) => e.preventDefault()}
        onDoubleClick={() => resetCamera()}
      >
        <div ref={viewportRef} className="w-full h-full cursor-grab active:cursor-grabbing" />

        {/* Loading overlay */}
        {status.kind === "loading" && (
          <div
            className="absolute inset-0 flex flex-col items-center justify-center gap-2.5 pointer-events-none"
            style={{
              background: "var(--ck-surface-container)",
              opacity: 0.92,
            }}
          >
            <Loader2
              size={22}
              className="animate-spin"
              style={{ color: "var(--ck-accent)" }}
            />
            <span className="text-[12px]" style={{ color: "var(--ck-on-surface-muted)" }}>
              {t("preview.loading", lang)}
            </span>
          </div>
        )}
      </div>
    </div>
  );
};
