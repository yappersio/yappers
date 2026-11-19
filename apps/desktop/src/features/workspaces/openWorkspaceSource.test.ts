import { describe, expect, it, vi } from "vitest";
import { executeOpenWorkspaceSource, workspaceSourceFromCommand, type OpenWorkspaceSourceDependencies } from "./openWorkspaceSource";

function dependencies(): OpenWorkspaceSourceDependencies {
  return { mobile: () => false, currentAccountId: () => "account-a", hydrate: vi.fn(), addWindow: vi.fn(() => "window-one"), activeWorkspaceId: () => "workspace-2", navigate: vi.fn() };
}
describe("explicit source-to-Workspace handoff", () => {
  it("hydrates the exact account, preserves the source and name, and navigates to the active slot", () => {
    const deps = dependencies(), source = { kind: "dm", peerId: "elif" } as const;
    expect(executeOpenWorkspaceSource({ accountId: "account-a", source, title: "  Elif İ  ", locale: "tr" }, deps)).toEqual({ status: "opened", workspaceId: "workspace-2", windowId: "window-one" });
    expect(deps.hydrate).toHaveBeenCalledWith("account-a", "tr");
    expect(deps.addWindow).toHaveBeenCalledWith(source, { title: "  Elif İ  " });
    expect(deps.navigate).toHaveBeenCalledWith("/workspaces/workspace-2", { state: { accountId: "account-a" } });
  });
  it("does nothing on mobile or after an account switch", () => {
    for (const patch of [{ mobile: () => true }, { currentAccountId: () => "account-b" }]) {
      const deps = { ...dependencies(), ...patch };
      expect(executeOpenWorkspaceSource({ accountId: "account-a", source: { kind: "dm", peerId: "elif" } }, deps).status).not.toBe("opened");
      expect(deps.hydrate).not.toHaveBeenCalled(); expect(deps.navigate).not.toHaveBeenCalled();
    }
  });
  it("reports a full workspace without changing the route", () => {
    const deps = { ...dependencies(), addWindow: vi.fn(() => null) };
    expect(executeOpenWorkspaceSource({ accountId: "account-a", source: { kind: "dm", peerId: "elif" } }, deps)).toEqual({ status: "full" });
    expect(deps.navigate).not.toHaveBeenCalled();
  });
  it("opens voice command results as room views, not join commands", () => {
    const source = workspaceSourceFromCommand({ kind: "join-voice", spaceId: "space", channelId: "voice" });
    expect(source).toEqual({ kind: "voice", spaceId: "space", channelId: "voice" });
    const deps = dependencies();
    expect(executeOpenWorkspaceSource({ accountId: "account-a", source: source! }, deps).status).toBe("opened");
    expect(deps.addWindow).toHaveBeenCalledWith(source, {});
  });
  it("limits the alternate command action to source results", () => {
    expect(workspaceSourceFromCommand({ kind: "open-channel", spaceId: "s", channelId: "c" }, "voice")?.kind).toBe("voice");
    expect(workspaceSourceFromCommand({ kind: "open-person", accountId: "peer" })).toEqual({ kind: "dm", peerId: "peer" });
    expect(workspaceSourceFromCommand({ kind: "open-shortcuts" })).toBeNull();
  });
  it("opens no canvas source for an app room this build cannot render", () => {
    expect(workspaceSourceFromCommand({ kind: "open-channel", spaceId: "s", channelId: "c" }, "app")).toBeNull();
    expect(workspaceSourceFromCommand({ kind: "open-channel", spaceId: "s", channelId: "c" }, "text")?.kind).toBe("channel");
  });
});
