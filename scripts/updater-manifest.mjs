import { readFile, readdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { pathToFileURL } from "node:url";

const targets = {
  "windows-x86_64": file => file.endsWith("-setup.exe"),
  "darwin-aarch64": file => file.endsWith(".app.tar.gz"),
  "linux-x86_64": file => file.endsWith(".AppImage"),
  "linux-x86_64-deb": file => file.endsWith(".deb"),
  "linux-x86_64-rpm": file => file.endsWith(".rpm"),
};
export async function createManifest({ directory, version, notes, repository, androidUrl, androidSha256 }) {
  if (!/^\d+\.\d+\.\d+(?:-[\da-zA-Z.-]+)?$/.test(version)) throw new Error("Invalid version");
  if (!/^[\w.-]+\/[\w.-]+$/.test(repository)) throw new Error("Invalid releases repository");
  const files = [];
  async function visit(dir) {
    for (const entry of await readdir(dir, { withFileTypes: true })) {
      const file = path.join(dir, entry.name);
      if (entry.isDirectory()) await visit(file); else if (entry.isFile()) files.push(file);
    }
  }
  await visit(directory);
  const platforms = {};
  for (const [target, matches] of Object.entries(targets)) {
    const candidates = files.filter(matches);
    if (candidates.length !== 1) throw new Error(`${target}: expected one updater artifact, found ${candidates.length}`);
    const file = candidates[0];
    const signature = (await readFile(`${file}.sig`, "utf8")).trim();
    if (!signature || !/^[A-Za-z0-9+/=]+$/.test(signature)) throw new Error(`${target}: missing or invalid signature`);
    platforms[target] = { url: `https://github.com/${repository}/releases/download/v${version}/${encodeURIComponent(path.basename(file))}`, signature };
  }
  const manifest = { version, notes, pub_date: new Date().toISOString(), platforms };
  if (!androidUrl || !/^[a-fA-F0-9]{64}$/.test(androidSha256 ?? "") || new URL(androidUrl).protocol !== "https:" ||
      !new URL(androidUrl).pathname.includes(`/v${version}/`)) {
    throw new Error("Android HTTPS release URL and SHA-256 must both be supplied for this version");
  }
  manifest.android = { version, notes, url: androidUrl, sha256: androidSha256.toLowerCase() };
  return manifest;
}
if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const [directory, configPath, notesPath, output] = process.argv.slice(2);
  const config = JSON.parse(await readFile(configPath, "utf8"));
  const endpoint = config.plugins.updater.endpoints[0];
  const match = /^https:\/\/github\.com\/([^/]+\/[^/]+)\/releases\/latest\/download\/latest\.json$/.exec(endpoint);
  if (!match) throw new Error("Release workflow requires a GitHub latest.json endpoint in tauri.conf.json");
  const manifest = await createManifest({ directory, version: config.version, notes: await readFile(notesPath, "utf8"), repository: match[1], androidUrl: process.env.ANDROID_APK_URL, androidSha256: process.env.ANDROID_APK_SHA256 });
  await writeFile(output, `${JSON.stringify(manifest, null, 2)}\n`);
}
