import { describe, expect, it, vi } from "vitest";

import type { AppSnapshot } from "../../bridge/backend";

import type { MemberFriendRequestResult } from "./memberRelation";
import {
  createVoiceFriendRequests,
  type VoiceFriendRequest,
  type VoiceFriendRequestDependencies,
} from "./voiceFriendRequests";

const SPACE_ID = "1".repeat(64);
const MERT = "5".repeat(64);
const LENA = "6".repeat(64);
const DELIVERED: MemberFriendRequestResult = { errorCode: null, notice: null };

function deferred<Value>() {
  let resolve!: (value: Value) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<Value>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

async function flush() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

function harness() {
  const answers: Array<ReturnType<typeof deferred<MemberFriendRequestResult>>> = [];
  const request = vi.fn(
    (
      _spaceId: string,
      _accountId: string,
      _localName: string | null,
      _onSnapshot: (snapshot: AppSnapshot) => void,
    ) => {
      const answer = deferred<MemberFriendRequestResult>();
      answers.push(answer);
      return answer.promise;
    },
  );
  const announce = vi.fn();
  const warn = vi.fn();
  const dependencies: VoiceFriendRequestDependencies = { request, announce, warn };
  return { requests: createVoiceFriendRequests(dependencies), request, announce, warn, answers };
}

function friendRequest(accountId: string, name: string): VoiceFriendRequest {
  return {
    spaceId: SPACE_ID,
    accountId,
    name,
    localName: "Deniz",
    onSnapshot: () => {},
    text: {
      sent: (who) => `sent to ${who}`,
      failed: (who) => `failed for ${who}`,
      error: (code) => `because ${code}`,
      notice: (kind) => ({ title: `${kind} title`, description: `${kind} detail` }),
    },
  };
}

describe("Add friend from a voice participant's menu", () => {
  it("sends the request as the reader and says so when it was sent", async () => {
    const { requests, request, announce, warn, answers } = harness();
    const sending = requests.send(friendRequest(MERT, "Mert"));
    expect(request).toHaveBeenCalledWith(SPACE_ID, MERT, "Deniz", expect.any(Function));
    expect(requests.store.getState().sending.has(MERT)).toBe(true);

    answers[0]?.resolve(DELIVERED);
    await sending;
    expect(requests.store.getState().sending.has(MERT)).toBe(false);
    expect(announce).toHaveBeenCalledWith("sent to Mert");
    expect(warn).not.toHaveBeenCalled();
  });

  it("meets a second choice of Add friend, while the first is on its way, with no second request", async () => {
    const { requests, request, answers } = harness();
    const first = requests.send(friendRequest(MERT, "Mert"));
    const second = requests.send(friendRequest(MERT, "Mert"));
    await second;
    expect(request).toHaveBeenCalledTimes(1);

    answers[0]?.resolve(DELIVERED);
    await first;
    expect(requests.store.getState().sending.size).toBe(0);
  });

  it("can be asked again once the answer came", async () => {
    const { requests, request, answers } = harness();
    const first = requests.send(friendRequest(MERT, "Mert"));
    answers[0]?.resolve({ errorCode: "friend_request_unreachable", notice: null });
    await first;
    const second = requests.send(friendRequest(MERT, "Mert"));
    expect(request).toHaveBeenCalledTimes(2);
    answers[1]?.resolve(DELIVERED);
    await second;
  });

  it("raises a refusal as a warning with the reason, since the menu is gone by then", async () => {
    const { requests, announce, warn, answers } = harness();
    const sending = requests.send(friendRequest(MERT, "Mert"));
    answers[0]?.resolve({ errorCode: "profile_required_for_friend_request", notice: null });
    await sending;
    expect(announce).not.toHaveBeenCalled();
    expect(warn).toHaveBeenCalledWith({
      title: "failed for Mert",
      description: "because profile_required_for_friend_request",
      dedupeKey: `voice-friend-request:${MERT}`,
    });
    expect(requests.store.getState().sending.size).toBe(0);
  });

  it("keeps each person's request apart", async () => {
    const { requests, request, answers } = harness();
    const mert = requests.send(friendRequest(MERT, "Mert"));
    const lena = requests.send(friendRequest(LENA, "Lena"));
    expect(request).toHaveBeenCalledTimes(2);
    expect([...requests.store.getState().sending].sort()).toEqual([MERT, LENA].sort());

    answers[1]?.resolve(DELIVERED);
    await lena;
    expect(requests.store.getState().sending.has(MERT)).toBe(true);
    expect(requests.store.getState().sending.has(LENA)).toBe(false);
    answers[0]?.resolve(DELIVERED);
    await mert;
  });

  it("stops saying a request is on its way when the request itself fails unexpectedly", async () => {
    const { requests, answers } = harness();
    const sending = requests.send(friendRequest(MERT, "Mert"));
    answers[0]?.reject(new Error("gone"));
    await expect(sending).rejects.toThrow("gone");
    await flush();
    expect(requests.store.getState().sending.has(MERT)).toBe(false);
  });
});
