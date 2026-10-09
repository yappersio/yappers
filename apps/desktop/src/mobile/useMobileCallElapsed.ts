import { useEffect, useState } from "react";
/** Wall-clock session timestamp comes from the backend; remounting never starts a new clock. */
export function useMobileCallElapsed(sinceMs: number | null): string | null {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    setNow(Date.now());
    if (sinceMs === null || !Number.isFinite(sinceMs) || sinceMs <= 0) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [sinceMs]);
  if (sinceMs === null || !Number.isFinite(sinceMs) || sinceMs <= 0 || sinceMs > now) return null;
  const seconds = Math.floor((now - sinceMs) / 1000);
  const hours = Math.floor(seconds / 3600), minutes = Math.floor(seconds / 60) % 60;
  return `${hours > 0 ? `${hours}:` : ""}${String(hours > 0 ? minutes : Math.floor(seconds / 60)).padStart(2, "0")}:${String(seconds % 60).padStart(2, "0")}`;
}
