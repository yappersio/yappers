import { useEffect, useState, type ReactNode } from "react";

import { BrandBird } from "../brand/BrandBird";
import { anatomyClass } from "../anatomy";
import { HubVisuallyHidden } from "./HubVisuallyHidden";

export type HubLoadingSize = "screen" | "panel" | "inline";

/** The look's bird at each size: the screen mark is the one large thing on the backdrop. */
const MARK_PX: Readonly<Record<HubLoadingSize, number>> = {
  screen: 80,
  panel: 32,
  inline: 20,
};

/** A real step is worth reading only after a wait the reader can feel (design brief, ~2 s). */
const STEP_DELAY_MS = 2000;

export interface HubLoadingProps {
  size?: HubLoadingSize;
  /**
   * The accessible name, visually hidden (design-system 6.31/6.33). "Loading"
   * is the shared `common.loading`; the visible screen never says it.
   */
  label: string;
  /**
   * One short, real step line ("Opening Yappers", "Getting the account ready…"),
   * from the host's own phase. It fades in only after the wait passes
   * `STEP_DELAY_MS`; a generic "Loading…" never goes here.
   */
  step?: ReactNode;
  /**
   * The surface's own skeleton, so the final content replaces it in the same
   * geometry. Panel and inline render it in place (no wrapper, no jump).
   */
  children?: ReactNode;
  /** `false` when an ancestor already owns `role="status"` and its accessible name. */
  announce?: boolean;
  className?: string;
}

/**
 * The one loading primitive (design brief, loaders round 1): the look's bird
 * on the screen size, its skeleton or a small bird inside a panel or row.
 * The mark breathes in transform and opacity only (1.6 s, the skeleton loop);
 * reduced motion draws it still. A skeleton passed as `children` is laid out
 * by its surface, so nothing moves when data arrives.
 */
export function HubLoading({
  size = "panel",
  label,
  step = null,
  children,
  announce = true,
  className,
}: HubLoadingProps) {
  const [stepShown, setStepShown] = useState(false);
  useEffect(() => {
    if (step === null || step === undefined) {
      setStepShown(false);
      return undefined;
    }
    setStepShown(false);
    const timer = window.setTimeout(() => setStepShown(true), STEP_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [step]);
  const stepLine = step !== null && step !== undefined && stepShown ? (
    <p
      data-scope="loading"
      data-part="step"
      data-type="caption"
      className="hub-has-scope hub-scope-loading hub-has-part hub-part-step"
    >
      {step}
    </p>
  ) : null;

  if (children !== undefined) {
    // The hidden status names the wait; the surface owns the skeleton's box.
    return (
      <>
        {announce && <HubVisuallyHidden as="span" role="status" aria-busy="true">{label}</HubVisuallyHidden>}
        {children}
        {stepLine}
      </>
    );
  }

  const Root = size === "inline" ? "span" : "div";
  return (
    <Root
      role={announce ? "status" : undefined}
      aria-busy={announce ? "true" : undefined}
      aria-hidden={announce ? undefined : "true"}
      data-scope="loading"
      data-part="root"
      data-size={size}
      className={anatomyClass("loading", "root", ["hub-loading", className].filter(Boolean).join(" "))}
    >
      <span
        data-scope="loading"
        data-part="art"
        aria-hidden="true"
        className="hub-has-scope hub-scope-loading hub-has-part hub-part-art"
      >
        <BrandBird size={MARK_PX[size]} />
      </span>
      {stepLine}
      {announce && <HubVisuallyHidden>{label}</HubVisuallyHidden>}
    </Root>
  );
}
