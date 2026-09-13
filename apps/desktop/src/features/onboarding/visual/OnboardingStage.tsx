import type { ReactNode } from "react";

import tokyoFrame from "../../../assets/onboarding/tokyo-last-frame.png";
import { GlassSurface } from "../../../shared/ui/material/Surfaces";
import { CloudsLayer } from "./CloudsLayer";

export function OnboardingStage({
  children,
  role,
}: {
  children: ReactNode;
  role: string;
}) {
  const stopsAtmosphere =
    role === "startup_error" ||
    role === "account_recovery" ||
    role === "pairing_recovery" ||
    role === "pairing_discard_required" ||
    role === "pairing_failed";
  const calmsAtmosphere =
    role === "backup_resume" ||
    role === "backup_reveal" ||
    role === "import";

  return (
    <section className="onboarding-stage" data-onboarding-role={role}>
      <div className="onboarding-media-plane" aria-hidden="true">
        <img src={tokyoFrame} alt="" />
      </div>
      <CloudsLayer active={!stopsAtmosphere} calm={calmsAtmosphere} />
      <div className="onboarding-atmosphere-scrim" aria-hidden="true" />
      <div className="onboarding-grain" aria-hidden="true" />
      <div className="onboarding-stage-content">{children}</div>
    </section>
  );
}

export function IdentityGlass({
  children,
  role,
}: {
  children: ReactNode;
  role: string;
}) {
  return (
    <GlassSurface
      as="div"
      material="soft"
      className="identity-glass"
      data-identity-role={role}
    >
      {children}
    </GlassSurface>
  );
}
