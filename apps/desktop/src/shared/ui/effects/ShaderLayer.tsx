import { Component } from "react";
import type { DecorSlotProps } from "../../theme/decorSlots";
import { registerSwitchParticipant } from "../../theme/experienceSwitch";
import { portalEngine } from "../portal/portalEngine";
import { portalStore } from "../portal/portalStore";
import { getLayerRoots } from "../overlay/useLayerRoot";
import { PageEffects, type PageEffect } from "./pageEffect";

export let activePageEffects: PageEffects | null = null;
export class ShaderLayer extends Component<DecorSlotProps["ShaderLayer"]> {
  private owner: PageEffects | null = null;
  private pending: PageEffect | null = null;
  private release = () => {};
  componentDidMount() {
    const root = this.props.shell.current, host = getLayerRoots()?.transition;
    if (!root || !host) return;
    const owner = this.owner = activePageEffects = new PageEffects(root, host);
    const offPortal = portalEngine.registerParticipant({ supersede: () => owner.cancel() });
    const offSwitch = registerSwitchParticipant({ freeze: () => owner.cancel() });
    this.release = () => { offPortal(); offSwitch(); owner.dispose(); };
  }
  getSnapshotBeforeUpdate(previous: DecorSlotProps["ShaderLayer"]) {
    if (previous.routeKey === this.props.routeKey || portalStore.getState().phase !== "idle")
      return null;
    if (this.owner?.busy) { this.owner.cancel(); return null; }
    // React retains the snapshot value; keep only a flag there.
    this.pending = this.owner?.begin() ?? null;
    return !!this.pending;
  }
  componentDidUpdate(_: unknown, __: unknown, snapshot: boolean | null) {
    const pending = this.pending; this.pending = null;
    if (snapshot && pending) void pending.reveal().catch(() => pending.dispose());
  }
  componentWillUnmount() {
    this.release();
    if (activePageEffects === this.owner) activePageEffects = null;
  }
  render() { return null; }
}
