import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import "../styles/index.css";
import { PrimitiveFixture } from "./PrimitiveFixture";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <PrimitiveFixture />
  </StrictMode>,
);
