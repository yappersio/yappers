import { appliedAppearanceStore, writeEffective } from "../../shared/theme/applyAppearance";
import { followSurfaceVisibility, hasSurfaceBox, watchSurfaceLayout } from "../../shared/ui/portal/surfaceVisibility";

/** Every desktop layout keeps its regions mounted while the lock covers them.
 * Re-read the live hosts after returning, even when the window size didn't change. */
export function watchShellSurfaces(
  shell: HTMLElement,
  stage: { readonly current: HTMLElement | null },
  context: { readonly current: HTMLElement | null },
  measure: () => void,
): () => void {
  // Restore CSS before waiting for a usable box. The look itself can
  // supply the dimensions the first post-unlock observation needs.
  const stopAppearance = followSurfaceVisibility(() => {
    const root = shell.ownerDocument.documentElement;
    const { effective } = appliedAppearanceStore.getState();
    if (!root.classList.contains(`hub-exp-${effective.experience}`) ||
        !root.classList.contains(`hub-look-${effective.look}`) ||
        root.dataset.hubMaterial !== effective.material) {
      writeEffective(effective, root);
    }
  });
  const { dispose } = watchSurfaceLayout(shell, () => [stage.current, context.current], () => {
    // A transient zero-width stage must not flip the dock/drawer policy.
    if (stage.current && hasSurfaceBox(stage.current)) measure();
  });
  return () => {
    stopAppearance();
    dispose();
  };
}
