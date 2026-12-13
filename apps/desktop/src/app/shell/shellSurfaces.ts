import { appliedAppearanceStore, writeEffective } from "../../shared/theme/applyAppearance";
import { hasSurfaceBox, watchSurfaceLayout } from "../../shared/ui/portal/surfaceVisibility";

/** Every desktop layout keeps its regions mounted while the lock covers them.
 * Re-read the live hosts after returning, even when the window size didn't change. */
export function watchShellSurfaces(
  shell: HTMLElement,
  stage: { readonly current: HTMLElement | null },
  context: { readonly current: HTMLElement | null },
  measure: () => void,
): () => void {
  const { dispose } = watchSurfaceLayout(shell, () => [stage.current, context.current], () => {
    // A transient zero-width stage must not flip the dock/drawer policy.
    if (stage.current && hasSurfaceBox(stage.current)) measure();
  }, () => {
    // CSS-only surfaces follow these hooks. Restore the applied look, including
    // an active preview, only when the DOM no longer carries it.
    const root = shell.ownerDocument.documentElement;
    const { effective } = appliedAppearanceStore.getState();
    if (!root.classList.contains(`hub-exp-${effective.experience}`) ||
        !root.classList.contains(`hub-look-${effective.look}`) ||
        root.dataset.hubMaterial !== effective.material) {
      writeEffective(effective, root);
    }
  });
  return dispose;
}
