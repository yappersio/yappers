import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { access, mkdir, rm } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { chromium } from "playwright-core";

import {
  assertBytesAbsentFromDirectory,
  createRuntimeRoot,
  launchDesktopClient,
  launchDesktopClients,
  prepareRuntimeClients,
  removeRuntimeRoot,
  stopDesktopClient,
  writeSanitizedEvidence,
} from "./runtime/harness.mjs";
import {
  captureLinuxVaultBaseline,
  restoreLinuxVaultBaseline,
} from "./runtime/linux-vault.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(here, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const targetRoot = path.join(repoRoot, "target");
const artifacts = path.join(targetRoot, "desktop-spaces-runtime-smoke");
const evidenceFile = path.join(artifacts, "evidence.json");
const desktopExecutable =
  process.env.HUB_DESKTOP_EXE ??
  (process.platform === "win32"
    ? path.join(targetRoot, "release", "hub-desktop.exe")
    : path.join(targetRoot, "debug", "hub-desktop"));
const startupTimeoutMs = 60_000;
const workflowTimeoutMs = parseWorkflowTimeout(process.env.HUB_SPACES_WORKFLOW_TIMEOUT_MS);
const clientIds = ["owner-a1", "owner-a2", "member-b1", "member-c1", "invitee-d1"];

class SecretRegistry {
  #records = [];

  add(value, ephemeral) {
    assert.equal(typeof value, "string");
    assert.ok(value.length > 0, "secret registry rejected empty value");
    this.#records.push({ value, ephemeral });
  }

