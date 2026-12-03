// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Spacecoin: claim coins, buy elma, pay other members. It works like an API: one holder keeps
// the ledger and every member sees only its own answers.
// - A bot deployed it: the page calls the bot's methods (`info`, `claim`, `buy`, `transfer`,
//   `confirm`); the bot answers the caller alone. Its card update carries prices, the cooldown
//   and a few recent lines, never balances.
// - A person deployed it: the deployer's holding device keeps the ledger (host.js); members send
//   request updates sealed to the holder and read the answers sealed to them.

import { formatWait, readInfo, walletCode } from "./ledger.js";
import { MemberSide, PageHost, newHostKey } from "./host.js";
import { MODE, modeFrom, modeFromProbe } from "./mode.js";
import { newKeyPair } from "./seal.js";

const live = Boolean(window.webxdc);
const api = window.webxdc ?? previewHost();
const deployer = typeof api.yappers?.deployer === "string" ? api.yappers.deployer : "";
const selfAddr = api.selfAddr || "local";
const selfName = api.selfName || "You";
const canWrite = api.yappers ? api.yappers.canWrite !== false : true;
const storage = pageStorage();

const isDeployer = Boolean(deployer) && deployer === selfAddr;
let probed = MODE.UNKNOWN; // a bot or a person-held card, once known
let info = null; // the bot's card update
let mine = null; // this member's own latest answer
let answer = ""; // the text shown for the latest answer
let confirmToken = null; // a bot transfer waiting for this member's Confirm
let ready = false;
let host = null; // this deployer device's holder side
let member = null; // this device's member side (person-held card)
let balanceAsked = false; // this member's first look at its own balance went out

const $ = (id) => document.getElementById(id);

function pageStorage() {
  try {
    window.localStorage.setItem("spacecoin.probe", "1");
    return window.localStorage;
  } catch (_) {
    const held = new Map();
    return { getItem: (key) => held.get(key) ?? null, setItem: (key, value) => held.set(key, String(value)) };
  }
}

function mode() {
  const seen = modeFrom({ deployer, selfAddr, botInfo: info });
  return seen === MODE.UNKNOWN ? probed : seen;
}

function describe(result, kind) {
  if (!result) return "";
  if (result.ok) {
    switch (kind) {
      case "claim": return "Coins claimed.";
      case "buy": return "Bought elma.";
      case "transfer": return result.to_name ? `Sent to ${result.to_name}${result.to_code ? ` (${result.to_code})` : ""}.` : "Sent.";
      case "balance": return "";
      default: return "Done.";
    }
  }
  switch (result.code) {
    case "cooldown": return `Too soon: claim again in ${formatWait(result.wait_ms)}.`;
    case "insufficient": return "Not enough coins.";
    case "forbidden": return "Only an admin can do that.";
    case "unknown_member": return "No member has that code.";
    case "price_changed": return `The price changed (${result.cost} now): nothing was bought.`;
    default: return `Refused (${result.code}).`;
  }
}

function show(result, kind) {
  if (!result) return;
  if (Number.isSafeInteger(result.balance)) mine = { ...(mine ?? {}), ...result };
  answer = describe(result, kind);
}

