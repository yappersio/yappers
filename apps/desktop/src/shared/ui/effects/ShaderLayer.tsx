import { Component } from "react";
import type { DecorSlotProps } from "../../theme/decorSlots";
import { registerSwitchParticipant } from "../../theme/experienceSwitch";
import { portalEngine } from "../portal/portalEngine";
import { portalStore } from "../portal/portalStore";
import { getLayerRoots } from "../overlay/useLayerRoot";
import { PageEffects, type PageEffect } from "./pageEffect";

export let activePageEffects: PageEffects | null = null;
/** The snapshot lifecycle runs before DOM mutation, including the phone's retained route deck. */
export class ShaderLayer extends Component<DecorSlotProps["ShaderLayer"]> {
  private owner: PageEffects | null = null;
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
    return previous.routeKey !== this.props.routeKey && portalStore.getState().phase === "idle"
      ? this.owner?.begin() ?? null : null;
  }
  componentDidUpdate(_: unknown, __: unknown, snapshot: PageEffect | null) {
    if (snapshot) void snapshot.reveal().catch(() => snapshot.dispose());
  }
  componentWillUnmount() {
    this.release();
    if (activePageEffects === this.owner) activePageEffects = null;
  }
  render() { return null; }
}
