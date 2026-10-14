// Route error (design-system 10.18): a danger callout with the error's
// summary and "Reload this view", which renders the same location again
// (a new navigation resets the route's error boundary). Inside the stage the
// shell stays around it; a failure of the shell itself fills the window,
// under the window's own strip (the native frame is off).

import { RotateCcw } from "lucide-react";
import { useLocation, useNavigate, useRouteError } from "react-router";

import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorCode } from "../../bridge/commandErrors";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { WindowChromeStrip } from "../shell/WindowChromeStrip";

export function RouteError({ inStage = false }: { inStage?: boolean }) {
  const error = useRouteError();
  const { messages, locale } = useI18n();
  const navigate = useNavigate();
  const location = useLocation();
  const text = messages.shell.routeError;
  const detail = commandErrorMessage(locale, commandErrorCode(error));
  const callout = (
    <HubCallout
      tone="danger"
      title={text.title}
      role="alert"
      actions={
        <HubButton
          variant="secondary"
          icon={<RotateCcw aria-hidden="true" size={16} />}
          onClick={() =>
            void navigate(`${location.pathname}${location.search}`, { replace: true, state: location.state })
          }
        >
          {text.reload}
        </HubButton>
      }
    >
        <span data-scope="shell" data-part="route-error-code" data-selectable=""
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-route-error-code"
        >
          {detail}
        </span>
    </HubCallout>
  );
  return inStage ? (
    <section data-scope="shell" data-part="route-state" data-stage-heading="" tabIndex={-1} aria-label={text.title}
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-route-state"
    >
      {callout}
    </section>
  ) : (
    <div data-scope="shell" data-part="window-frame"
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-window-frame"
    >
      <WindowChromeStrip />
      <main data-scope="shell" data-part="route-state" data-window=""
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-route-state"
      >
        {callout}
      </main>
    </div>
  );
}
