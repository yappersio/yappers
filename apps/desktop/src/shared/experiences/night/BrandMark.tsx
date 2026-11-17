import { VectorBrandBird } from "../../ui/brand/BrandBirdArt";
import type { BrandMarkProps } from "../../theme/themePack";

/** Night Transit's bird keeps the shared silhouette; its four stars twinkle. */
export function BrandMark(props: BrandMarkProps) {
  return <VectorBrandBird {...props} stars />;
}
