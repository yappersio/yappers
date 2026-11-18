// One status dialog for every progress modal (0.0.1 test #184): a title and its close, a large
// centred animation in the applied look, one line under it saying the current step, and the
// actions at the bottom. When the work ends, `result` replaces the animation in a fixed-height
// stage (the dialog never changes size), cross-fading with it. There is no subtitle, icon row,
// metadata line or caveat: extra detail sits behind one (?) tip, the shared info tip.
//
// The animation is the look's NetworkLoader motif, enlarged and centred, so every experience
// keeps its own motion; it is compositor-only (transform and opacity) and freezes under reduced
// motion through the loader's own rules.

import { HubInfoTip } from "../primitive/HubInfoTip";
import { NetworkLoader } from "../../network/NetworkLoader";
import { HubDialog, type DialogSize } from "./HubDialog";
import type { ReactNode } from "react";

export interface HubStatusTip {
  /** The (?) button's accessible name. */
  label: string;
  /** The detail that does not belong on the status line. */
  children: ReactNode;
}

export interface HubStatusStageProps {
  /** The one line under the animation: what is happening now. */
  step: ReactNode;
  /** The explanation that replaces the animation, in the same fixed-height stage. */
  result?: ReactNode | null;
  /** The state the stage carries for a caller's own tone rules. */
  state?: string;
}

/** The animation, the step line and the result, at one fixed height (the dialog's body). */
export function HubStatusStage({ step, result = null, state }: HubStatusStageProps) {
  const finished = result !== null && result !== undefined;
  return (
    <div
      data-scope="status"
      data-part="stage"
      data-state={finished ? "result" : "running"}
      data-tone={state}
      className="hub-has-scope hub-scope-status hub-has-part hub-part-stage"
    >
      <div
        data-scope="status"
        data-part="running"
        aria-hidden={finished || undefined}
        className="hub-has-scope hub-scope-status hub-has-part hub-part-running"
      >
        <span
          data-scope="status"
          data-part="art"
          aria-hidden="true"
          className="hub-has-scope hub-scope-status hub-has-part hub-part-art"
        >
          <NetworkLoader label="" />
        </span>
        <div
          data-scope="status"
          data-part="step"
          data-type="body"
          role="status"
          aria-live="polite"
          className="hub-has-scope hub-scope-status hub-has-part hub-part-step"
        >
          {step}
        </div>
      </div>
      <div
        data-scope="status"
        data-part="result"
        data-type="body"
        role="status"
        aria-live="polite"
        aria-hidden={!finished || undefined}
        className="hub-has-scope hub-scope-status hub-has-part hub-part-result"
      >
        {result}
      </div>
    </div>
  );
}

export interface HubStatusDialogProps extends HubStatusStageProps {
  open: boolean;
  onClose(): void;
  title: ReactNode;
  closeLabel: string;
  /** Fills the shared stage's fixed box in place of the animation and step line (the T49 words). */
  stageContent?: ReactNode;
  /** The one extra detail, behind one (?) in the header. */
  tip?: HubStatusTip;
  /** The task's own body below the stage (a table of choices), never part of the one step line. */
  content?: ReactNode;
  /** The action buttons, at the dialog's bottom. */
  footer?: ReactNode;
  size?: DialogSize;
  mobilePresentation?: "page" | "compact";
  morphFrom?: HTMLElement | DOMRect | null;
  dismissLocked?: boolean;
  busy?: boolean;
  /** `false`: a static specimen (markup tests, galleries), rendered in place, not modal. */
  portal?: boolean;
  /** Show the close button; a switch with nothing to cancel turns it off. */
  closeButton?: boolean;
}

/**
 * The shared status dialog. It keeps `HubDialog`'s title, close, focus and exit behaviour and
 * owns only the stage and the one (?) slot, so every status modal reads the same.
 */
export function HubStatusDialog({
  open,
  onClose,
  title,
  closeLabel,
  tip,
  stageContent,
  content,
  footer,
  size = "sm",
  mobilePresentation = "compact",
  morphFrom,
  dismissLocked,
  busy,
  portal,
  closeButton,
  ...stage
}: HubStatusDialogProps) {
  return (
    <HubDialog
      open={open}
      onClose={onClose}
      title={title}
      closeLabel={closeLabel}
      size={size}
      mobilePresentation={mobilePresentation}
      morphFrom={morphFrom}
      dismissLocked={dismissLocked}
      busy={busy}
      portal={portal}
      closeButton={closeButton}
      headerActions={
        tip === undefined
          ? undefined
          : <HubInfoTip label={tip.label}>{tip.children}</HubInfoTip>
      }
      footer={footer}
    >
      {stageContent === undefined ? (
        <HubStatusStage {...stage} />
      ) : (
        <div
          data-scope="status"
          data-part="stage"
          data-state="content"
          className="hub-has-scope hub-scope-status hub-has-part hub-part-stage"
        >
          {stageContent}
        </div>
      )}
      {content}
    </HubDialog>
  );
}
