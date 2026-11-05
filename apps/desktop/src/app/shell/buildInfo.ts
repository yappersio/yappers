// The app's build version (PR-V-19), for the experiences whose concept prints
// one ("BUILD 0.0.1"): the desktop package's version, which the Tauri bundle
// shares (`src-tauri/tauri.conf.json`). Read at build time; nothing is fetched.

import desktopPackage from "../../../package.json";

export const BUILD_VERSION: string = desktopPackage.version;
