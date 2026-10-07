import { anatomyProps } from "../ui/anatomy";
import { FloatingPortal } from "@floating-ui/react";
import { CloseIcon } from "../ui/icons/HubIcons";
import { useLayoutEffect } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { useLayer } from "../ui/overlay/layerStack";
import { useHubFloating } from "../ui/overlay/useHubFloating";
import { useLayerRoot } from "../ui/overlay/useLayerRoot";

/**
 * The Utility Layer's floating slot: the inspector's help, a non-modal
 * popover anchored to its trigger (`data-focus-origin`), registered with the
 * layer stack (Escape and outside presses close it; focus returns through
 * the utility store's focus-return origin).
 */
export function FloatingHost() {
  const floating = useUtilityStore((state) => state.floating);
  const closeFloating = useUtilityStore((state) => state.closeFloating);
  const { messages } = useI18n();
  const open = floating.status === "open";
  const root = useLayerRoot("floating");
  const position = useHubFloating("popover", {
    open,
    onOpenChange: (next) => {
      if (!next && floating.status === "open") closeFloating(floating.sessionId);
    },
    placement: "bottom-end",
  });

  useLayer(open, {
    kind: "popover",
    element: () => position.refs.floating.current,
    inside: (target) => position.refs.domReference.current?.contains(target) ?? false,
    onDismiss: () => {
      if (floating.status === "open") closeFloating(floating.sessionId);
    },
  });

  useLayoutEffect(() => {
    if (floating.status !== "open") return;
    position.refs.setReference(
      document.querySelector<HTMLElement>(`[data-focus-origin="${floating.descriptor.origin}"]`),
    );
  }, [floating, position.refs]);

  if (floating.status === "closed" || !position.mounted) return null;
  const copy =
    floating.descriptor.target.inspectorKind === "network-activity"
      ? messages.app.activityInspectorHelp
      : messages.devices.detailHelp;

  return (
    <FloatingPortal root={root}>
      <div {...anatomyProps("div", {
...(position.positionerProps),
"data-scope": "popover",
"data-part": "positioner"
})}>
        <section
          role="dialog"
          aria-labelledby="utility-help-title"
          data-scope="popover"
          data-part="content"
          data-size="md"
          data-state="open"
          data-status={position.status}
          data-side={position.side} className="hub-has-scope hub-scope-popover hub-has-part hub-part-content"
        >
          <header data-scope="popover" data-part="header" className="hub-has-scope hub-scope-popover hub-has-part hub-part-header">
            <div data-scope="popover" data-part="heading" className="hub-has-scope hub-scope-popover hub-has-part hub-part-heading">
              <h2 id="utility-help-title" data-scope="popover" data-part="title" className="hub-has-scope hub-scope-popover hub-has-part hub-part-title">
                {messages.app.utilityHelp}
              </h2>
            </div>
            <button
              type="button"
              aria-label={messages.app.closeUtilityHelp}
              data-scope="popover"
              data-part="close"
              autoFocus
              onClick={() => void closeFloating(floating.sessionId)} className="hub-has-scope hub-scope-popover hub-has-part hub-part-close"
            >
              <CloseIcon aria-hidden="true" size={16} />
            </button>
          </header>
          <div data-scope="popover" data-part="body" className="hub-has-scope hub-scope-popover hub-has-part hub-part-body">
            <p>{copy}</p>
          </div>
        </section>
      </div>
    </FloatingPortal>
  );
}
