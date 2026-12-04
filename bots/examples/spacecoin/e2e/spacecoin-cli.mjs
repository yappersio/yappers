#!/usr/bin/env node
// The person-held Spacecoin card's two sides (../yapp/host.js) outside a browser, for the
// end-to-end scenario: a device that reads its own update log plays the deployer's holding page
// or a member's page. One JSON object on stdin, one on stdout.
//
//   node spacecoin-cli.mjs host     {"deployer", "updates", "ledger_file", "host_key"?, "now"?}
//        -> {"updates": [to publish], "pending": n, "role"}  (the ledger stays in ledger_file)
//   node spacecoin-cli.mjs request  {"key_file", "kind", "params"?, "name"?, "deployer", "updates"}
//        -> {"payload"}  (sealed to the holder the log announces; the device's key stays in
//           key_file)
//   node spacecoin-cli.mjs answers  {"key_file", "self_addr", "deployer", "updates"}
//        -> {"answers": [what this member's device can open]}
//
// `updates` is a device's update log: [{"serial", "sender_addr", "payload"}].

import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { MemberSide, PageHost } from "../yapp/host.js";
import { newKeyPair } from "../yapp/seal.js";

/** A `localStorage` kept in a JSON file. */
class FileStorage {
  constructor(path) {
    this.path = path;
    this.held = existsSync(path) ? JSON.parse(readFileSync(path, "utf8")) : {};
  }
  getItem(key) {
    return Object.hasOwn(this.held, key) ? this.held[key] : null;
  }
  setItem(key, value) {
    this.held[key] = String(value);
    writeFileSync(this.path, JSON.stringify(this.held));
  }
}

const stored = (updates) =>
  [...updates]
    .sort((a, b) => a.serial - b.serial)
    .map((entry) => ({ serial: entry.serial, payload: entry.payload, yappers: { sender: { addr: entry.sender_addr } } }));

export async function hostPass({ deployer, updates, ledger_file: file, host_key: hostKey = "e2e0", now = Date.now() }) {
  const host = new PageHost({ deployer, storage: new FileStorage(file), hostKey });
  for (const update of stored(updates)) host.receive(update);
  host.ready();
  await host.start();
  const pending = host.pending();
  const out = await host.process(now);
  // The scenario publishes them at once; a failed publish fails the run.
  host.sent();
  return { updates: out, pending, role: host.role() };
}

async function keyPair(file) {
  if (existsSync(file)) return JSON.parse(readFileSync(file, "utf8"));
  const made = await newKeyPair();
  writeFileSync(file, JSON.stringify(made));
  return made;
}

export async function memberRequest({ key_file: file, kind, params = {}, name = "Member", deployer, updates = [] }) {
  const side = new MemberSide({ selfAddr: "", deployer, storage: new FileStorage(`${file}.store`), keyPair: await keyPair(file) });
  for (const update of stored(updates)) await side.receive(update);
  const payload = await side.request(kind, params, name);
  if (!payload) throw new Error("no holder announced itself in the log yet");
  return { payload };
}

export async function memberAnswers({ key_file: file, self_addr: selfAddr, deployer, updates }) {
  const side = new MemberSide({ selfAddr, deployer, storage: new FileStorage(`${file}.store`), keyPair: await keyPair(file) });
  const answers = [];
  for (const update of stored(updates)) answers.push(...(await side.receive(update)));
  return { answers };
}

if (process.argv[1]?.endsWith("spacecoin-cli.mjs")) {
  let input = "";
  process.stdin.setEncoding("utf8");
  process.stdin.on("data", (chunk) => { input += chunk; });
  process.stdin.on("end", async () => {
    const run = { host: hostPass, request: memberRequest, answers: memberAnswers }[process.argv[2]];
    if (!run) {
      process.stderr.write("usage: spacecoin-cli.mjs host|request|answers < input.json\n");
      process.exit(2);
    }
    process.stdout.write(`${JSON.stringify(await run(JSON.parse(input)))}\n`);
  });
}
