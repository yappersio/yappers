import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { HubMotionProvider } from "../shared/ui/motion/HubMotionProvider";
import "../styles/index.css";
import { PrimitiveFixture } from "./PrimitiveFixture";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <HubMotionProvider>
      <PrimitiveFixture />
    </HubMotionProvider>
  </StrictMode>,
);
