import { Link2, Plus } from "lucide-react";
import { useId } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { anatomyProps } from "../../shared/ui/anatomy";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";

import { runAddSpaceChoice, type AddSpaceHandlers } from "./addSpaceFlow";

/**
 * The Add a Space dialog (decision 2026-11-26): two large, focusable cards, one for each existing
 * flow. The modal, its scrim, Escape, outside-press close and focus return are the shared
 * HubDialog's; each look's dialog tokens and fonts carry the rest. On a phone the same dialog is
 * the dock-add bottom sheet (styles/skins/dock-actions.css and mobile/MobileOverlays.css).
 */
export function AddSpaceDialog({
  open,
  onClose,
  onCreate,
  onJoin,
  returnFocus,
  portal,
}: {
  open: boolean;
  onClose(): void;
  onCreate(): void;
  onJoin(): void;
  returnFocus?: boolean | (() => boolean);
  /** `false` renders the dialog in place (markup tests): no portal, no layer. */
  portal?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.shell.switcher;
  const createTitle = useId();
  const createDescription = useId();
  const joinTitle = useId();
  const joinDescription = useId();
  const handlers: AddSpaceHandlers = { create: onCreate, join: onJoin };

  return (
    <HubDialog
      open={open}
      onClose={onClose}
      title={text.addSpace}
      size="md"
      mobilePresentation="compact"
      swipeToDismiss
      closeLabel={messages.common.close}
      returnFocus={returnFocus}
      portal={portal}
      contentProps={{ "data-add-space": "" }}
    >
      <div
        {...anatomyProps("div", {
          "data-scope": "dock-add",
          "data-part": "choices",
          className: "hub-dock-add-choices",
        })}
      >
        <button
          type="button"
          {...anatomyProps("button", {
            "data-scope": "dock-add",
            "data-part": "choice",
            "data-kind": "create",
            "data-autofocus": "",
            className: "hub-dock-add-choice",
            "aria-labelledby": createTitle,
            "aria-describedby": createDescription,
            onClick: () => runAddSpaceChoice("create", handlers),
          })}
        >
          <span
            {...anatomyProps("span", {
              "data-scope": "dock-add",
              "data-part": "icon",
              "aria-hidden": true,
              className: "hub-dock-add-choice-icon",
            })}
          >
            <Plus size={20} aria-hidden="true" />
          </span>
          <span
            id={createTitle}
            {...anatomyProps("span", {
              "data-scope": "dock-add",
              "data-part": "title",
              "data-type": "row-title",
              className: "hub-dock-add-choice-title",
            })}
          >
            {text.create}
          </span>
          <span
            id={createDescription}
            {...anatomyProps("span", {
              "data-scope": "dock-add",
              "data-part": "description",
              "data-type": "caption",
              className: "hub-dock-add-choice-description",
            })}
          >
            {text.addSpaceCreateDescription}
          </span>
        </button>
        <button
          type="button"
          {...anatomyProps("button", {
            "data-scope": "dock-add",
            "data-part": "choice",
            "data-kind": "join",
            className: "hub-dock-add-choice",
            "aria-labelledby": joinTitle,
            "aria-describedby": joinDescription,
            onClick: () => runAddSpaceChoice("join", handlers),
          })}
        >
          <span
            {...anatomyProps("span", {
              "data-scope": "dock-add",
              "data-part": "icon",
              "aria-hidden": true,
              className: "hub-dock-add-choice-icon",
            })}
          >
            <Link2 size={20} aria-hidden="true" />
          </span>
          <span
            id={joinTitle}
            {...anatomyProps("span", {
              "data-scope": "dock-add",
              "data-part": "title",
              "data-type": "row-title",
              className: "hub-dock-add-choice-title",
            })}
          >
            {text.addSpaceJoin}
          </span>
          <span
            id={joinDescription}
            {...anatomyProps("span", {
              "data-scope": "dock-add",
              "data-part": "description",
              "data-type": "caption",
              className: "hub-dock-add-choice-description",
            })}
          >
            {text.addSpaceJoinDescription}
          </span>
        </button>
      </div>
    </HubDialog>
  );
}