  values() {
    const values = [...new Set(this.#records.map(({ value }) => value))];
    return values.length > 0 ? values : ["runtime-secret-registry-empty-probe"];
  }

  ephemeralValues() {
    return [...new Set(this.#records.filter(({ ephemeral }) => ephemeral).map(({ value }) => value))];
  }

  clear() {
    for (const record of this.#records) record.value = "";
    this.#records.length = 0;
  }
}

assert.equal(path.dirname(artifacts), targetRoot, "evidence path escaped repository target");
await access(desktopExecutable);
await rm(artifacts, { recursive: true, force: true });
await mkdir(artifacts, { recursive: true });

const linuxVaultBaseline = await captureLinuxVaultBaseline();
const runtimeOwner = await createRuntimeRoot("hub-spaces-runtime-");
const clients = await prepareRuntimeClients(runtimeOwner, clientIds);
const clientById = new Map(clients.map((client) => [client.clientId, client]));
const apps = new Map();
const accounts = new Map();
const secrets = new SecretRegistry();
const evidence = { clients: [], processes: { count: 0, digest: null }, steps: [], complete: false };
let primaryFailure = null;

try {
  for (const app of await launchDesktopClients({
    clients,
    executable: desktopExecutable,
    chromium,
    startupTimeoutMs,
  })) {
    apps.set(app.client.clientId, app);
  }
  const ownedPids = [...apps.values()].map((current) => current.appPid);
  assert.ok(ownedPids.every((pid) => Number.isInteger(pid) && pid > 0));
  assert.equal(new Set(ownedPids).size, ownedPids.length, "owned process ids are not unique");
  evidence.processes = { count: ownedPids.length, digest: digest([...ownedPids].sort((a, b) => a - b)) };
  const created = await Promise.all([
    createReadyAccount(app("owner-a1"), "Owner A", secrets),
    createReadyAccount(app("member-b1"), "Member B", secrets),
    createReadyAccount(app("member-c1"), "Member C", secrets),
    createReadyAccount(app("invitee-d1"), "Invitee D", secrets),
  ]);
  for (const [clientId, account] of [
    ["owner-a1", created[0]],
    ["member-b1", created[1]],
    ["member-c1", created[2]],
    ["invitee-d1", created[3]],
  ]) {
    accounts.set(clientId, account);
  }
  await Promise.all(
    ["owner-a1", "member-b1", "member-c1", "invitee-d1"].map((clientId) =>
      waitForNetworkReady(app(clientId), clientId),
    ),
  );

  const paired = await pairOwnerDevice(
    app("owner-a1"),
    app("owner-a2"),
    account("owner-a1"),
    secrets,
  );
  accounts.set("owner-a2", paired);
  await waitForNetworkReady(app("owner-a2"), "owner-a2");
  step("setup", "pair", "ready", { accountId: paired.accountId, deviceId: paired.deviceId });

  for (const targetId of ["member-b1", "member-c1", "invitee-d1"]) {
    await connectAccounts(app("owner-a1"), app(targetId), account("owner-a1"), account(targetId), secrets);
    await assertNetworkStable(app("owner-a1"), `owner-a1 after connecting ${targetId}`);
  }

  const createdSpace = await invoke(app("owner-a1"), "create_space", {
    name: "Runtime Space",
    visibility: "unlisted",
  });
  assertMutationWrite(createdSpace, "inserted");
  const spaceId = createdSpace.spaceId;
  const defaultChannel = await invoke(app("owner-a1"), "create_space_channel", {
    spaceId,
    name: "general",
    topic: "runtime",
    position: 0,
  });
  assertMutationWrite(defaultChannel, "inserted", createdSpace.roomRevision);
  const channelId = defaultChannel.channel.channelId;
  step("setup", "create", "passed", { roomId: spaceId });
  step("setup", "create_channel", "passed", { roomId: spaceId, channelId });

  await waitForSpaceReady(app("owner-a2"), spaceId, "paired owner device");
  await waitForConvergence(
    [app("owner-a1"), app("owner-a2")],
    spaceId,
    channelId,
    "paired owner initial convergence",
  );
  step("setup", "sync", "converged", { roomId: spaceId, channelId });

  for (const targetId of ["member-b1", "member-c1"]) {
    await joinSpace({
      owner: app("owner-a1"),
      target: app(targetId),
      ownerAccount: account("owner-a1"),
      targetAccount: account(targetId),
      spaceId,
    });
    step("online", "approve", "ready", {
      roomId: spaceId,
      accountId: account(targetId).accountId,
    });
  }

  await waitForConvergence(memberApps(), spaceId, channelId, "initial joined convergence");
  step("online", "sync", "converged", { roomId: spaceId, channelId });

  const beforeLiveChannel = await spaceDetail(app("owner-a1"), spaceId);
  const liveChannel = await invoke(app("owner-a1"), "create_space_channel", {
    spaceId,
    name: "field-notes",
    topic: "live-metadata",
    position: 1,
  });
  assertMutationWrite(liveChannel, "inserted", beforeLiveChannel.space.revision);
  const liveChannelId = liveChannel.channel.channelId;
  await waitForConvergence(memberApps(), spaceId, channelId, "live channel create convergence");
  step("online", "create_channel", "converged", { roomId: spaceId, channelId: liveChannelId });

  await updateSpaceChannel(app("owner-a1"), spaceId, channelId, {
    name: null,
    topic: { kind: "unchanged" },
    position: 1,
  });
  await updateSpaceChannel(app("owner-a1"), spaceId, liveChannelId, {
    name: "operations",
    topic: { kind: "unchanged" },
    position: 0,
  });
  const liveMetadata = await waitForConvergence(
    memberApps(),
    spaceId,
    channelId,
    "live channel rename and reorder convergence",
  );
  assert.deepEqual(
    liveMetadata.channels.map(({ channelId: id, name, position }) => ({ id, name, position })),
    [
      { id: liveChannelId, name: "operations", position: 0 },
      { id: channelId, name: "general", position: 1 },
    ],
    "accepted channel product order did not converge",
  );
  step("online", "update_channel", "converged", { roomId: spaceId, channelId: liveChannelId });

  const ownerMessage = await sendMessage(app("owner-a1"), spaceId, channelId, "live-owner");
  await waitForConvergence(
    memberApps(),
    spaceId,
    channelId,
    "first active segment convergence",
  );
  await sendMessage(app("member-b1"), spaceId, channelId, "live-member-b");
  await sendMessage(app("owner-a2"), spaceId, channelId, "live-owner-paired");
  await waitForConvergence(memberApps(), spaceId, channelId, "live message convergence");
  step("online", "send_message", "converged", {
    roomId: spaceId,
    channelId,
    messageId: ownerMessage.messageId,
  });

  await stopClient("member-c1");
  const beforeOfflineMutation = await waitForReadableSpaceDetail(
    app("owner-a1"),
    spaceId,
    "offline mutation",
  );
  const archivedLiveChannel = await invoke(app("owner-a1"), "archive_space_channel", {
    spaceId,
    channelId: liveChannelId,
    expectedRoomRevision: beforeOfflineMutation.space.revision,
  });
  assertMutationWrite(archivedLiveChannel, "inserted", beforeOfflineMutation.space.revision);
  const offlineChannelUpdate = await invoke(app("owner-a1"), "update_space_channel", {
    spaceId,
    channelId,
    expectedRoomRevision: archivedLiveChannel.roomRevision,
    name: null,
    topic: { kind: "set", value: "offline-catch-up" },
    position: 0,
  });
  assertMutationWrite(offlineChannelUpdate, "inserted", archivedLiveChannel.roomRevision);
  const offlineMessage = await sendMessage(
    app("owner-a1"),
    spaceId,
    channelId,
    "offline-member-c",
  );
  step("offline", "update_channel", "passed", { roomId: spaceId, channelId });
  step("offline", "archive_channel", "passed", { roomId: spaceId, channelId: liveChannelId });
  step("offline", "send_message", "passed", {
    roomId: spaceId,
    channelId,
    messageId: offlineMessage.messageId,
  });

  await relaunchClient("member-c1");
  await assertReadyIdentity("member-c1");
  await waitForNetworkReady(app("member-c1"), "member-c1 reconnect");
  await waitForSpaceReady(app("member-c1"), spaceId, "member-c1 reconnect");
  const caughtUp = await waitForConvergence(
    memberApps(),
    spaceId,
    channelId,
    "offline catch-up convergence",
  );
  assert.equal(
    caughtUp.channels.some((channel) => channel.channelId === liveChannelId),
    false,
    "offline client retained archived channel",
  );
  step("reconnect", "sync", "converged", { roomId: spaceId, channelId });

  await stopClients([...apps.keys()]);
  for (const clientId of clientIds) await relaunchClient(clientId);
  await Promise.all(clientIds.map(assertReadyIdentity));
  await Promise.all(clientIds.map((clientId) => waitForNetworkReady(app(clientId), `${clientId} restart`)));
  await Promise.all(
    ["owner-a1", "owner-a2", "member-b1", "member-c1"].map((clientId) =>
      waitForSpaceReady(app(clientId), spaceId, `${clientId} restart`),
    ),
  );
  await waitForConvergence(memberApps(), spaceId, channelId, "all-client restart convergence");
  step("restart", "restart", "converged", { roomId: spaceId, channelId });

  await assertAllowedAction(
    app("owner-a1"),
    spaceId,
    channelId,
    ownerMessage.messageId,
    "edit",
  );
  await applyAction(app("owner-a1"), spaceId, channelId, ownerMessage.messageId, {
    kind: "edit",
    text: "live-owner-edited",
    mentionedAccountIds: [],
  });
  const editedState = await waitForConvergence(
    memberApps(),
    spaceId,
    channelId,
    "edit convergence",
  );
  const editedMessage = findMessage(editedState, ownerMessage.messageId);
  assert.equal(editedMessage.text, "live-owner-edited", "edited text did not converge");
  assert.equal(editedMessage.edited, true, "edit marker did not converge");
  assert.equal(editedMessage.deleted, false, "edit unexpectedly deleted message");
  step("online", "edit_message", "converged", {
    roomId: spaceId,
    channelId,
    messageId: ownerMessage.messageId,
  });

  await assertAllowedAction(
    app("member-b1"),
    spaceId,
    channelId,
    ownerMessage.messageId,
    "add_reaction",
  );
  await applyAction(app("member-b1"), spaceId, channelId, ownerMessage.messageId, {
    kind: "add_reaction",
    reaction: "+1",
  });
  const reactedState = await waitForConvergence(
    memberApps(),
    spaceId,
    channelId,
    "reaction convergence",
  );
  assert.deepEqual(
    findMessage(reactedState, ownerMessage.messageId).reactions,
    [{ accountId: account("member-b1").accountId, reaction: "+1" }],
    "reaction actor/value did not converge",
  );
  step("online", "react", "converged", {
    roomId: spaceId,
    channelId,
    messageId: ownerMessage.messageId,
  });

  await assertAllowedAction(
    app("owner-a1"),
    spaceId,
    channelId,
    ownerMessage.messageId,
    "pin",
  );
  await applyAction(app("owner-a1"), spaceId, channelId, ownerMessage.messageId, { kind: "pin" });
  const pinnedState = await waitForConvergence(
    memberApps(),
    spaceId,
    channelId,
    "pin convergence",
  );
  assert.equal(
    findMessage(pinnedState, ownerMessage.messageId).pinned,
    true,
    "pin state did not converge",
  );
  step("online", "pin", "converged", {
    roomId: spaceId,
    channelId,
    messageId: ownerMessage.messageId,
  });

  const deletedMessage = await sendMessage(
    app("owner-a1"),
    spaceId,
    channelId,
    "delete-candidate",
  );
  await waitForConvergence(memberApps(), spaceId, channelId, "delete candidate convergence");
  await assertAllowedAction(
    app("owner-a1"),
    spaceId,
    channelId,
    deletedMessage.messageId,
    "delete",
  );
  await applyAction(app("owner-a1"), spaceId, channelId, deletedMessage.messageId, {
    kind: "delete",
  });
  const deletedState = await waitForConvergence(
    memberApps(),
    spaceId,
    channelId,
    "delete convergence",
  );
  const tombstone = findMessage(deletedState, deletedMessage.messageId);
  assert.equal(tombstone.deleted, true, "delete tombstone did not converge");
  assert.equal(tombstone.text, null, "delete tombstone retained message text");
  assert.deepEqual(tombstone.mentionedAccountIds, [], "delete tombstone retained mentions");
  assert.deepEqual(tombstone.reactions, [], "delete tombstone retained reactions");
  step("online", "delete_message", "converged", {
    roomId: spaceId,
    channelId,
    messageId: deletedMessage.messageId,
  });

  const dInvite = await inviteMember(
    app("owner-a1"),
    app("invitee-d1"),
    account("owner-a1"),
    account("invitee-d1"),
    spaceId,
  );
  const { response: revokedInvite, roomRevision: beforeRevokeRevision } =
    await invokeFreshRoomMutation(
      app("owner-a1"),
      spaceId,
      "Space invite revoke",
      "revoke_space_invite",
      { targetAccountId: account("invitee-d1").accountId },
    );
  assertMutationWrite(revokedInvite, "inserted", beforeRevokeRevision);
  await waitForOutgoingInvite(
    app("owner-a1"),
    spaceId,
    account("invitee-d1").accountId,
    "revoked",
  );
  const staleAcceptance = await captureInvoke(app("invitee-d1"), "accept_space_invite", {
    spaceId,
    inviteOperationId: dInvite.inviteOperationId,
  });
  if (staleAcceptance.ok) {
    assert.ok(
      ["inserted", "already_accepted"].includes(staleAcceptance.value.write),
      "stale invite acceptance returned unexpected write",
    );
    let lastJoinDeliveryState = null;
    try {
      await poll("revoked invite join request did not settle", async () => {
        const incoming = await findIncomingInvite(
          app("invitee-d1"),
          spaceId,
          account("owner-a1").accountId,
        );
        lastJoinDeliveryState = incoming?.joinDeliveryState ?? null;
        return ["received", "retired"].includes(lastJoinDeliveryState) ? incoming : null;
      });
    } catch (error) {
      const network = await captureInvoke(app("invitee-d1"), "get_space_network_diagnostic");
      throw new Error(
        `revoked invite join request did not settle; state=${lastJoinDeliveryState}; delivery=${JSON.stringify(diagnosticValue(network)?.delivery ?? null)}; ${String(error)}`,
      );
    }
    const authority = await waitForReadableSpaceDetail(
      app("owner-a1"),
      spaceId,
      "Revoked invite authority check",
    );
    await expectCommandErrorOneOf(app("owner-a1"), "approve_space_join_request", {
      spaceId,
      requesterAccountId: account("invitee-d1").accountId,
      requestNonce: staleAcceptance.value.requestNonce,
      expectedRoomRevision: authority.space.revision,
    }, ["space_invite_inactive", "space_join_request_not_found"]);
  } else {
    assert.equal(
      errorCode(staleAcceptance.error),
      "space_invite_inactive",
      "revoked invite failed with wrong authority code",
    );
  }
  await poll("revoked invitee appeared in owner membership roster", async () => {
    const roster = await invoke(app("owner-a1"), "get_space_members", {
      spaceId,
      cursor: null,
      limit: 100,
    });
    return roster.members.every(
      (member) => member.accountId !== account("invitee-d1").accountId,
    )
      ? roster
      : null;
  });
  await waitForSpaceAccessDenied(app("invitee-d1"), spaceId, "revoked invitee");
  await expectCommandErrorOneOf(app("invitee-d1"), "send_space_message", {
    spaceId,
    channelId,
    text: "revoked-invite-denial-probe",
    mentionedAccountIds: [],
    attachmentSelectionToken: null,
  }, ["space_access_denied", "space_not_found"]);
  step("online", "revoke_invite", "passed", {
    roomId: spaceId,
    accountId: account("invitee-d1").accountId,
  });

  await changeGovernance(app("owner-a1"), spaceId, {
    kind: "remove",
    targetAccountId: account("member-b1").accountId,
  });
  await waitForSpaceAccessDenied(app("member-b1"), spaceId, "removed member");
  await expectCommandErrorOneOf(app("member-b1"), "send_space_message", {
    spaceId,
    channelId,
    text: "removed-denial-probe",
    mentionedAccountIds: [],
    attachmentSelectionToken: null,
  }, ["space_access_denied", "space_not_found"]);
  await waitForConvergence(
    [app("owner-a1"), app("owner-a2"), app("member-c1")],
    spaceId,
    channelId,
    "post-removal convergence",
  );
  step("online", "remove_member", "denied", {
    roomId: spaceId,
    accountId: account("member-b1").accountId,
  });

  await changeGovernance(app("owner-a1"), spaceId, {
    kind: "ban",
    targetAccountId: account("member-c1").accountId,
  });
  await waitForSpaceAccessDenied(app("member-c1"), spaceId, "banned member");
  await expectCommandErrorOneOf(app("member-c1"), "send_space_message", {
    spaceId,
    channelId,
    text: "banned-denial-probe",
    mentionedAccountIds: [],
    attachmentSelectionToken: null,
  }, ["space_access_denied", "space_not_found"]);
  await waitForConvergence(
    [app("owner-a1"), app("owner-a2")],
    spaceId,
    channelId,
    "paired-owner terminal convergence",
  );
  step("online", "ban_member", "denied", {
    roomId: spaceId,
    accountId: account("member-c1").accountId,
  });

  await assertNoPageErrors();
  await assertEphemeralSecretsAbsentFromPages();
  const terminal = await canonicalState(app("owner-a1"), spaceId, channelId);
  evidence.steps.push({
    phase: "teardown",
    action: "sync",
    status: "passed",
    roomId: spaceId,
    channelId,
    digest: digest(terminal),
    count: terminal.messages.length,
  });
  evidence.complete = true;
} catch (error) {
  primaryFailure = error;
  const diagnosticResults = await Promise.allSettled(
    [...apps.entries()].map(async ([clientId, current]) => {
      const [accountSyncResult, networkResult] = await Promise.all([
        captureInvoke(current, "get_account_sync_diagnostic"),
        captureInvoke(current, "get_space_network_diagnostic"),
      ]);
      return {
        clientId,
        digest: digest(JSON.stringify({
          accountSync: diagnosticValue(accountSyncResult),
          network: diagnosticValue(networkResult),
        })),
      };
    }),
  );
  evidence.failureDiagnostics = diagnosticResults.map((result, index) =>
    result.status === "fulfilled"
      ? result.value
      : {
          clientId: [...apps.keys()][index],
          digest: digest("diagnostic-unavailable"),
        },
  );
  evidence.steps.push({
    phase: "teardown",
    action: "sync",
    status: "failed",
    digest: digest(String(error)),
  });
}

evidence.clients = clients.map((client) => ({
  clientId: client.clientId,
  accountId: accounts.get(client.clientId)?.accountId ?? null,
  deviceId: accounts.get(client.clientId)?.deviceId ?? null,
  launches: client.launches,
}));

const finalizationFailures = [];
try {
  await stopClients([...apps.keys()]);
} catch (error) {
  finalizationFailures.push(error);
}
if (primaryFailure === null && finalizationFailures.length === 0) {
  try {
    await assertEphemeralSecretsAbsentFromRuntime();
  } catch (error) {
    finalizationFailures.push(error);
  }
}
try {
  await writeSanitizedEvidence(evidenceFile, evidence, {
    secretValues: secrets.values(),
  });
} catch (error) {
  finalizationFailures.push(error);
}
try {
  await restoreLinuxVaultBaseline(
    linuxVaultBaseline,
    clients.map((client) => client.dataDir),
  );
} catch (error) {
  finalizationFailures.push(error);
}
try {
  await removeRuntimeRoot(runtimeOwner);
} catch (error) {
  finalizationFailures.push(error);
}
secrets.clear();

if (primaryFailure !== null || finalizationFailures.length > 0) {
  throw new AggregateError(
    [primaryFailure, ...finalizationFailures].filter((error) => error !== null),
    "Spaces runtime acceptance failed",
  );
}
process.stdout.write(`Spaces runtime acceptance passed; evidence: ${evidenceFile}\n`);

function app(clientId) {
  const current = apps.get(clientId);
  assert.ok(current, `client ${clientId} is not running`);
  return current;
}

function account(clientId) {
  const current = accounts.get(clientId);
  assert.ok(current, `client ${clientId} has no recorded account`);
  return current;
}

function memberApps() {
  return [app("owner-a1"), app("owner-a2"), app("member-b1"), app("member-c1")];
}

async function createReadyAccount(current, displayName, registry) {
  const response = await invoke(current, "create_account");
  const phrase = response.backupWords;
  assert.match(phrase, /^\S+(?:\s+\S+){11,}$/u, "account backup phrase is invalid");
  registry.add(phrase, true);
  const words = phrase.trim().split(/\s+/u);
  const verificationWords = response.verificationPositions.map((position) => {
    assert.ok(Number.isInteger(position) && position >= 0 && position < words.length);
    return words[position];
  });
  response.backupWords = "";
  const confirmed = await invoke(current, "confirm_account_backup", { verificationWords });
  verificationWords.fill("");
  words.fill("");
  assert.equal(confirmed.account.state, "ready");
  await invoke(current, "update_profile", { displayName, about: "", status: "" });
  return waitForReadyIdentity(current, confirmed.account.accountId, displayName);
}

async function pairOwnerDevice(owner, joiner, ownerAccount, registry) {
  const started = await invoke(joiner, "start_device_pairing");
  assert.equal(started.account.state, "uninitialized");
  assert.equal(started.account.pairing?.state, "waiting");
  let pairingCode = started.account.pairing.pairing_code;
  registry.add(pairingCode, true);
  await invoke(owner, "approve_pairing", { pairingCode });
  started.account.pairing.pairing_code = "";
  pairingCode = "";
  const paired = await poll("paired owner device did not become ready", async () => {
    const current = await snapshot(joiner);
    return current.account.state === "ready" ? current.account : null;
  });
  assert.equal(paired.accountId, ownerAccount.accountId, "paired device changed account identity");
  assert.notEqual(paired.deviceId, ownerAccount.deviceId, "paired device reused device identity");
  return paired;
}

async function connectAccounts(owner, target, ownerAccount, targetAccount, registry) {
  const prepared = await invoke(target, "prepare_friend_invite");
  assert.equal(prepared.account.state, "ready");
  let friendInvite = prepared.account.friendInvite;
  assert.equal(typeof friendInvite, "string");
  registry.add(friendInvite, true);
  const requested = await invoke(owner, "request_friend", {
    friendInvite,
    displayName: ownerAccount.profile?.displayName ?? "Owner A",
  });
  await assertFriendNetworkRefresh(owner, requested, `request ${targetAccount.accountId}`);
  prepared.account.friendInvite = null;
  friendInvite = "";
  await poll("target did not receive friend request", async () => {
    const current = await snapshot(target);
    if (current.account.state !== "ready") return null;
    const contact = current.account.contacts.find(
      (item) => item.accountId === ownerAccount.accountId && item.requestId === requested.requestId,
    );
    return contact?.state === "pending" ? contact : null;
  });
  const accepted = await invoke(target, "accept_contact", { requestId: requested.requestId });
  await assertFriendNetworkRefresh(target, accepted, `accept ${ownerAccount.accountId}`);
  await Promise.all([
    waitForContact(owner, targetAccount.accountId, "accepted"),
    waitForContact(target, ownerAccount.accountId, "accepted"),
  ]);
}

async function assertFriendNetworkRefresh(current, response, label) {
  if (!response.networkRefreshFailed) return;
  const diagnostic = await captureInvoke(current, "get_space_network_diagnostic");
  throw new Error(
    `${label} stopped account network; diagnostic=${JSON.stringify(
      diagnostic.ok ? diagnostic.value : { error: errorCode(diagnostic.error) },
    )}`,
  );
}

async function assertNetworkStable(current, label) {
  const deadline = Date.now() + 3_000;
  while (Date.now() < deadline) {
    const currentSnapshot = await snapshot(current);
    if (!["ready", "starting"].includes(currentSnapshot.backend.network.state)) {
      const diagnostic = await captureInvoke(current, "get_space_network_diagnostic");
      throw new Error(
        `${label} became ${currentSnapshot.backend.network.state}; diagnostic=${JSON.stringify(
          diagnostic.ok ? diagnostic.value : { error: errorCode(diagnostic.error) },
        )}`,
      );
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
}

async function inviteMember(owner, target, ownerAccount, targetAccount, spaceId) {
  const { response: invited, roomRevision } = await invokeFreshRoomMutation(
    owner,
    spaceId,
    "Space invite",
    "invite_space_member",
    { targetAccountId: targetAccount.accountId },
  );
  assertMutationWrite(invited, "inserted", roomRevision);
  const incoming = await waitForAcceptableIncomingInvite(
    target,
    spaceId,
    ownerAccount.accountId,
    targetAccount.accountId,
  );
  step("online", "invite", "passed", { roomId: spaceId, accountId: targetAccount.accountId });
  return incoming;
}

async function joinSpace({ owner, target, ownerAccount, targetAccount, spaceId }) {
  const incoming = await inviteMember(owner, target, ownerAccount, targetAccount, spaceId);
  const accepted = await invoke(target, "accept_space_invite", {
    spaceId,
    inviteOperationId: incoming.inviteOperationId,
  });
  assert.ok(["inserted", "already_accepted"].includes(accepted.write));
  step("online", "accept", "passed", { roomId: spaceId, accountId: targetAccount.accountId });
  const { approved, roomRevision } = await approvePendingJoinRequest(
    owner,
    spaceId,
    targetAccount.accountId,
  );
  assert.ok(["inserted", "already_approved"].includes(approved.write));
  assertRevisionAdvanced(approved.roomRevision, roomRevision);
  try {
    await waitForJoinedMembership(target, spaceId, target.client.clientId);
  } catch (error) {
    const [
      provider,
      outgoing,
      requests,
      targetActivity,
      ownerActivity,
      ownerNetwork,
      targetNetwork,
      ownerAccountSync,
      targetAccountSync,
    ] = await Promise.all([
      spaceDetail(owner, spaceId),
      invoke(owner, "get_outgoing_space_invites_page", { cursor: null, limit: 32 }),
      invoke(owner, "get_space_join_requests", { spaceId, cursor: null, limit: 32 }),
      invoke(target, "get_recent_activity"),
      invoke(owner, "get_recent_activity"),
      captureInvoke(owner, "get_space_network_diagnostic"),
      captureInvoke(target, "get_space_network_diagnostic"),
      captureInvoke(owner, "get_account_sync_diagnostic"),
      captureInvoke(target, "get_account_sync_diagnostic"),
    ]);
    const outgoingInvite = outgoing.records.find(
      (record) => record.targetAccountId === targetAccount.accountId,
    );
    const request = requests.records.find(
      (record) => record.requesterAccountId === targetAccount.accountId,
    );
    throw new Error(
      `${String(error)}; provider=${JSON.stringify({
        revision: provider.space.revision,
        syncState: provider.space.syncState,
        outgoingInvite: outgoingInvite === undefined
          ? null
          : {
              inviteState: outgoingInvite.inviteState,
              inviteDeliveryState: outgoingInvite.inviteDeliveryState,
            },
        joinRequestState: request?.state ?? null,
        targetRoomControlActivity: roomControlActivity(targetActivity),
        ownerRoomControlActivity: roomControlActivity(ownerActivity),
        ownerNetwork: diagnosticValue(ownerNetwork),
        targetNetwork: diagnosticValue(targetNetwork),
        ownerAccountSync: diagnosticValue(ownerAccountSync),
        targetAccountSync: diagnosticValue(targetAccountSync),
      })}`,
    );
  }
}

async function approvePendingJoinRequest(owner, spaceId, requesterAccountId) {
  for (let attempt = 0; attempt < 4; attempt += 1) {
    const joinRequest = await poll("owner did not receive Space join request", async () => {
      const page = await invoke(owner, "get_space_join_requests", {
        spaceId,
        cursor: null,
        limit: 32,
      });
      const request = page.records.find(
        (record) => record.requesterAccountId === requesterAccountId && record.state === "pending",
      );
      return request ? { request, roomRevision: page.spaceRevision } : null;
    });
    const result = await captureInvoke(owner, "approve_space_join_request", {
      spaceId,
      requesterAccountId,
      requestNonce: joinRequest.request.requestNonce,
      expectedRoomRevision: joinRequest.roomRevision,
    });
    if (result.ok) return { approved: result.value, roomRevision: joinRequest.roomRevision };
    if (errorCode(result.error) !== "space_stale_revision") {
      throw new Error(
        `approve_space_join_request failed with backend code ${errorCode(result.error)}`,
      );
    }
  }
  throw new Error("approve_space_join_request exhausted bounded stale-revision retries");
}

function diagnosticValue(result) {
  return result.ok ? result.value : { error: errorCode(result.error) };
}

function roomControlActivity(activity) {
  return activity.items
    .filter((item) => item.contentType.startsWith("application/vnd.iroh-hub.room-"))
    .map(({ contentType, direction, state, localDelivery }) => ({
      contentType,
      direction,
      state,
      localDelivery,
    }));
}

async function waitForAcceptableIncomingInvite(
  current,
  spaceId,
  inviterAccountId,
  targetAccountId,
) {
  return poll("incoming Space invite did not become acceptable", async () => {
    const incoming = await findIncomingInvite(current, spaceId, inviterAccountId);
    if (incoming === null) return null;
    assert.equal(incoming.targetAccountId, targetAccountId, "incoming invite target changed");
    assert.equal(
      incoming.inviteState,
      "unavailable",
      "fresh recipient unexpectedly had room authority",
    );
    assert.equal(incoming.joinDeliveryState, "not_started");
    assert.equal(incoming.membershipState, "unavailable");
    assert.deepEqual(incoming.allowedActions, ["accept"]);
    return incoming;
  });
}

async function findIncomingInvite(current, spaceId, inviterAccountId) {
  const page = await invoke(current, "get_incoming_space_invites_page", {
    cursor: null,
    limit: 32,
  });
  return page.records.find(
    (record) => record.spaceId === spaceId && record.inviterAccountId === inviterAccountId,
  ) ?? null;
}

async function waitForOutgoingInvite(current, spaceId, targetAccountId, state) {
  return poll(`outgoing Space invite did not become ${state}`, async () => {
    const page = await invoke(current, "get_outgoing_space_invites_page", {
      cursor: null,
      limit: 32,
    });
    return page.records.find(
      (record) =>
        record.spaceId === spaceId &&
        record.targetAccountId === targetAccountId &&
        record.inviteState === state,
    ) ?? null;
  });
}

async function sendMessage(current, spaceId, channelId, text) {
  const result = await captureInvoke(current, "send_space_message", {
    spaceId,
    channelId,
    text,
    mentionedAccountIds: [],
    attachmentSelectionToken: null,
  });
  if (!result.ok) {
    const network = await captureInvoke(current, "get_space_network_diagnostic");
    throw new Error(
      `send_space_message failed with backend code ${errorCode(result.error)}; network=${JSON.stringify(diagnosticValue(network))}`,
    );
  }
  const response = result.value;
  assertMutationWrite(response, "inserted");
  assert.equal(response.outboxWrite, "enqueued", "message did not enqueue durable outbox work");
  return response;
}

async function applyAction(current, spaceId, channelId, messageId, action) {
  const { response, roomRevision } = await invokeFreshRoomMutation(
    current,
    spaceId,
    "Space message action",
    "apply_space_message_action",
    { channelId, messageId, action },
  );
  assertMutationWrite(response, "inserted", roomRevision);
  assert.equal(response.outboxWrite, "enqueued", "message action did not enqueue durable outbox work");
  return response;
}

async function assertAllowedAction(current, spaceId, channelId, messageId, action) {
  const history = await invoke(current, "get_space_messages", {
    spaceId,
    channelId,
    cursor: null,
    limit: 100,
  });
  const message = history.messages.find((candidate) => candidate.messageId === messageId);
  assert.ok(message, `message ${messageId} missing before ${action}`);
  assert.ok(
    message.allowedActions.includes(action),
    `message ${messageId} does not allow ${action}`,
  );
}

function findMessage(state, messageId) {
  const message = state.messages.find((candidate) => candidate.messageId === messageId);
  assert.ok(message, `message ${messageId} missing from converged state`);
  return message;
}

async function changeGovernance(current, spaceId, change) {
  const { response, roomRevision } = await invokeFreshRoomMutation(
    current,
    spaceId,
    "Space governance change",
    "change_space_governance",
    { change },
  );
  assertMutationWrite(response, "inserted", roomRevision);
  return response;
}

async function invokeFreshRoomMutation(current, spaceId, label, command, args) {
  for (let attempt = 0; attempt < 4; attempt += 1) {
    const detail = await waitForReadableSpaceDetail(current, spaceId, label);
    const result = await captureInvoke(current, command, {
      spaceId,
      expectedRoomRevision: detail.space.revision,
      ...args,
    });
    if (result.ok) return { response: result.value, roomRevision: detail.space.revision };
    if (errorCode(result.error) !== "space_stale_revision") {
      const network = await captureInvoke(current, "get_space_network_diagnostic");
      throw new Error(
        `${command} failed with backend code ${errorCode(result.error)}; network=${JSON.stringify(diagnosticValue(network))}`,
      );
    }
  }
  throw new Error(`${command} exhausted bounded stale-revision retries`);
}

async function waitForConvergence(participants, spaceId, channelId, label) {
  let lastError = null;
  return poll(`${label} timed out`, async () => {
    try {
      const states = await Promise.all(
        participants.map(async (current) => {
          try {
            return {
              clientId: current.client.clientId,
              state: await canonicalState(current, spaceId, channelId),
            };
          } catch (error) {
            throw new Error(`${current.client.clientId}: ${String(error)}`);
          }
        }),
      );
      for (const current of states.slice(1)) {
        try {
          assert.deepEqual(current.state, states[0].state);
        } catch (error) {
          const diagnostics = await Promise.all(
            participants.map(async (participant) => {
              const [detailResult, syncResult] = await Promise.all([
                captureInvoke(participant, "get_space_detail", { spaceId }),
                captureInvoke(participant, "get_space_network_diagnostic"),
              ]);
              const detail = diagnosticValue(detailResult);
              const sync = diagnosticValue(syncResult);
              return {
                clientId: participant.client.clientId,
                detailError: detailResult.ok ? null : errorCode(detailResult.error),
                revision: detailResult.ok ? detail.space.revision : null,
                syncState: detailResult.ok ? detail.space.syncState : null,
                routes: sync?.routes ?? null,
                lastRefreshFailure: sync?.lastRefreshFailure ?? null,
                accountCreatedRooms: sync?.accountCreatedRooms ?? null,
                siblingRecoverySources: sync?.siblingRecoverySources ?? null,
                siblingRecoveryCandidates: sync?.siblingRecoveryCandidates ?? null,
                siblingRecoveryFailure: sync?.siblingRecoveryFailure ?? null,
                joinedSpaceStates: sync?.joinedSpaceStates ?? [],
                siblingBootstrap: sync?.siblingBootstrap ?? [],
                roomSync: sync?.roomSync ?? [],
                delivery: sync?.delivery ?? null,
              };
            }),
          );
          throw new Error(
            `${current.clientId} differs from ${states[0].clientId}; lifecycle=${JSON.stringify(diagnostics)}: ${String(error)}`,
          );
        }
      }
      lastError = null;
      return states[0].state;
    } catch (error) {
      lastError = error;
      return null;
    }
  }).catch((error) => {
    throw new Error(`${label} timed out; ${String(lastError ?? error)}`);
  });
}

async function canonicalState(current, spaceId, channelId) {
  const detail = await spaceDetail(current, spaceId);
  let history;
  try {
    history = await invoke(current, "get_space_messages", {
      spaceId,
      channelId,
      cursor: null,
      limit: 100,
    });
  } catch (error) {
    throw new Error(
      `${String(error)}; revision=${detail.space.revision}; channelMetadata=${
        detail.space.channels.some((channel) => channel.channelId === channelId) ? "present" : "missing"
      }`,
    );
  }
  const roster = await invoke(current, "get_space_members", { spaceId, cursor: null, limit: 100 });
  assert.equal(history.spaceRevision, detail.space.revision, "query projections disagree");
  assert.equal(roster.spaceRevision, detail.space.revision, "member projection disagrees");
  assert.equal(history.nextCursor, null, "runtime history exceeded bounded acceptance page");
  assert.equal(roster.nextCursor, null, "runtime roster exceeded bounded acceptance page");
  return {
    name: detail.space.name,
    visibility: detail.space.visibility,
    categories: detail.space.categories
      .map(({ categoryId, name, position }) => ({ categoryId, name, position }))
      .sort(byId("categoryId")),
    channels: detail.space.channels
      .map(({ channelId: id, name, topic, position, categoryId, archived }) => ({
        channelId: id,
        name,
        topic,
        position,
        categoryId,
        archived,
      }))
      .sort(byPositionThenId("channelId")),
    messages: history.messages.map(
      ({
        messageId,
        authorAccountId,
        createdAtMs,
        logicalOrder,
        text,
        mentionedAccountIds,
        edited,
        deleted,
        pinned,
        reactions,
        threadParentMessageId,
      }) => ({
        messageId,
        authorAccountId,
        createdAtMs,
        logicalOrder,
        text,
        mentionedAccountIds,
        edited,
        deleted,
        pinned,
        reactions,
        threadParentMessageId,
      }),
    ),
    members: roster.members
      .map(({ accountId, role }) => ({ accountId, role }))
      .sort(byId("accountId")),
    bans: roster.bans
      .map(({ accountId, bannedAtOperationId }) => ({ accountId, bannedAtOperationId }))
      .sort(byId("accountId")),
  };
}

async function waitForSpaceReady(current, spaceId, label) {
  let lastObservation = null;
  let lastError = null;
  return poll(`${label} Space did not reach Ready`, async () => {
    try {
      const electedPeer = apps.get("owner-a1");
      const [list, detailResult, invites, snapshot, accountSync, network, electedPeerSnapshot, electedPeerSync, electedPeerNetwork] = await Promise.all([
        invoke(current, "get_spaces_page", { cursor: null, limit: 32 }),
        captureInvoke(current, "get_space_detail", { spaceId }),
        invoke(current, "get_incoming_space_invites_page", { cursor: null, limit: 32 }),
        invoke(current, "get_app_snapshot"),
        invoke(current, "get_account_sync_diagnostic"),
        invoke(current, "get_space_network_diagnostic"),
        electedPeer === undefined ? null : invoke(electedPeer, "get_app_snapshot"),
        electedPeer === undefined ? null : invoke(electedPeer, "get_account_sync_diagnostic"),
        electedPeer === undefined ? null : invoke(electedPeer, "get_space_network_diagnostic"),
      ]);
      const listed = list.spaces.find((space) => space.spaceId === spaceId);
      const incoming = invites.records.find((invite) => invite.spaceId === spaceId);
      lastObservation = {
        listed: listed === undefined
          ? null
          : { revision: listed.revision, syncState: listed.syncState },
        detail: detailResult.ok
          ? {
              revision: detailResult.value.space.revision,
              syncState: detailResult.value.space.syncState,
              isMember: detailResult.value.space.isMember,
            }
          : { error: errorCode(detailResult.error) },
        incoming: incoming === undefined
          ? null
          : {
              inviteState: incoming.inviteState,
              joinDeliveryState: incoming.joinDeliveryState,
              membershipState: incoming.membershipState,
            },
        account: snapshot.account.state === "ready"
          ? {
              manifestId: snapshot.account.devices.manifestId,
              devices: snapshot.account.devices.items.map((device) => ({
                deviceId: device.deviceId,
                generation: device.deviceGeneration,
                endpointId: device.irohEndpointId,
                isLocal: device.isLocal,
                status: device.status,
              })),
            }
          : { state: snapshot.account.state },
        accountSync,
        network: network ?? null,
        electedPeer: electedPeerSnapshot?.account.state === "ready"
          ? {
              manifestId: electedPeerSnapshot.account.devices.manifestId,
              devices: electedPeerSnapshot.account.devices.items.map((device) => ({
                deviceId: device.deviceId,
                generation: device.deviceGeneration,
                endpointId: device.irohEndpointId,
                isLocal: device.isLocal,
                status: device.status,
              })),
              accountSync: electedPeerSync,
              network: electedPeerNetwork ?? null,
            }
          : null,
      };
      lastError = null;
      if (!detailResult.ok) return null;
      const detail = detailResult.value;
      return listed !== undefined &&
        listed.revision === detail.space.revision &&
        listed.syncState === "ready" &&
        detail.space.isMember &&
        detail.space.syncState === "ready"
        ? detail
        : null;
    } catch (error) {
      lastError = error;
      return null;
    }
  }).catch((error) => {
    throw new Error(
      `${label} Space did not reach Ready; last=${JSON.stringify(lastObservation)}; ${String(lastError ?? error)}`,
    );
  });
}

async function waitForJoinedMembership(current, spaceId, label) {
  return poll(`${label} membership bootstrap did not complete`, async () => {
    const [list, detailResult, invites] = await Promise.all([
      invoke(current, "get_spaces_page", { cursor: null, limit: 32 }),
      captureInvoke(current, "get_space_detail", { spaceId }),
      invoke(current, "get_incoming_space_invites_page", { cursor: null, limit: 32 }),
    ]);
    if (!detailResult.ok) return null;
    const listed = list.spaces.find((space) => space.spaceId === spaceId);
    const incoming = invites.records.find((invite) => invite.spaceId === spaceId);
    return listed !== undefined &&
      listed.revision === detailResult.value.space.revision &&
      detailResult.value.space.isMember &&
      incoming?.joinDeliveryState === "received" &&
      incoming.membershipState === "ready"
      ? detailResult.value
      : null;
  });
}

async function waitForSpaceAccessDenied(current, spaceId, label) {
  let lastObservation = null;
  return poll(`${label} retained Space read access`, async () => {
    const [result, list] = await Promise.all([
      captureInvoke(current, "get_space_detail", { spaceId }),
      invoke(current, "get_spaces_page", { cursor: null, limit: 32 }),
    ]);
    lastObservation = {
      clientId: current.client.clientId,
      detail: result.ok
        ? {
            ok: true,
            revision: result.value.space.revision,
            isMember: result.value.space.isMember,
            syncState: result.value.space.syncState,
          }
        : { ok: false, code: errorCode(result.error) },
      listed: list.spaces.some((space) => space.spaceId === spaceId),
    };
    return !result.ok &&
      ["space_access_denied", "space_not_found"].includes(errorCode(result.error)) &&
      list.spaces.every((space) => space.spaceId !== spaceId)
      ? true
      : null;
  }).catch((error) => {
    throw new Error(
      `${label} retained Space read access; last=${JSON.stringify(lastObservation)}; ${String(error)}`,
    );
  });
}

async function waitForContact(current, accountId, state) {
  return poll(`contact ${accountId} did not become ${state}`, async () => {
    const currentSnapshot = await snapshot(current);
    if (currentSnapshot.account.state !== "ready") return null;
    return currentSnapshot.account.contacts.find(
      (contact) => contact.accountId === accountId && contact.state === state,
    ) ?? null;
  });
}

async function waitForNetworkReady(current, label) {
  return poll(`${label} network did not become ready`, async () => {
    const currentSnapshot = await snapshot(current);
    return currentSnapshot.backend.network.state === "ready" ? currentSnapshot : null;
  });
}

async function waitForReadyIdentity(current, expectedAccountId, displayName = null) {
  return poll(`${current.client.clientId} account did not become ready`, async () => {
    const currentSnapshot = await snapshot(current);
    if (currentSnapshot.account.state !== "ready") return null;
    if (currentSnapshot.account.accountId !== expectedAccountId) return null;
    if (displayName !== null && currentSnapshot.account.profile?.displayName !== displayName) return null;
    return currentSnapshot.account;
  });
}

async function assertReadyIdentity(clientId) {
  const expected = account(clientId);
  const current = await waitForReadyIdentity(app(clientId), expected.accountId);
  assert.equal(current.deviceId, expected.deviceId, `${clientId} changed device identity after restart`);
  return current;
}

async function relaunchClient(clientId) {
  assert.equal(apps.has(clientId), false, `${clientId} is already running`);
  const client = clientById.get(clientId);
  assert.ok(client, `missing client spec for ${clientId}`);
  const launched = await launchDesktopClient({
    client,
    executable: desktopExecutable,
    chromium,
    startupTimeoutMs,
  });
  apps.set(clientId, launched);
  return launched;
}

async function stopClient(clientId) {
  const current = app(clientId);
  await stopDesktopClient(current);
  apps.delete(clientId);
}

async function stopClients(ids) {
  const unique = [...new Set(ids)].filter((clientId) => apps.has(clientId));
  const settled = await Promise.allSettled(unique.map((clientId) => stopDesktopClient(app(clientId))));
  const failures = [];
  settled.forEach((result, index) => {
    if (result.status === "fulfilled") apps.delete(unique[index]);
    else failures.push(result.reason);
  });
  if (failures.length > 0) throw new AggregateError(failures, "desktop client cleanup failed");
}

async function assertNoPageErrors() {
  await Promise.all([...apps.values()].map((current) => current.page.waitForTimeout(250)));
  for (const current of apps.values()) {
    assert.deepEqual(current.pageErrors, [], `${current.client.clientId} emitted a page error`);
  }
}

async function assertEphemeralSecretsAbsentFromPages() {
  for (const secret of secrets.ephemeralValues()) {
    for (const current of apps.values()) await assertSecretAbsentFromPage(current.page, secret);
  }
}

async function assertEphemeralSecretsAbsentFromRuntime() {
  for (const secret of secrets.ephemeralValues()) {
    await assertBytesAbsentFromDirectory(runtimeOwner.path, secret);
  }
}

async function assertSecretAbsentFromPage(page, secret) {
  const surfaces = await page.evaluate(() => [
    document.body?.innerText ?? "",
    ...Array.from(document.querySelectorAll("input, textarea"), (element) => element.value),
    ...Array.from({ length: localStorage.length }, (_, index) => localStorage.getItem(localStorage.key(index)) ?? ""),
    ...Array.from({ length: sessionStorage.length }, (_, index) => sessionStorage.getItem(sessionStorage.key(index)) ?? ""),
  ]);
  assert.equal(surfaces.some((surface) => surface.includes(secret)), false, "secret remained in page state");
}

async function snapshot(current) {
  return invoke(current, "get_app_snapshot");
}

async function spaceDetail(current, spaceId) {
  return invoke(current, "get_space_detail", { spaceId });
}

async function waitForReadableSpaceDetail(current, spaceId, label) {
  return poll(`${label} projection did not become readable`, async () => {
    const result = await captureInvoke(current, "get_space_detail", { spaceId });
    return result.ok ? result.value : null;
  });
}

async function updateSpaceChannel(current, spaceId, channelId, update) {
  for (let attempt = 0; attempt < 4; attempt += 1) {
    const before = await waitForReadableSpaceDetail(current, spaceId, "Space channel update");
    const result = await captureInvoke(current, "update_space_channel", {
      spaceId,
      channelId,
      expectedRoomRevision: before.space.revision,
      ...update,
    });
    if (result.ok) {
      assertMutationWrite(result.value, "inserted", before.space.revision);
      return result.value;
    }
    if (errorCode(result.error) !== "space_stale_revision") {
      throw new Error(
        `update_space_channel failed with backend code ${errorCode(result.error)}`,
      );
    }
  }
  throw new Error("update_space_channel exhausted bounded stale-revision retries");
}

async function invoke(current, command, args = {}) {
  const result = await captureInvoke(current, command, args);
  if (result.ok) return result.value;
  throw new Error(`${command} failed with backend code ${errorCode(result.error)}`);
}

async function expectCommandErrorOneOf(current, command, args, expectedCodes) {
  const result = await captureInvoke(current, command, args);
  assert.equal(result.ok, false, `${command} unexpectedly succeeded`);
  assert.ok(
    expectedCodes.includes(errorCode(result.error)),
    `${command} returned wrong denial code ${errorCode(result.error)}`,
  );
}

async function captureInvoke(current, command, args = {}) {
  return current.page.evaluate(
    async ({ command: invokeCommand, args: invokeArgs }) => {
      try {
        return {
          ok: true,
          value: await window.__TAURI_INTERNALS__.invoke(invokeCommand, invokeArgs),
        };
      } catch (error) {
        return { ok: false, error };
      }
    },
    { command, args },
  );
}

function errorCode(error) {
  return typeof error === "object" && error !== null && "code" in error
    ? String(error.code)
    : "backend_unavailable";
}

async function poll(message, operation, timeoutMs = workflowTimeoutMs) {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      const result = await operation();
      if (result) return result;
      lastError = null;
    } catch (error) {
      lastError = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  throw new Error(lastError === null ? message : `${message}; ${String(lastError)}`);
}

function byId(key) {
  return (left, right) => left[key].localeCompare(right[key]);
}

function byPositionThenId(key) {
  return (left, right) => left.position - right.position || left[key].localeCompare(right[key]);
}

function assertMutationWrite(response, expectedWrite, previousRevision = null) {
  assert.equal(response.write, expectedWrite, "mutation returned unexpected durable write");
  if (previousRevision !== null) assertRevisionAdvanced(response.roomRevision, previousRevision);
}

function assertRevisionAdvanced(actual, previous) {
  assert.ok(BigInt(actual) > BigInt(previous), "mutation did not advance room revision");
}

function digest(value) {
  return createHash("sha256").update(JSON.stringify(value)).digest("hex");
}

function parseWorkflowTimeout(value) {
  if (value === undefined) return 300_000;
  const timeout = Number(value);
  assert.ok(
    Number.isSafeInteger(timeout) && timeout >= 30_000 && timeout <= 300_000,
    "Spaces workflow timeout must be within 30000..=300000 ms",
  );
  return timeout;
}

function step(phase, action, status, fields = {}) {
  evidence.steps.push({ phase, action, status, ...fields });
}
