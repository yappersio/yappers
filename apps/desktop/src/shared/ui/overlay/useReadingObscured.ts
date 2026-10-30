import { useSyncExternalStore } from "react";
import { layerStack } from "./layerStack";

/** A modal covers the conversation; reaching its tail underneath it is not reading it. */
export function useReadingObscured(): boolean {
  return useSyncExternalStore(listener => layerStack.subscribe(listener), () => layerStack.modalDepth() > 0, () => false);
}
