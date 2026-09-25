import { mountDesktopApp } from "./app/mountDesktopApp";
import "./styles/index.css";

if (import.meta.env.DEV && import.meta.env.VITE_HUB_PREVIEW === "1") {
  // Dev-only preview harness (`npm run dev:preview`): a mocked backend is
  // installed before the app mounts. Production builds drop this branch.
  // A `gallery-*` scenario mounts a gallery page of its own and returns
  // `false`, so the desktop app never mounts alongside it.
  void import("./dev/previewBackend").then(({ installPreview }) => {
    const root = document.getElementById("root")!;
    if (installPreview(root)) {
      mountDesktopApp(root);
    }
  });
} else {
  mountDesktopApp(document.getElementById("root")!);
}