function render() {
  const current = mode();
  const role = host ? host.role() : null;
  $("balance").textContent = mine && Number.isSafeInteger(mine.balance) ? String(mine.balance) : "–";
  $("elma").textContent = mine && Number.isSafeInteger(mine.elma) ? String(mine.elma) : "–";
  $("code").textContent = walletCode(selfAddr);
  $("price").textContent = String((info?.config ?? mine?.config)?.prices?.elma ?? 25);
  let status;
  if (current === MODE.BOT) status = "The bot keeps this ledger; you see only your own coins.";
  else if (role === "reader") status = "Open Spacecoin on the device that posted it to run the ledger (or import its file here).";
  else if (role === "host") status = host.pending() ? "Answering requests…" : "This device holds the ledger.";
  else if (member && member.waiting().length > 0) status = "Waiting for the host…";
  else if (current === MODE.PAGE) status = "Hosted by the member who posted it.";
  else status = "Waiting for the host…";
  if (mine && mine.wait_ms > 0 && current !== MODE.BOT) status += ` Next claim in ${formatWait(mine.wait_ms)}.`;
  $("status").textContent = status;
  $("answer").textContent = answer;
  $("answer").hidden = !answer;
  const waiting = new Set(member ? member.waiting() : []);
  const enabled = canWrite && ready && current !== MODE.UNKNOWN && role !== "reader";
  for (const [id, kind] of [["claim", "claim"], ["buy", "buy"], ["send", "transfer"]]) {
    $(id).disabled = !enabled || waiting.has(kind);
  }
  $("confirm").hidden = !confirmToken;
  $("admin").hidden = !(role === "host");
  $("ledger-file").hidden = !isDeployer || current === MODE.BOT;
  $("feed").replaceChildren(
    ...[...(info?.feed ?? [])].reverse().map((entry) => {
      const line = document.createElement("li");
      line.textContent = `${entry.k} ${entry.x}`;
      return line;
    })
  );
}

function publish(update) {
  try {
    api.sendUpdate(update, "Spacecoin");
    return true;
  } catch (_) {
    answer = "That could not be sent. Try again.";
    return false;
  }
}

// One pass at a time (host.pass queues them); a failed publish keeps the outbox and backs off.
async function hostPass() {
  if (!host || !ready) return;
  if (host.role() === "fresh") await host.start();
  const { retry_ms: retry } = await host.pass(Date.now(), publish);
  if (retry > 0) setTimeout(schedulePass, retry);
}

let passQueued = false;
function schedulePass() {
  if (passQueued) return;
  passQueued = true;
  setTimeout(() => {
    passQueued = false;
    hostPass().finally(render);
  }, 100);
}

async function act(kind, params) {
  if (mode() === MODE.BOT) {
    try {
      const result = await api.host.call(kind, params);
      if (kind === "transfer" && result?.ok && result.token) {
        confirmToken = result.token;
        $("confirm-text").textContent = `Send ${result.amount} coins to ${result.to_name} (${result.to_code})?`;
        answer = "";
      } else {
        show(result, kind);
      }
    } catch (error) {
      answer = `The bot could not answer (${error?.code ?? "internal"}).`;
    }
  } else if (member) {
    if (member.waiting().includes(kind)) return;
    const request = await member.request(kind, params, selfName);
    if (!request) answer = "Waiting for the host…";
    else if (publish(request)) answer = "Sent. Waiting for the host…";
  }
  render();
}

async function confirm(ok) {
  const token = confirmToken;
  confirmToken = null;
  if (!token) return render();
  if (!ok) {
    answer = "Cancelled. Nothing moved.";
    return render();
  }
  try {
    show(await api.host.call("confirm", { token }), "transfer");
  } catch (error) {
    answer = `The bot could not answer (${error?.code ?? "internal"}).`;
  }
  render();
}

