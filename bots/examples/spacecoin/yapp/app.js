// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Spacecoin: claim coins, buy elma, pay other members. One page for two referees:
// - a bot deployed it: the bot keeps the ledger; actions are `webxdc.host.call`s;
// - a person deployed it: that person's page is the host (host.js); members send request
//   updates and wait for the host's next state.
// Every page renders only the deployer's published state (ledger.js `readState`).

import { formatWait, readState } from "./ledger.js";
import { PageHost, requestUpdate, senderOf } from "./host.js";
import { MODE, modeFrom, modeFromProbe } from "./mode.js";

const live = Boolean(window.webxdc);
const api = window.webxdc ?? previewHost();
const deployer = typeof api.yappers?.deployer === "string" ? api.yappers.deployer : "";
const selfAddr = api.selfAddr || "local";
const selfName = api.selfName || "You";
const canWrite = api.yappers ? api.yappers.canWrite !== false : true;

let state = null; // the deployer's latest state, as read
let probed = MODE.UNKNOWN;
let answer = ""; // the last answer shown to this member
let ready = false; // the stored updates were replayed
const host = deployer && deployer === selfAddr ? new PageHost(deployer) : null;
const ownSeq = {}; // kind -> sequence of this member's newest request (page mode)
const sentLocally = {}; // kind -> true from send until its echo arrives

const $ = (id) => document.getElementById(id);

function mode() {
  const seen = modeFrom({ deployer, selfAddr, state });
  return seen === MODE.UNKNOWN ? probed : seen;
}

function myRow() {
  return state?.rows.find((row) => row.a === selfAddr) ?? null;
}

function pending(kind) {
  if (mode() !== MODE.PAGE) return false;
  if (sentLocally[kind]) return true;
  const seq = ownSeq[kind] ?? 0;
  return seq > 0 && seq > (myRow()?.s ?? 0);
}

function isAdmin() {
  const current = mode();
  if (current === MODE.HOST) return true;
  return current === MODE.PAGE && Boolean(state?.admins.includes(selfAddr));
}

function describe(result, kind) {
  if (!result) return "";
  if (result.ok) {
    switch (kind) {
      case "claim": return `+${result.amount ?? ""} coins claimed.`;
      case "buy": return "Bought elma.";
      case "transfer": return "Sent.";
      default: return "Done.";
    }
  }
  const code = result.code ?? result.c ?? "invalid";
  const wait = result.wait_ms ?? result.w ?? 0;
  switch (code) {
    case "cooldown": return `Too soon: claim again in ${formatWait(wait)}.`;
    case "insufficient": return "Not enough coins.";
    case "forbidden": return "Only an admin can do that.";
    case "unknown_member": return "That member is not in the ledger yet.";
    case "full": return "The ledger is full.";
    default: return `Refused (${code}).`;
  }
}

function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function fillMembers(select, includeSelf) {
  const keep = select.value;
  const options = (state?.rows ?? [])
    .filter((row) => includeSelf || row.a !== selfAddr)
    .map((row) => {
      const option = element("option", "", `${row.n || row.a.slice(0, 8)} · ${row.b}`);
      option.value = row.a;
      return option;
    });
  select.replaceChildren(...options);
  if (options.some((option) => option.value === keep)) select.value = keep;
}

function render() {
  const current = mode();
  const row = myRow();
  const price = state?.config.prices.elma ?? 25;
  $("balance").textContent = row ? String(row.b) : "–";
  $("elma").textContent = row ? String(row.e) : "–";
  $("price").textContent = String(price);
  let status;
  if (!state && current !== MODE.HOST) status = "Waiting for the host…";
  else if (current === MODE.PAGE && Object.keys(ownSeq).some(pending)) status = "Waiting for the host…";
  else if (current === MODE.HOST) status = host.pending() ? "Applying requests…" : "You host this ledger.";
  else if (current === MODE.BOT) status = "The bot keeps this ledger.";
  else status = "Hosted by the member who posted it.";
  $("status").textContent = status;
  $("answer").textContent = answer;
  $("answer").hidden = !answer;
  const enabled = canWrite && ready && (current !== MODE.UNKNOWN);
  $("claim").disabled = !enabled || pending("claim");
  $("buy").disabled = !enabled || pending("buy");
  $("send").disabled = !enabled || pending("transfer");
  fillMembers($("to"), false);
  $("admin").hidden = !isAdmin();
  if (isAdmin()) {
    fillMembers($("admin-to"), true);
    $("make-admin").hidden = current !== MODE.HOST;
  }
  const rows = [...(state?.rows ?? [])].sort((a, b) => b.b - a.b || (a.a < b.a ? -1 : 1)).slice(0, 10);
  $("ledger").replaceChildren(
    ...rows.map((entry) =>
      element("li", entry.a === selfAddr ? "row me" : "row", `${entry.n || entry.a.slice(0, 8)} · ${entry.b} · ${entry.e} elma`)
    )
  );
  $("feed").replaceChildren(
    ...[...(state?.feed ?? [])].reverse().map((entry) =>
      element("li", "", `${entry.n || entry.a.slice(0, 8)} ${entry.k} ${entry.x}`)
    )
  );
}

