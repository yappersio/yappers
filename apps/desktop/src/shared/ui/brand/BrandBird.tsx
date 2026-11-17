import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../theme/applyAppearance";
import { getThemePack } from "../../theme/packRegistry";
import { DefaultBrandBird } from "./BrandBirdArt";

/** The bird in the app header, desktop and phone, in every look: `--hub-icon-2xl`. */
export const HEADER_MARK_PX = 24;

/** One approved silhouette; look tokens paint it. It adds no accessible words. */
export function BrandBird(props: {
  size?: number;
  mode?: "brand" | "typing";
  typing?: boolean;
}) {
  const experience = useStore(appliedAppearanceStore, (s) => s.effective.experience);
  const Mark = getThemePack(experience).brandMark;
  return Mark ? <Mark {...props} /> : <DefaultBrandBird {...props} />;
}
