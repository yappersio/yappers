import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { App } from "./app/App";
import { I18nProvider } from "./i18n/I18nProvider";
import { HubMotionProvider } from "./shared/ui/motion/HubMotionProvider";
import "./styles/index.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <I18nProvider locale="en">
      <HubMotionProvider>
        <App />
      </HubMotionProvider>
    </I18nProvider>
  </StrictMode>,
);