$("claim").addEventListener("click", () => act("claim", {}));
// A purchase names the most it pays: the price the member saw. A higher price refuses it.
function buyNow() {
  const n = Number($("count").value) || 1;
  const price = (info?.config ?? mine?.config)?.prices?.elma ?? 25;
  act("buy", { item: "elma", n, max_cost: price * n });
}
const code = (id) => $(id).value.trim().toLowerCase();
$("buy").addEventListener("click", buyNow);
$("send").addEventListener("click", () => act("transfer", { to: code("to"), amount: Number($("amount").value) || 0 }));
$("confirm-ok").addEventListener("click", () => confirm(true));
$("confirm-no").addEventListener("click", () => confirm(false));
$("grant").addEventListener("click", () => act("grant", { to: code("admin-to"), amount: Number($("admin-amount").value) || 0 }));
$("reset").addEventListener("click", () => act("reset", { to: code("admin-to") }));
$("set-price").addEventListener("click", () => act("price", { item: "elma", n: Number($("admin-price").value) }));
$("set-cooldown").addEventListener("click", () => act("cooldown", { minutes: Number($("admin-cooldown").value) }));
$("make-admin").addEventListener("click", () => act("admin", { to: code("admin-to"), on: true }));
$("export").addEventListener("click", () => {
  if (!host?.ledger) return;
  Promise.resolve(api.sendToChat?.({ file: { name: "spacecoin-ledger.json", plainText: host.exportLedger() } })).catch(() => {});
});
$("import").addEventListener("click", async () => {
  try {
    const [file] = await api.importFiles({ extensions: [".json"] });
    if (file && host && (await host.importLedger(await file.text()))) {
      // The log is read again with the imported ledger: every request it has not applied is.
      window.location.reload();
      return;
    }
  } catch (_) {
    answer = "That file could not be imported.";
  }
  render();
});

function onUpdate(update) {
  const sender = update?.yappers?.sender?.addr;
  if (sender && sender === deployer) {
    const next = readInfo(update.payload);
    if (next && (!info || next.seq >= info.seq)) info = next;
  }
  if (host) host.receive(update);
  if (member) {
    member.receive(update).then((opened) => {
      for (const one of opened) show(one, one.kind);
      if (opened.length) scheduleRender();
      if (ready) askBalance();
    });
  }
  if (host) schedulePass();
  scheduleRender();
}

let frame = null;
function scheduleRender() {
  if (frame !== null) return;
  frame = requestAnimationFrame(() => {
    frame = null;
    render();
  });
}

// A member's first look at its own balance, once a holder announced the key to seal it to.
async function askBalance() {
  if (balanceAsked || host || mine || !member?.hostKnown() || mode() === MODE.BOT) return;
  balanceAsked = true;
  const request = await member.request("balance", {}, selfName);
  if (request) publish(request);
}

async function deviceKey() {
  try {
    const held = JSON.parse(storage.getItem("spacecoin.key") ?? "null");
    if (held?.pk && held?.jwk) return held;
  } catch (_) {}
  const made = await newKeyPair();
  storage.setItem("spacecoin.key", JSON.stringify(made));
  return made;
}

async function main() {
  const keyPair = await deviceKey();
  member = new MemberSide({ selfAddr, deployer, storage, keyPair });
  mine = member.last;
  if (isDeployer) {
    let hostKey = storage.getItem("spacecoin.hostKey");
    if (!hostKey || !/^[0-9a-f]{1,32}$/.test(hostKey)) {
      hostKey = newHostKey();
      storage.setItem("spacecoin.hostKey", hostKey);
    }
    host = new PageHost({ deployer, storage, hostKey });
  }
  await api.setUpdateListener(onUpdate, 0);
  ready = true;
  if (host) {
    host.ready();
    await hostPass();
  } else if (!info && api.host?.call) {
    try {
      probed = modeFromProbe(await api.host.call("info", {}), null);
    } catch (error) {
      probed = modeFromProbe(null, error?.code);
    }
  }
  if (mode() === MODE.BOT) {
    try {
      show(await api.host.call("info", {}), "balance");
    } catch (_) {}
  } else {
    await askBalance();
  }
  render();
}

main().catch(() => render());
render();

function previewHost() {
  let serial = 0;
  return {
    selfAddr: "preview-you-0000000000000000",
    selfName: "You",
    yappers: { api: 1, context: "space", canWrite: true, deployer: "preview-you-0000000000000000" },
    host: { call: () => Promise.reject(Object.assign(new Error("preview"), { code: "unknown_method" })) },
    sendUpdate(update) {
      serial += 1;
      const stored = { serial, payload: update, yappers: { sender: { addr: "preview-you-0000000000000000", device: "preview" }, sequence: serial } };
      setTimeout(() => onUpdate(stored));
    },
    setUpdateListener() { return Promise.resolve(); },
  };
}
