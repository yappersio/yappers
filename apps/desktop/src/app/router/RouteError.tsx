import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { useRouteError } from "react-router";

import { useI18n } from "../../i18n/I18nProvider";

export function RouteError() {
  useRouteError();
  const { messages } = useI18n();
  return (
    <main className="shell">
      <section className="status-panel error-state" role="alert">
        <AlertIcon aria-hidden="true" size={28} />
        <h1>{messages.app.routeOpenFailed}</h1>
        <p>{messages.app.routeOpenFailedDetail}</p>
      </section>
    </main>
  );
}
