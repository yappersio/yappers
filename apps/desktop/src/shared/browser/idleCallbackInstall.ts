// Installs `requestIdleCallback` where the engine has none, as an import that runs before the
// app's modules evaluate (main.tsx imports it first after the layer order).
import { installIdleCallback } from "./idleCallback";

installIdleCallback();
