import { expect, it, vi } from "vitest";

const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
const read = (file: string) => readFileSync(new URL("../../src-tauri/" + file, import.meta.url), "utf8");

// Check the committed ACL before build.rs gets a chance to regenerate it.
it("grants exactly the registered Tauri commands, including platform and probe commands", () => {
  const handler = read("src/lib.rs").split("tauri::generate_handler![")[1].split(/^\s*\],/m)[0];
  const commands = handler.replace(/\/\/.*|#\[.*\]/g, "").split(",").map((path) => path.trim()).filter(Boolean);
  expect(commands.length).toBeGreaterThan(300);
  const expected = commands.map((path) => {
    expect(path).toMatch(/^(?:\w+::)*\w+$/);
    return "allow-" + path.split("::").pop()!.replaceAll("_", "-");
  });
  const actual = [...read("permissions/app-commands.toml").matchAll(/^\s*"(allow-[\w-]+)",/gm)].map((match) => match[1]);
  expect(actual).toEqual([...new Set(expected)].sort());
});

it("hands Android IPC to the runtime before the guards and command dispatch", () => {
  const source = read("src/lib.rs");
  expect(source).toMatch(/\.invoke_handler\(dispatch_ipc\(app_lock_guard::guarded\(chat_lock_guard::guarded\(\s*tauri::generate_handler!/);
  const android = source.split("fn dispatch_ipc")[1].split('#[cfg(target_os = "android")]')[1];
  expect(android).toMatch(/spawn_blocking\(move \|\| \{[^}]+handler\(invoke\)/);
  expect(android).toContain("resolver.reject(");
});
