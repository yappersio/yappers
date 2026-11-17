import { VectorBrandBird } from "../../ui/brand/BrandBirdArt";
import type { BrandMarkProps } from "../../theme/themePack";

/** Horizon's bird keeps the shared silhouette; its upper-left rim glints. */
export function BrandMark(props: BrandMarkProps) {
  return <VectorBrandBird {...props} glint />;
}
