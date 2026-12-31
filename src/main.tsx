import React from "react";
import ReactDOM from "react-dom/client";
import "./styles/tokens.css";
import { App } from "./App";
import { PeekSortErrorBoundary } from "./components/ErrorBoundary";
import { installScrollRevealListener } from "./utils/scrollReveal";

if (typeof window !== "undefined") {
  installScrollRevealListener();

  window.addEventListener("error", (event) => {
    console.error("PeekSort uncaught error:", event.error ?? event.message);
  });

  window.addEventListener("unhandledrejection", (event) => {
    console.error("PeekSort unhandled promise rejection:", event.reason);
    event.preventDefault();
  });
}

const rootEl = document.getElementById("root");
if (rootEl) {
  ReactDOM.createRoot(rootEl).render(
    <React.StrictMode>
      <PeekSortErrorBoundary>
        <App />
      </PeekSortErrorBoundary>
    </React.StrictMode>
  );
}
