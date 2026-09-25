import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { I18nProvider } from "../i18n/I18nProvider";
import type { Locale } from "../i18n/types";
import { HubMotionProvider } from "../shared/ui/motion/HubMotionProvider";
import "../styles/index.css";
import { PrimitiveFixture } from "./PrimitiveFixture";

// The standalone entry (e2e/primitive-fixture.html), outside the preview
// harness: PrimitiveFixture calls useI18n(), so it needs the same provider
// order previewBackend.ts uses for every gallery page.
function urlLocale(): Locale {
  if (typeof window === "undefined") return "en";
  return new URLSearchParams(window.location.search).get("locale") === "tr" ? "tr" : "en";
}

const locale = urlLocale();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <HubMotionProvider>
        <PrimitiveFixture />
      </HubMotionProvider>
    </I18nProvider>
  </StrictMode>,
);
