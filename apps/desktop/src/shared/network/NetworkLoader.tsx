import type { CSSProperties } from "react";

import { useDecor } from "../theme/decorSlots";
import { getThemePack } from "../theme/packRegistry";
import { useAppearance } from "../theme/useAppearance";
import { useDocumentMotionPause } from "../ui/motion/useDocumentMotionPause";

/**
 * Connecting to the P2P network (batch 3, C27): one 160 x 40 motif per
 * experience, fed by the network's real state through its callers. The pack's
 * `LoaderArt` draws its own geometry; the motion is CSS only, on transform and
 * opacity (no React state per frame), paused while the window is hidden and
 * frozen at a rest frame under `:root[data-hub-motion="reduced"]` (the system
 * setting or the app's own). `label` names it for assistive technology;
 * `caption`, a few words, shows only where it adds meaning (while the network
 * starts).
 */
export function NetworkLoader({ label, caption = null }: { label: string; caption?: string | null }) {
  const { effective } = useAppearance();
  const LoaderArt = useDecor("LoaderArt");
  const paused = useDocumentMotionPause();
  return (
    <div data-scope="network-loader" data-part="root" role="status" aria-label={label}
      data-look={effective.experience} data-motion-paused={paused ? "hidden" : "visible"}
      className="hub-has-scope hub-scope-network-loader hub-has-part hub-part-root"
    >
      <svg data-scope="network-loader" data-part="art" viewBox="0 0 160 40" aria-hidden="true"
        focusable="false" shapeRendering={getThemePack(effective.experience).integerScaleArt ? "crispEdges" : undefined}
        className="hub-has-scope hub-scope-network-loader hub-has-part hub-part-art"
      >
        <LoaderArt />
      </svg>
      {caption !== null && (
        <p data-scope="network-loader" data-part="caption" data-type="caption" aria-hidden="true"
          className="hub-has-scope hub-scope-network-loader hub-has-part hub-part-caption"
        >
          {caption}
        </p>
      )}
    </div>
  );
}
