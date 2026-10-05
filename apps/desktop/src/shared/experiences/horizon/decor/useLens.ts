// Small beacon pictures use catalog thumbnails or the generated kit's thumbnail.
import type { PlaceRef } from "../../../../state/appearance/spaceArtStore";
import { usePlaceArt } from "../../../ui/art/usePlaceArt";
export function useLens(place:PlaceRef):string|null {
  const art=usePlaceArt({place,kind:"thumb",size:58});return art.status==="url"?art.url:null;
}
