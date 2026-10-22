// Small beacon pictures use the catalog thumbnail.
import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { usePlaceArt } from "../../../ui/art/usePlaceArt";
export function useLens(place:PlaceRef):string|null {
  const art=usePlaceArt({place,kind:"thumb"});return art.status==="url"?art.url:null;
}
