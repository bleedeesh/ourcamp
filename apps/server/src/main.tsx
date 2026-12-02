import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { suppressNativeContextMenu } from "@ourcamp/ui/context-menu.ts";
import { LangRoot } from "@ourcamp/ui/LangRoot.tsx";
import { startLanguage } from "@ourcamp/ui/language.ts";

import "@fontsource/onest/400.css";
import "@fontsource/onest/500.css";
import "@fontsource/onest/600.css";
import "@fontsource/onest/700.css";
import "@fontsource/nunito/800.css";
import "@fontsource/fredoka/600.css";
import "@ourcamp/ui/tokens.css";
import "@ourcamp/ui/base.css";
import "./styles/server.css";

import { DemoServerApi, isTauri, TauriServerApi } from "./api.ts";
import { App } from "./ui/App.tsx";

// Before anything makes a text: the window starts in the user's language (ADR-0104).
await startLanguage();

// In the browser, `?demo=radmin-off` (etc., see DEMO_ADDRESSES) shows an address situation.
const api = isTauri() ? new TauriServerApi() : new DemoServerApi(new URLSearchParams(location.search).get("demo"), new URLSearchParams(location.search).has("open"));

const root = document.getElementById("root");
if (!root) throw new Error("#root element missing from index.html");


// Right clicks open our own menus; the browser's Back/Reload/Inspect is no part of the app.
suppressNativeContextMenu();
createRoot(root).render(
  <StrictMode>
    <LangRoot>
      <App api={api} />
    </LangRoot>
  </StrictMode>,
);
