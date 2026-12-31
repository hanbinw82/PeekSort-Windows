import React, { useEffect, useState } from "react";
import { ExternalLink, FolderOpen } from "lucide-react";
import type { AppLanguage, FileItem, PreviewPayload } from "../../types/peeksort";
import { FileFormatIconBadge } from "../../components/DesignPrimitives";
import { useWorkbenchStore } from "../../store/workbenchStore";
import { formatBytes, formatTimestamp, t } from "../../i18n";
import { ImagePreviewStage } from "./ImagePreviewStage";
import { DocumentAndPdfStage } from "./DocumentAndPdfStage";
import { SpreadsheetStage } from "./SpreadsheetStage";
import { AudioPreviewStage, VideoPreviewStage } from "./MediaPreviewStage";
import { ArchivePreviewStage } from "./ArchivePreviewStage";
import { Model3DStage, SUPPORTED_3D_EXTENSIONS } from "./Model3DStage";
import { NativePreviewHost } from "./NativePreviewHost";
import {
  GeometryWireframeStage,
  VirtualHexInspectorPanel,
} from "./HexAndGeometryStages";
import { CompactSegmentedToggle, extFromPath, PreviewStageErrorBoundary } from "./previewHelpers";

export { PreviewStageErrorBoundary };
import {
  CloudPlaceholderStage,
  DesignStage,
  EmailStage,
  EpubStage,
  FontStage,
  HtmlStage,
  InfoCardStage,
  MarkdownStage,
  PlainTextStage,
  StructuredDataStage,
  SubtitleStage,
  SvgStage,
  XMindStage,
} from "./RichAndTextStages";

const DelayedPreviewLoadingPlaceholder: React.FC<{
  item: FileItem;
  lang: AppLanguage;
  compact: boolean;
}> = ({ item, lang, compact }) => {
  const [showSpinnerText, setShowSpinnerText] = useState(false);

  useEffect(() => {
    setShowSpinnerText(false);
    const timer = window.setTimeout(() => setShowSpinnerText(true), 110);
    return () => window.clearTimeout(timer);
  }, [item.path]);

  return (
    <div
      className={`w-full h-full flex flex-col items-center justify-center gap-2.5 ${
        compact ? "p-3" : "pb-16"
      } transition-opacity duration-150`}
      style={{ opacity: showSpinnerText ? 1 : 0 }}
    >
      <FileFormatIconBadge extension={item.extension} category={item.category} size="lg" />
      <span className="text-[12px]" style={{ color: "var(--ck-on-surface-muted)" }}>
        {t("preview.loading", lang)}
      </span>
    </div>
  );
};

