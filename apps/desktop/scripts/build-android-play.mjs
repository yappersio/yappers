import { existsSync, readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { androidVersion } from './android-play-version.mjs';

const desktop = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const android = path.join(desktop, 'src-tauri/gen/android');
const config = JSON.parse(readFileSync(path.join(desktop, 'src-tauri/tauri.conf.json'), 'utf8'));
const version = androidVersion(config.version, Number(process.env.YAPPERS_PLAY_PREVIOUS_VERSION_CODE ?? 0));
if (config.identifier !== 'io.yappers.app') throw Error('Play package must be io.yappers.app');
// This fixed command accepts no overrides for debug, benchmark, config, package or channel.
if (process.argv.length > 2) throw Error('build:android-play takes no arguments');
const env = { ...process.env, CARGO_TARGET_DIR: process.env.CARGO_TARGET_DIR ?? path.resolve(desktop, '../../target'),
  CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS ?? '4', CARGO_NET_OFFLINE: 'true',
  // As the direct APK (scripts/mobile-release.ps1): no symbols, which no phone needs.
  CARGO_PROFILE_RELEASE_DEBUG: '0', CARGO_PROFILE_RELEASE_STRIP: 'symbols',
  ORG_GRADLE_PROJECT_hubDistribution: 'play', ORG_GRADLE_PROJECT_hubReleaseBenchmark: 'false' };
delete env.ORG_GRADLE_PROJECT_hubUpdaterTestApplicationId;
delete env.TAURI_CONFIG;
delete env.VITE_HUB_PREVIEW;
function run(command, args, cwd) {
  const result = spawnSync(command, args, { cwd, env, stdio: 'inherit', windowsHide: true });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}
console.log(`Preparing Play AAB: ${version.name} (${version.code}), upload signing, arm64`);
// Tauri writes this file in its first build: a fresh checkout has nothing Gradle could read yet, and
// the release tasks run the same validation themselves.
if (existsSync(path.join(android, 'tauri.settings.gradle')))
  run(process.platform === 'win32' ? 'cmd.exe' : './gradlew', process.platform === 'win32'
  ? ['/d', '/c', '.\\gradlew.bat', '--offline', '--console=plain', ':app:validatePlayRelease']
  : ['--offline', '--console=plain', ':app:validatePlayRelease'], android);
run(process.execPath, [path.join(desktop, 'node_modules/@tauri-apps/cli/tauri.js'),
  'android', 'build', '--aab', '--target', 'aarch64', '--ci', '--', '--offline', '--locked'], desktop);
