import { appliedAppearanceStore } from "../shared/theme/applyAppearance";
import { activeMobileKit, mobileKitStore } from "../shared/theme/mobileKit";
import { installMobileAmbientHolds } from "../shared/ui/motion/mobileAmbient";

/**
 * The applied mobile kit's document-wide effects: its font stacks as custom properties on the
 * root (removed when another look applies), and the phone's ambient holds.
 */
export function installMobileKitEffects(): () => void {
  const root = document.documentElement;
  let applied: readonly string[] = [];
  const sync = () => {
    const fonts = activeMobileKit().fonts ?? {};
    for (const name of applied) if (!(name in fonts)) root.style.removeProperty(name);
    for (const [name, stack] of Object.entries(fonts)) root.style.setProperty(name, stack);
    applied = Object.keys(fonts);
  };
  sync();
  const stopKits = mobileKitStore.subscribe(sync);
  const stopLook = appliedAppearanceStore.subscribe(sync);
  const stopHolds = installMobileAmbientHolds(root);
  return () => { stopKits(); stopLook(); stopHolds(); };
}
