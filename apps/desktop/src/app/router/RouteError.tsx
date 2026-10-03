// Route error (design-system 10.18): a danger callout with the error's
// summary and "Reload this view", which renders the same location again
// (a new navigation resets the route's error boundary). Inside the stage the
// shell stays around it; a failure of the shell itself fills the window,
// under the window's own strip (the native frame is off).

import { RotateCcw } from "lucide-react";
import { useLocation, useNavigate, useRouteError } from "react-router";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { WindowChromeStrip } from "../shell/WindowChromeStrip";

function summary(error: unknown): string | null {
  if (error instanceof Error) return error.message.length > 0 ? error.message : error.name;
  return typeof error === "string" && error.length > 0 ? error : null;
}

export function RouteError({ inStage = false }: { inStage?: boolean }) {
  const error = useRouteError();
  const { messages } = useI18n();
  const navigate = useNavigate();
  const location = useLocation();
  const text = messages.shell.routeError;
  const detail = summary(error);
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
      {text.detail}
      {detail !== null && (
        <span data-scope="shell" data-part="route-error-code" data-type="micro"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-route-error-code"
        >
          {detail}
        </span>
      )}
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