const MetadataFallbackWithHexStage: React.FC<{
  item: FileItem;
  shellThumb: string | null | undefined;
  compact: boolean;
  inLightbox: boolean;
  lang: AppLanguage;
  onOpenDefault: () => void;
  onRevealExplorer: () => void;
}> = ({
  item,
  shellThumb,
  compact,
  inLightbox,
  lang,
  onOpenDefault,
  onRevealExplorer,
}) => {
  const [hexMode, setHexMode] = useState(false);

  useEffect(() => {
    setHexMode(false);
  }, [item.path]);

  const fallbackCard = (
    <div
      className={`w-full h-full flex flex-col items-center justify-center gap-3 ${
        compact ? "p-4" : "p-8 pb-24"
      } text-center`}
    >
      {shellThumb ? (
        <img
          src={shellThumb}
          alt={item.name}
          className="max-w-[320px] max-h-[260px] object-contain rounded-[12px] shadow-sm mb-1"
          style={{ border: "1px solid var(--ck-outline-variant)" }}
        />
      ) : (
        <FileFormatIconBadge extension={item.extension} category={item.category} size="lg" />
      )}
      <div className="text-[15px] font-semibold break-all max-w-[480px]" style={{ color: "var(--ck-on-surface)" }}>
        {item.name}
      </div>
      <div className="font-mono-ck text-[12px]" style={{ color: "var(--ck-on-surface-muted)" }}>
        {formatBytes(item.sizeBytes)} · .{item.extension.toUpperCase() || "FILE"} ·{" "}
        {formatTimestamp(item.modifiedAt)}
      </div>
      <div
        className="font-mono-ck text-[11px] max-w-[500px] truncate"
        style={{ color: "var(--ck-on-surface-muted)" }}
        title={item.path}
      >
        {item.path}
      </div>
      {!compact && (
        <div className="flex items-center gap-2 mt-2">
          <button
            type="button"
            onClick={(e) => {
              e.currentTarget.blur();
              onOpenDefault();
            }}
            className="ck-pressable inline-flex items-center gap-1.5 px-3 py-1.5 rounded-full text-[12px] font-medium cursor-pointer"
            style={{
              background: "var(--ck-accent-container)",
              color: "var(--ck-on-accent-container)",
            }}
          >
            <ExternalLink size={12.5} />
            <span>{t("action.open_default", lang)}</span>
          </button>
          <button
            type="button"
            onClick={(e) => {
              e.currentTarget.blur();
              onRevealExplorer();
            }}
            className="ck-pressable inline-flex items-center gap-1.5 px-3 py-1.5 rounded-full text-[12px] font-medium cursor-pointer"
            style={{
              background: "var(--ck-surface)",
              color: "var(--ck-on-surface-variant)",
              border: "1px solid var(--ck-outline-variant)",
            }}
          >
            <FolderOpen size={12.5} />
            <span>{t("action.reveal_finder", lang)}</span>
          </button>
        </div>
      )}
    </div>
  );

  if (compact) {
    return fallbackCard;
  }

  return (
    <div className="w-full h-full flex flex-col overflow-hidden">
      <div
        className="px-5 py-2 flex items-center justify-between gap-2 shrink-0"
        style={{
          background: "var(--ck-surface)",
          borderBottom: "1px solid var(--ck-outline-variant)",
        }}
      >
        <span className="font-mono-ck text-[11px] truncate" style={{ color: "var(--ck-on-surface-muted)" }}>
          .{item.extension.toUpperCase() || "FILE"} · {formatBytes(item.sizeBytes)}
        </span>
        <CompactSegmentedToggle
          value={hexMode}
          onChange={setHexMode}
          options={[
            { value: false, label: t("preview.hex.overview", lang) },
            { value: true, label: t("preview.hex.toggle", lang) },
          ]}
        />
      </div>
      <div className="flex-1 min-h-0 overflow-hidden">
        {hexMode ? (
          <VirtualHexInspectorPanel path={item.path} compact={false} />
        ) : (
          <NativePreviewHost
            path={item.path}
            enabled={!compact}
            compact={compact}
            inLightbox={inLightbox}
            fallback={fallbackCard}
          />
        )}
      </div>
    </div>
  );
};

