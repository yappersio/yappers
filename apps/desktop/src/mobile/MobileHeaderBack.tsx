import { createContext, useContext, useLayoutEffect, useRef } from "react";

export const MobileHeaderBackContext = createContext<{ register(back: () => void): () => void } | null>(null);

/** A full mobile page can own the app bar Back while keeping its media session alive. */
export function MobileHeaderBack({ onBack }: { onBack(): void }) {
  const control = useContext(MobileHeaderBackContext);
  const current = useRef(onBack); current.current = onBack;
  useLayoutEffect(() => control?.register(() => current.current()), [control]);
  return null;
}
