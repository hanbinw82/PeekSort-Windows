import fs from "node:fs";
import path from "node:path";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

const host = process.env.TAURI_DEV_HOST;

/**
 * Bundles pdfjs-dist Adobe CMaps and standard 14 fonts into `dist/pdfjs/{cmaps,standard_fonts}`
 * and serves them at `/pdfjs/{cmaps,standard_fonts}/` during dev so non-embedded CJK PDFs
 * (Chinese e-invoices, contracts, Japanese/Korean docs) render 100% offline.
 */
function pdfjsOfflineAssetsPlugin(): Plugin {
  const projectRoot = process.cwd();
  const cmapsSrc = path.resolve(projectRoot, "node_modules/pdfjs-dist/cmaps");
  const fontsSrc = path.resolve(projectRoot, "node_modules/pdfjs-dist/standard_fonts");
  let resolvedOutDir = path.resolve(projectRoot, "dist");

  const mimeForExt = (filename: string): string => {
    const lower = filename.toLowerCase();
    if (lower.endsWith(".ttf")) return "font/ttf";
    if (lower.endsWith(".otf")) return "font/otf";
    if (lower.endsWith(".pfb")) return "application/x-font-type1";
    return "application/octet-stream";
  };

  return {
    name: "peeksort-pdfjs-offline-assets",
    configResolved(config) {
      resolvedOutDir = path.resolve(config.root, config.build.outDir);
    },
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const rawUrl = (req.url ?? "").split("?")[0];
        let baseDir: string | null = null;
        let relFile = "";

        if (rawUrl.startsWith("/pdfjs/cmaps/")) {
          baseDir = cmapsSrc;
          relFile = rawUrl.slice("/pdfjs/cmaps/".length);
        } else if (rawUrl.startsWith("/pdfjs/standard_fonts/")) {
          baseDir = fontsSrc;
          relFile = rawUrl.slice("/pdfjs/standard_fonts/".length);
        }

        if (!baseDir || !relFile) {
          next();
          return;
        }

        const safeName = path.basename(decodeURIComponent(relFile));
        const fullPath = path.join(baseDir, safeName);
        if (!fullPath.startsWith(baseDir) || !fs.existsSync(fullPath) || !fs.statSync(fullPath).isFile()) {
          next();
          return;
        }

        res.setHeader("Content-Type", mimeForExt(safeName));
        res.setHeader("Cache-Control", "public, max-age=86400");
        fs.createReadStream(fullPath).pipe(res);
      });
    },
    closeBundle() {
      if (process.env.VITEST) return;
      const copyDirIfPresent = (src: string, dest: string) => {
        if (!fs.existsSync(src)) return;
        fs.mkdirSync(dest, { recursive: true });
        fs.cpSync(src, dest, { recursive: true, force: true });
      };
      copyDirIfPresent(cmapsSrc, path.join(resolvedOutDir, "pdfjs/cmaps"));
      copyDirIfPresent(fontsSrc, path.join(resolvedOutDir, "pdfjs/standard_fonts"));
    },
  };
}

export default defineConfig({
  plugins: [react(), tailwindcss(), pdfjsOfflineAssetsPlugin()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
  build: {
    target: ["es2022", "chrome105", "safari15"],
    minify: !process.env.TAURI_ENV_DEBUG ? "esbuild" : false,
    sourcemap: !!process.env.TAURI_ENV_DEBUG,
  },
});