// Page mode answers arrive in the state: the member's row says how its last request went.
function noteAnswer() {
  const row = myRow();
  if (mode() === MODE.PAGE && row?.r && row.r.q === ownSeq[row.r.k]) answer = describe(row.r, row.r.k);
}

function publish(update) {
  try {
    api.sendUpdate(update, `${selfName} · Spacecoin`);
    return true;
  } catch (_) {
    answer = "That could not be sent. Try again.";
    return false;
  }
}

function hostPass() {
  if (!host || !ready) return;
  const next = host.process(Date.now());
  if (next) publish(next);
}

let passQueued = false;
function schedulePass() {
  if (passQueued) return;
  passQueued = true;
  setTimeout(() => {
    passQueued = false;
    hostPass();
    render();
  }, 100);
}

async function act(kind, params) {
  const current = mode();
  if (current === MODE.HOST) {
    const { result, state: next } = host.act({ kind, name: selfName, ...params }, Date.now());
    publish(next);
    answer = describe(result, kind);
    state = readState(next) ?? state;
  } else if (current === MODE.BOT) {
    try {
      const result = await api.host.call(kind, params);
      answer = describe(result, kind);
    } catch (error) {
      answer = `The bot could not answer (${error?.code ?? "internal"}).`;
    }
  } else if (current === MODE.PAGE) {
    if (pending(kind)) return;
    if (publish(requestUpdate(kind, params, selfName))) {
      sentLocally[kind] = true;
      answer = "Sent. Waiting for the host…";
    }
  }
  render();
}

$("claim").addEventListener("click", () => act("claim", {}));
$("buy").addEventListener("click", () => act("buy", { item: "elma", n: Number($("count").value) || 1 }));
$("send").addEventListener("click", () =>
  act("transfer", { to: $("to").value, amount: Number($("amount").value) || 0 })
);
$("grant").addEventListener("click", () =>
  act("grant", { to: $("admin-to").value, amount: Number($("admin-amount").value) || 0 })
);
$("reset").addEventListener("click", () => act("reset", { to: $("admin-to").value }));
$("set-price").addEventListener("click", () =>
  act("price", { item: "elma", n: Number($("admin-price").value) })
);
$("set-cooldown").addEventListener("click", () =>
  act("cooldown", { minutes: Number($("admin-cooldown").value) })
);
$("make-admin").addEventListener("click", () => act("admin", { to: $("admin-to").value, on: true }));

function onUpdate(update) {
  const { addr, sequence } = senderOf(update);
  if (host) host.receive(update);
  if (addr && addr === deployer) {
    const next = readState(update.payload);
    if (next && (!state || next.seq >= state.seq || next.authority !== state.authority)) state = next;
  } else if (addr === selfAddr && update?.payload?.type === "req") {
    const kind = update.payload.kind;
    ownSeq[kind] = Math.max(ownSeq[kind] ?? 0, sequence);
    delete sentLocally[kind];
  }
  noteAnswer();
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

Promise.resolve(api.setUpdateListener(onUpdate, 0)).then(() => {
  ready = true;
  if (host) {
    hostPass();
  } else if (!state && api.host?.call) {
    Promise.resolve(api.host.call("info", {}))
      .then((info) => { probed = modeFromProbe(info, null); })
      .catch((error) => { probed = modeFromProbe(null, error?.code); })
      .finally(render);
  }
  render();
});
render();

function previewHost() {
  return {
    selfAddr: "preview-you",
    selfName: "You",
    yappers: { api: 1, context: "space", canWrite: true, deployer: "preview-you" },
    host: { call: () => Promise.reject(Object.assign(new Error("preview"), { code: "unknown_method" })) },
    sendUpdate(update) { setTimeout(() => onUpdate({ payload: update, yappers: { sender: { addr: "preview-you" }, sequence: Date.now() } })); },
    setUpdateListener() { return Promise.resolve(); },
  };
}
