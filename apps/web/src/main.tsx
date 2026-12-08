import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./styles.css";

const root = document.getElementById("root");
if (!root) throw new Error("missing #root");

if (typeof WebAssembly !== "object" || typeof Worker === "undefined") {
  root.textContent = "RasterVeil needs a browser with WebAssembly and Web Worker support (current Chrome, Edge, Firefox or Safari).";
} else {
  createRoot(root).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
}

// Offline support: cache the app shell and engine after the first visit.
if ("serviceWorker" in navigator && import.meta.env.PROD) {
  window.addEventListener("load", () => {
    navigator.serviceWorker.register("/sw.js", { scope: "/" }).catch((e: unknown) => console.warn("service worker registration failed", e));
  });
}
