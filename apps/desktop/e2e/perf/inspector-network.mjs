import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);

// Playwright starts a Network agent in its own CDP session, separate from
// context.newCDPSession(). Its response-body/metadata table owns native memory
// for every resource ever requested by this SPA. A memory-only soak does not
// need that debugger recorder. No app cache or browser resource cache is cleared.
// This adapter deliberately supports only the installed, inspected local version.
export async function stopInspectorNetworkRecording(page) {
  const version = require('playwright-core/package.json').version;
  if (version !== '1.61.0') throw new Error(`Inspect the Network session adapter for Playwright ${version}`);
  const manager = page._connection.toImpl(page).delegate._networkManager;
  const knownSessions = [...manager._sessions.keys()];
  const sessions = knownSessions.filter(session => !session._closed && !session._crashed);
  if (sessions.length === 0) throw new Error('No Playwright Network session found');
  for (const session of sessions) await session.send('Network.disable');
  return { version, disabledSessions: sessions.length, alreadyClosedSessions: knownSessions.length - sessions.length };
}
