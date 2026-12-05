import { afterEach, describe, expect, it } from "vitest";

import { clearOutage, connectivityNotice, connectivityStore, setOsOnline } from "./connectivityModel";

describe("connectivityNotice", () => {
  it("shows nothing while online and never offline", () => {
    expect(connectivityNotice({ online: true, hadOffline: false, network: "ready" })).toBeNull();
    expect(connectivityNotice({ online: true, hadOffline: false, network: "starting" })).toBeNull();
  });
  it("shows the offline notice whatever the service says", () => {
    expect(connectivityNotice({ online: false, hadOffline: true, network: "ready" })).toBe("offline");
    expect(connectivityNotice({ online: false, hadOffline: false, network: null })).toBe("offline");
  });
  it("shows reconnecting until the service is ready, then back online", () => {
    expect(connectivityNotice({ online: true, hadOffline: true, network: "starting" })).toBe("reconnecting");
    expect(connectivityNotice({ online: true, hadOffline: true, network: "error" })).toBe("reconnecting");
    expect(connectivityNotice({ online: true, hadOffline: true, network: "ready" })).toBe("back");
  });
});

describe("connectivityStore", () => {
  afterEach(() => connectivityStore.setState({ online: true, hadOffline: false }));
  it("remembers an outage until it is cleared", () => {
    setOsOnline(false);
    setOsOnline(true);
    expect(connectivityStore.getState()).toEqual({ online: true, hadOffline: true });
    clearOutage();
    expect(connectivityStore.getState().hadOffline).toBe(false);
  });
});