export const PreviewStageRouter: React.FC<{
  item: FileItem;
  payload?: PreviewPayload;
  loading: boolean;
  compact?: boolean;
  controlledPage?: number;
  inLightbox?: boolean;
}> = ({ item, payload, loading, compact = false, controlledPage, inLightbox = false }) => {
  const lang = useWorkbenchStore((s) => s.settings.languageCode);
  const openActiveInDefaultApp = useWorkbenchStore((s) => s.openActiveInDefaultApp);
  const revealActiveInExplorer = useWorkbenchStore((s) => s.revealActiveInExplorer);

  if (loading || !payload) {
    return <DelayedPreviewLoadingPlaceholder item={item} lang={lang} compact={compact} />;
  }

  const renderStage = (): React.ReactNode => {
    switch (payload.type) {
    case "cloudPlaceholder":
      return (
        <CloudPlaceholderStage
          filename={payload.filename}
          sizeBytes={payload.sizeBytes}
          cloudProvider={payload.cloudProvider}
          compact={compact}
        />
      );
    case "image":
      return (
        <ImagePreviewStage
          path={payload.path}
          pixelWidth={payload.pixelWidth}
          pixelHeight={payload.pixelHeight}
          colorModel={payload.colorModel}
          frameCount={payload.frameCount}
          isAnimated={payload.isAnimated}
          exif={payload.exif}
          embeddedPreviewDataUrl={payload.embeddedPreviewDataUrl}
          shellThumbnailDataUrl={payload.shellThumbnailDataUrl}
          compact={compact}
        />
      );
    case "svg":
      return (
        <SvgStage
          path={payload.path}
          sourceLines={payload.sourceLines}
          truncated={payload.truncated}
          encodingName={payload.encodingName}
          compact={compact}
        />
      );
    case "spreadsheet":
      return <SpreadsheetStage sheets={payload.sheets} compact={compact} />;
    case "document":
      return (
        <DocumentAndPdfStage
          path={payload.path}
          formatLabel={payload.formatLabel}
          isPdf={payload.isPdf}
          pageCount={payload.pageCount}
          snippet={payload.snippet}
          embeddedThumbnailDataUrl={payload.embeddedThumbnailDataUrl}
          shellThumbnailDataUrl={payload.shellThumbnailDataUrl}
          compact={compact}
          controlledPage={controlledPage}
          renderNativePreview={
            !compact && !payload.isPdf
              ? ({ fallback }) => (
                  <NativePreviewHost
                    path={payload.path}
                    enabled={!compact}
                    compact={compact}
                    inLightbox={inLightbox}
                    fallback={fallback}
                  />
                )
              : undefined
          }
        />
      );
    case "richText":
      return (
        <DocumentAndPdfStage
          path={payload.path}
          formatLabel="RTF"
          isPdf={false}
          snippet={payload.plainTextSnippet}
          compact={compact}
          renderNativePreview={
            !compact
              ? ({ fallback }) => (
                  <NativePreviewHost
                    path={payload.path}
                    enabled={!compact}
                    compact={compact}
                    inLightbox={inLightbox}
                    fallback={fallback}
                  />
                )
              : undefined
          }
        />
      );
    case "epub":
      return <EpubStage book={payload.book} compact={compact} />;
    case "xmind":
      return <XMindStage mindMap={payload.mindMap} compact={compact} />;
    case "email":
      return <EmailStage message={payload.message} compact={compact} />;
    case "font":
      return (
        <FontStage
          path={payload.path}
          format={payload.format}
          familyName={payload.familyName}
          styleName={payload.styleName}
          postScriptName={payload.postScriptName}
          glyphCount={payload.glyphCount}
          compact={compact}
        />
      );
    case "model3D": {
      const modelExt = extFromPath(payload.path) || payload.format.trim().toLowerCase().replace(/^\./, "");
      const modelView = (
        <Model3DStage
          path={payload.path}
          format={payload.format}
          vertexCount={payload.vertexCount}
          faceCount={payload.faceCount}
          compact={compact}
        />
      );
      return !compact && !SUPPORTED_3D_EXTENSIONS.has(modelExt) ? (
        <NativePreviewHost
          path={payload.path}
          enabled={!compact}
          compact={compact}
          inLightbox={inLightbox}
          fallback={modelView}
        />
      ) : (
        modelView
      );
    }
    case "geometryWireframe":
      return (
        <GeometryWireframeStage
          format={payload.format}
          fileSizeBytes={payload.fileSizeBytes}
          vertexCount={payload.vertexCount}
          faceCount={payload.faceCount}
          entityCount={payload.entityCount}
          layerCount={payload.layerCount}
          boundingBox={payload.boundingBox}
          isEstimated={payload.isEstimated}
          units={payload.units}
          fields={payload.fields}
          previewSegments2D={payload.previewSegments2D}
          compact={compact}
        />
      );
    case "structuredData":
      return (
        <StructuredDataStage
          path={payload.path}
          result={payload.result}
          compact={compact}
        />
      );
    case "subtitle":
      return (
        <SubtitleStage
          path={payload.path}
          cues={payload.cues}
          sourceLines={payload.sourceLines}
          truncated={payload.truncated}
          encodingName={payload.encodingName}
          compact={compact}
        />
      );
    case "infoCard":
      return (
        <InfoCardStage
          path={payload.path}
          card={payload.card}
          sourceLines={payload.sourceLines}
          truncated={payload.truncated}
          encodingName={payload.encodingName}
          compact={compact}
        />
      );
    case "video":
      return (
        <VideoPreviewStage
          path={payload.path}
          durationSeconds={payload.durationSeconds}
          width={payload.width}
          height={payload.height}
          initialKeyframes={payload.keyframes}
          shellThumbnailDataUrl={payload.shellThumbnailDataUrl}
          compact={compact}
        />
      );
    case "audio":
      return (
        <AudioPreviewStage
          path={payload.path}
          durationSeconds={payload.durationSeconds}
          waveformPeaks={payload.waveformPeaks}
          leadingSilenceSeconds={payload.leadingSilenceSeconds}
          compact={compact}
        />
      );
    case "archive":
      return (
        <ArchivePreviewStage
          path={payload.path}
          entries={payload.entries}
          totalUncompressedBytes={payload.totalUncompressedBytes}
          isEncrypted={payload.isEncrypted}
          formatNote={payload.formatNote}
          canInspectEntries={payload.canInspectEntries}
          compact={compact}
        />
      );
    case "design":
      if (payload.isPdfCompatible) {
        return (
          <DocumentAndPdfStage
            path={payload.path}
            formatLabel={payload.format}
            isPdf
            compact={compact}
            controlledPage={controlledPage}
          />
        );
      } else {
        const designView = (
          <DesignStage
            path={payload.path}
            format={payload.format}
            pixelWidth={payload.pixelWidth}
            pixelHeight={payload.pixelHeight}
            embeddedThumbnailDataUrl={payload.embeddedThumbnailDataUrl}
            shellThumbnailDataUrl={payload.shellThumbnailDataUrl}
            compact={compact}
          />
        );
        return !compact && !payload.embeddedThumbnailDataUrl ? (
          <NativePreviewHost
            path={payload.path}
            enabled={!compact}
            compact={compact}
            inLightbox={inLightbox}
            fallback={designView}
          />
        ) : (
          designView
        );
      }
    case "html":
      return (
        <HtmlStage
          title={payload.title}
          sourceLines={payload.sourceLines}
          inlineHtml={payload.inlineHtml}
          truncated={payload.truncated}
          encodingName={payload.encodingName}
          compact={compact}
        />
      );
    case "markdown":
      return (
        <MarkdownStage
          path={payload.path}
          blocks={payload.blocks}
          sourceLines={payload.sourceLines}
          truncated={payload.truncated}
          encodingName={payload.encodingName}
          compact={compact}
        />
      );
    case "plainText":
      return (
        <PlainTextStage
          path={payload.path}
          lines={payload.lines}
          truncated={payload.truncated}
          encodingName={payload.encodingName}
          characterCount={payload.characterCount}
          isProseDocument={payload.isProseDocument}
          compact={compact}
        />
      );
    case "metadataFallback":
    default: {
      const shellThumb =
        payload.type === "metadataFallback" ? payload.shellThumbnailDataUrl : null;
      return (
        <MetadataFallbackWithHexStage
          item={item}
          shellThumb={shellThumb}
          compact={compact}
          inLightbox={inLightbox}
          lang={lang}
          onOpenDefault={() => void openActiveInDefaultApp(item.path)}
          onRevealExplorer={() => void revealActiveInExplorer(item.path)}
        />
      );
    }
    }
  };

  return (
    <PreviewStageErrorBoundary
      resetKey={`${item.path}::${payload.type}`}
      itemName={item.name}
      itemPath={item.path}
      compact={compact}
      lang={lang}
      onOpenDefault={() => void openActiveInDefaultApp(item.path)}
      onRevealExplorer={() => void revealActiveInExplorer(item.path)}
    >
      {renderStage()}
    </PreviewStageErrorBoundary>
  );
};
