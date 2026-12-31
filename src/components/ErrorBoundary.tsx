import React from "react";
import { useWorkbenchStore } from "../store/workbenchStore";
import { t } from "../i18n";
import type { AppLanguage } from "../types/peeksort";

function translateWithFallback(key: string, fallback: string, lang: AppLanguage): string {
  const translated = t(key, lang);
  return translated === key ? fallback : translated;
}

export interface PeekSortErrorBoundaryProps {
  children: React.ReactNode;
  /** When this key changes while in error state, the boundary automatically recovers. */
  resetKey?: string | number | boolean | null;
  /** Compact inline layout for sub-panes and modals. */
  compact?: boolean;
  /** Optional custom callback invoked when the user clicks Recover. */
  onRecover?: () => void;
}

interface PeekSortErrorBoundaryState {
  hasError: boolean;
  message: string;
  failedResetKey: string | number | boolean | null | undefined;
}

export class PeekSortErrorBoundary extends React.Component<
  PeekSortErrorBoundaryProps,
  PeekSortErrorBoundaryState
> {
  constructor(props: PeekSortErrorBoundaryProps) {
    super(props);
    this.state = {
      hasError: false,
      message: "",
      failedResetKey: props.resetKey,
    };
  }

  static getDerivedStateFromError(error: unknown): Partial<PeekSortErrorBoundaryState> {
    return {
      hasError: true,
      message: error instanceof Error ? error.message : String(error),
    };
  }

  static getDerivedStateFromProps(
    props: PeekSortErrorBoundaryProps,
    state: PeekSortErrorBoundaryState
  ): Partial<PeekSortErrorBoundaryState> | null {
    if (
      state.hasError &&
      props.resetKey !== undefined &&
      props.resetKey !== state.failedResetKey
    ) {
      return {
        hasError: false,
        message: "",
        failedResetKey: props.resetKey,
      };
    }
    if (!state.hasError && props.resetKey !== state.failedResetKey) {
      return { failedResetKey: props.resetKey };
    }
    return null;
  }

  componentDidCatch(error: unknown, info: React.ErrorInfo) {
    console.error("PeekSort ErrorBoundary caught error:", error, info.componentStack);
  }

  private handleRecover = () => {
    this.setState({
      hasError: false,
      message: "",
      failedResetKey: this.props.resetKey,
    });
    this.props.onRecover?.();
  };

  render() {
    if (this.state.hasError) {
      let lang: AppLanguage = "system";
      try {
        lang = useWorkbenchStore.getState().settings.languageCode;
      } catch {
        lang = "system";
      }

      const title = translateWithFallback(
        "error.render_title",
        "PeekSort encountered a rendering error",
        lang
      );
      const desc = translateWithFallback(
        "error.render_desc",
        "An unexpected interface error occurred. You can safely recover the workspace.",
        lang
      );
      const recoverLabel = translateWithFallback(
        "error.render_recover",
        "Recover Interface",
        lang
      );

      return (
        <div
          className={`w-full h-full flex flex-col items-center justify-center gap-3 text-center ${
            this.props.compact ? "p-5" : "p-8"
          }`}
          style={{
            background: "var(--ck-surface-container)",
            color: "var(--ck-on-surface)",
          }}
        >
          <div className={this.props.compact ? "text-[14px] font-semibold" : "text-[15px] font-semibold"}>
            {title}
          </div>
          <div
            className="text-[12px] max-w-[440px]"
            style={{ color: "var(--ck-on-surface-muted)" }}
          >
            {desc}
          </div>
          {this.state.message && (
            <div
              className="text-[11px] max-w-[440px] break-all font-mono-ck opacity-80 px-2.5 py-1.5 rounded-[8px]"
              style={{
                background: "var(--ck-surface)",
                color: "var(--ck-on-surface-muted)",
                border: "1px solid var(--ck-outline-variant)",
              }}
            >
              {this.state.message}
            </div>
          )}
          <button
            type="button"
            onClick={this.handleRecover}
            className="ck-pressable px-4 py-1.5 rounded-full text-[12px] font-medium cursor-pointer"
            style={{
              background: "var(--ck-accent)",
              color: "var(--ck-on-accent)",
            }}
          >
            {recoverLabel}
          </button>
        </div>
      );
    }

    return this.props.children;
  }
}
