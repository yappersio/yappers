import { describe, expect, it } from "vitest";

import { snippets } from "./LocalBotAiPanel";

const URL = "http://127.0.0.1:45123/bots/claude/mcp";
const TOKEN = "ymcp_abc";

describe("the snippets shown with a new key", () => {
  it("give Claude Code, Claude Desktop and any HTTP client the address and the key", () => {
    const shown = Object.fromEntries(snippets("claude", { token: TOKEN, tokenCreatedAtMs: 1, url: URL, listener: { state: "listening", port: 45123 } }));
    expect(shown.claudeCode).toBe(
      `claude mcp add --transport http yappers-claude ${URL} --header "Authorization: Bearer ${TOKEN}"`,
    );
    const desktop = JSON.parse(shown.claudeDesktop);
    expect(desktop.mcpServers["yappers-claude"].args).toEqual(
      ["-y", "mcp-remote", URL, "--header", "Authorization:${AUTH}"],
    );
    expect(desktop.mcpServers["yappers-claude"].env).toEqual({ AUTH: `Bearer ${TOKEN}` });
    const http = JSON.parse(shown.anyClient);
    expect(http.mcpServers["yappers-claude"]).toEqual(
      { type: "http", url: URL, headers: { Authorization: `Bearer ${TOKEN}` } },
    );
  });
});
