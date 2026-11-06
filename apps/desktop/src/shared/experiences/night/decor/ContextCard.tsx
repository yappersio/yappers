// Night Transit service card (design-system 4.2 "Service card"; the mockup's
// `.status`): the real network state of this device in plain words --
// "Connection stable" while the network runs and storage is healthy,
// "Connection slow" while it starts or storage needs maintenance, "No
// connection" when it is stopped, failed or not set up -- with a signal lamp in the matching
// colour and the cause in one line. It claims nothing about peers or sync.

import { useI18n } from "../../../../i18n/I18nProvider";
import type { ContextCardProps } from "../../../theme/decorSlots";

type Service = "good" | "delays" | "suspended";

function serviceOf(network: ContextCardProps["network"]): Service {
  switch (network.network) {
    case "ready":
      return network.storageDegraded ? "delays" : "good";
    case "starting":
    case "waiting_for_account":
      return "delays";
    case "unconfigured":
    case "stopped":
    case "error":
      return "suspended";
  }
}

export function ContextCard({ network }: ContextCardProps) {
  const { messages } = useI18n();
  const text = messages.experienceNight.service;
  const service = serviceOf(network);
  const detail =
    network.network === "ready"
      ? network.storageDegraded
        ? text.detail.storage
        : text.detail.ready
      : text.detail[network.network];
  return (
    <section data-scope="night-service" data-part="root" data-service={service}
      className="hub-has-scope hub-scope-night-service hub-has-part hub-part-root"
    >
      <i data-scope="night-service" data-part="lamp" aria-hidden="true"
        className="hub-has-scope hub-scope-night-service hub-has-part hub-part-lamp"
      />
      <h3 data-scope="night-service" data-part="title"
        className="hub-has-scope hub-scope-night-service hub-has-part hub-part-title"
      >
        {text.title[service]}
      </h3>
      <p data-scope="night-service" data-part="detail"
        className="hub-has-scope hub-scope-night-service hub-has-part hub-part-detail"
      >
        {detail}
      </p>
    </section>
  );
}
