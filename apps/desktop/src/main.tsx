import { mountDesktopApp } from "./app/mountDesktopApp";
import "./styles/index.css";

if (import.meta.env.DEV && import.meta.env.VITE_HUB_PREVIEW === "1") {
  // Dev-only preview harness (`npm run dev:preview`): a mocked backend is
  // installed before the app mounts. Production builds drop this branch.
  void import("./dev/previewBackend").then(({ installPreview }) => {
    installPreview();
    mountDesktopApp(document.getElementById("root")!);
  });
} else {
  mountDesktopApp(document.getElementById("root")!);
}
