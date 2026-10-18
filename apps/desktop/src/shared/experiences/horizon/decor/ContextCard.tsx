// Horizon's Network card (design-system 4.4 "Network card", the mockup's
// `.sync`): the mesh beside a few lines of fact. While you are in a voice
// channel it is the call: you and the people you hear, each by the real path
// of their link (direct, through a relay, connecting), with "End-to-end
// encrypted" at its foot (voice frames are). Otherwise it is this device's
// real network state, its mailbox and your other devices. The concept's
// "Synced with 6 peers" and "last change 09:31" have no source, so they are
// not drawn (honesty).

import { Laptop, RefreshCw, ShieldCheck, TriangleAlert, Zap } from "lucide-react";
import type { ReactNode } from "react";

import { useI18n } from "../../../../i18n/I18nProvider";
import type { ContextCardProps } from "../../../theme/decorSlots";
import { Mesh, type MeshPeer } from "./Mesh";

function Line({ tone, icon, children }: { tone?: "warn"; icon: ReactNode; children: ReactNode }) {
  return (
    <p data-scope="horizon-network" data-part="line" data-tone={tone}
      className="hub-has-scope hub-scope-horizon-network hub-has-part hub-part-line"
    >
      {icon}
      {children}
    </p>
  );
}

function repeat(count: number, path: MeshPeer["path"], live: boolean, prefix: string): MeshPeer[] {
  return Array.from({ length: count }, (_, index) => ({ id: `${prefix}${index}`, path, live }));
}

export function ContextCard({ network, voiceLinks, devices }: ContextCardProps) {
  const { messages } = useI18n();
  const text = messages.experienceHorizon.network;
  const encryption = messages.experienceHorizon.encryption;
  if (voiceLinks !== null) {
    const total = voiceLinks.direct + voiceLinks.relayed + voiceLinks.connecting;
    const peers = [
      ...repeat(voiceLinks.direct, "direct", true, "d"),
      ...repeat(voiceLinks.relayed, "relayed", true, "r"),
      ...repeat(voiceLinks.connecting, "faint", false, "c"),
    ];
    return (
      <section data-scope="horizon-network" data-part="root" data-kind="voice"
        className="hub-has-scope hub-scope-horizon-network hub-has-part hub-part-root"
      >
        <Mesh peers={peers} part="mesh" />
        <div data-scope="horizon-network" data-part="body"
          className="hub-has-scope hub-scope-horizon-network hub-has-part hub-part-body"
        >
          <h3 data-scope="horizon-network" data-part="title"
            className="hub-has-scope hub-scope-horizon-network hub-has-part hub-part-title"
          >
            {text.voice(total)}
          </h3>
          {voiceLinks.direct > 0 && (
            <Line icon={<Zap size={12} aria-hidden="true" />}>{text.direct(voiceLinks.direct)}</Line>
          )}
          {voiceLinks.relayed > 0 && (
            <Line tone="warn" icon={<TriangleAlert size={12} aria-hidden="true" />}>
              {text.relayed(voiceLinks.relayed)}
            </Line>
          )}
          {voiceLinks.connecting > 0 && (
            <Line icon={<RefreshCw size={12} aria-hidden="true" />}>
              {text.connecting(voiceLinks.connecting)}
            </Line>
          )}
          <p data-scope="horizon-network" data-part="foot"
            className="hub-has-scope hub-scope-horizon-network hub-has-part hub-part-foot"
          >
            <ShieldCheck size={11} aria-hidden="true" />
            {encryption.full}
          </p>
        </div>
      </section>
    );
  }
  // #34: a removed device is listed apart on the Devices page, never counted here.
  const current = devices.filter((device) => device.state !== "revoked");
  const others = current.filter((device) => !device.local);
  const peers: MeshPeer[] = others.map((device) => ({
    id: device.id,
    path: device.state === "active" ? "direct" : "faint",
    live: false,
  }));
  const state = {
    ready: text.online,
    starting: text.starting,
    waiting_for_account: text.starting,
    unconfigured: text.notConfigured,
    stopped: text.offline,
    error: text.error,
  }[network.network];
  const mailbox =
    network.mailbox === "ready"
      ? text.mailboxReady
      : network.mailbox === "disabled"
        ? null
        : text.mailboxDown;
  return (
    <section
      data-scope="horizon-network"
      data-part="root"
      data-kind="network"
      data-state={network.network}
      className="hub-has-scope hub-scope-horizon-network hub-has-part hub-part-root"
    >
      <Mesh peers={peers} part="mesh" />
      <div data-scope="horizon-network" data-part="body"
        className="hub-has-scope hub-scope-horizon-network hub-has-part hub-part-body"
      >
        <h3 data-scope="horizon-network" data-part="title"
          className="hub-has-scope hub-scope-horizon-network hub-has-part hub-part-title"
        >
          {state}
        </h3>
        <Line icon={<Laptop size={12} aria-hidden="true" />}>
          {others.length === 0 ? text.thisDevice : text.devices(current.length)}
        </Line>
        {mailbox !== null && (
          <Line
            tone={network.mailbox === "ready" ? undefined : "warn"}
            icon={<RefreshCw size={12} aria-hidden="true" />}
          >
            {mailbox}
          </Line>
        )}
        {network.storageDegraded && (
          <Line tone="warn" icon={<TriangleAlert size={12} aria-hidden="true" />}>
            {text.storage}
          </Line>
        )}
      </div>
    </section>
  );
}
