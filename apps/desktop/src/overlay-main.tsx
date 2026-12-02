// The overlay (ADR-0101): a small transparent window over games, which clicks go through.
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { suppressNativeContextMenu } from "@ourcamp/ui/context-menu.ts";

import "@fontsource/onest/400.css";
import "@fontsource/onest/500.css";
import "@fontsource/onest/600.css";
import "@fontsource/onest/700.css";
import "@ourcamp/ui/tokens.css";
import "@ourcamp/ui/base.css";
import "./styles/app.css";
import "./styles/overlay.css";

import { OverlayApp } from "./ui/overlay/OverlayApp.tsx";

const root = document.getElementById("root");
if (!root) throw new Error("#root element missing from overlay.html");

suppressNativeContextMenu();
createRoot(root).render(
  <StrictMode>
    <OverlayApp />
  </StrictMode>,
);
