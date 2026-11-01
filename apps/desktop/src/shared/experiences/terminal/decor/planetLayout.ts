import { createStore } from "zustand/vanilla";
import { PlanetAtlas, type PlanetMark } from "../art/planets";
export const planetAtlas = new PlanetAtlas();
export const dockLayout = createStore<{ account: string | null;
  marks: ReadonlyMap<string, PlanetMark> }>(() => ({ account: null, marks: new Map() }));
