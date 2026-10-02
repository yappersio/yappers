import { describe, expect, it, vi } from "vitest";
import type { ContentResourcePolicyInput, ContentResourceSettings } from "../../bridge/backend";
import type { ContentResourceImpact } from "../../bridge/contentResourceBridge";
import { saveContentPolicyDraft } from "./contentPolicySave";
const input: ContentResourcePolicyInput = { binding: { accountId: "a".repeat(64), localDeviceId: "b".repeat(64),
  localDeviceGeneration: 1, sessionId: "1", networkGeneration: "0" }, expectedRevision: 3, enabled: true, paused: false,
  maxDiskBytes: 0, maxContentCount: 0, maxServeConcurrency: 2, maxUploadBytesPerSecond: 100,
  networkCondition: "allow_unknown", batteryCondition: "require_allowed", retentionMs: 0 };
const impact: ContentResourceImpact = { binding: input.binding, policyRevision: 3, capturedAtMs: 1,
  releaseCount: 4, releaseBytes: 1024, remainingCount: 2, remainingBytes: 200 };
function deferred<T>() { let resolve!: (value: T) => void; let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
describe("content policy preview and confirmation", () => {
  it("asks with native counts/bytes and saves exactly the captured draft", async () => {
    const preview = vi.fn(async () => impact), confirm = vi.fn(async () => true);
    const save = vi.fn(async () => ({ binding: input.binding, policyRevision: 4 }) as ContentResourceSettings);
    await saveContentPolicyDraft(input, { current: () => true, preview, confirm, save });
    expect(preview).toHaveBeenCalledExactlyOnceWith(input); expect(confirm).toHaveBeenCalledExactlyOnceWith(impact);
    expect(save).toHaveBeenCalledExactlyOnceWith(input);
  });
  it("saves a zero-release preview without needless confirmation", async () => {
    const confirm = vi.fn(), save = vi.fn(async () => ({}) as ContentResourceSettings);
    await saveContentPolicyDraft(input, { current: () => true, preview: async () => ({ ...impact, releaseCount: 0, releaseBytes: 0 }), confirm, save });
    expect(confirm).not.toHaveBeenCalled(); expect(save).toHaveBeenCalledOnce();
  });
  it.each(["preview", "confirmation", "save"])("drops a late %s after draft/read/account/device/lock invalidation", async (stage) => {
    let current = true;
    const waited = deferred<never>();
    const confirm = vi.fn(async () => stage === "confirmation" ? await waited.promise : true);
    const save = vi.fn(async () => stage === "save" ? await waited.promise : {} as ContentResourceSettings);
    const run = saveContentPolicyDraft(input, { current: () => current,
      preview: async () => stage === "preview" ? await waited.promise : impact, confirm, save });
    await Promise.resolve(); await Promise.resolve(); current = false;
    waited.resolve((stage === "preview" ? impact : stage === "confirmation" ? true : {}) as never);
    expect(await run).toBeNull();
    if (stage !== "save") expect(save).not.toHaveBeenCalled();
    if (stage === "preview") expect(confirm).not.toHaveBeenCalled();
  });
  it("does not save when preview CAS fails or the confirmation is cancelled", async () => {
    const save = vi.fn(), confirm = vi.fn(async () => false);
    await expect(saveContentPolicyDraft(input, { current: () => true, preview: async () => { throw { code: "content_resource_policy_stale" }; }, confirm, save })).rejects.toEqual({ code: "content_resource_policy_stale" });
    expect(confirm).not.toHaveBeenCalled();
    expect(await saveContentPolicyDraft(input, { current: () => true, preview: async () => impact, confirm, save })).toBeNull();
    expect(save).not.toHaveBeenCalled();
  });
});
