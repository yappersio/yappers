/**
 * The `gallery-art` page (hub-rebuild-plan.md 6.3, design-system 11): the
 * default generators with 24 seeds per art kind (places as their models,
 * the four variants of one Space, landmarks, avatars, empty-state art, Space
 * codes), each shown through the active pack's kit when it has art, and the
 * portal lab: a miniature shell whose regions and world are registered with
 * the portal engine, so the crossfade portal, a late arrival and a synthetic
 * stress portal (eight full-screen layers) and a peer portal can be reviewed and measured
 * before the shell exists. `window.__HUB_PORTAL__.lab.travel(name)` runs one
 * lab portal and resolves at Settle (development builds). P1D owns and fills
 * this section; P1B's gallery page (`PrimitiveFixture`) renders it for the
 * `gallery-art` scenario.
 */

import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";
import { flushSync } from "react-dom";

import type { PlaceRef } from "../../state/appearance/spaceArtStore";
import { useDecor } from "../../shared/theme/decorSlots";
import type { PortalDirector, PortalRequest, PreparedPortal } from "../../shared/theme/themePack";
import { EMPTY_ART_KINDS } from "../../shared/ui/art/emptyArtKinds";
import { idInitials, initials } from "../../shared/ui/art/initials";
import { LANDMARK_KINDS, landmarkShapes, type LandmarkKind, type Shape, type ShapeRole } from "../../shared/ui/art/landmarks";
import { derivePlace } from "../../shared/ui/art/placeModel";
import { spaceCodes } from "../../shared/ui/art/spaceCode";
import { useAvatarArt } from "../../shared/ui/art/useAvatarArt";
import { usePlaceArt } from "../../shared/ui/art/usePlaceArt";
import { choreograph, type Choreography } from "../../shared/ui/motion/choreograph";
import { setPortalLab } from "../../shared/ui/motion/frameLogger";
import { PortalHost } from "../../shared/ui/portal/PortalHost";
import { createCrossfadeDirector } from "../../shared/ui/portal/crossfadeDirector";
import { createPeerDirector } from "../../shared/ui/portal/peerPortal";
import { portalEngine } from "../../shared/ui/portal/portalEngine";
import { setPortalRegions } from "../../shared/ui/portal/portalStore";
import { PORTAL_LAYER_ATTRIBUTE } from "../../shared/ui/portal/types";
import { usePortalArrival } from "../../shared/ui/portal/usePortalArrival";
import { createWorldHandle, registerPortalWorld } from "../../shared/ui/portal/worldSlots";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { userTextLocale } from "../../shared/theme/userTextLang";
import { anatomyClass, syncAnatomy } from "../../shared/ui/anatomy";

const copy = {
  title: "Art foundations",
  detail: "Default generators, 24 seeds per kind, and the portal lab.",
  lab: "Portal lab",
  labDetail: "A miniature shell registered with the portal engine.",
  crossfade: "Crossfade",
  lateArrival: "Late arrival",
  stress: "Stress portal",
  peer: "Peer portal",
  labNav: "Spaces",
  labContext: "About this Space",
  labMembers: "members",
  labChannels: "channels",
  labFooter: "You",
  labLoading: "Loading",
  places: "Places",
  variants: "Four variants of one Space",
  landmarks: "Landmarks",
  avatars: "Avatars",
  emptyArt: "Empty-state art",
  codes: "Space codes",
  noPackArt: "No pack art yet",
} as const;

/** The destination's first query is held this long in the late-arrival run (plan 6.4). */
const LATE_ARRIVAL_MS = 600;
/** Layers of the synthetic stress portal (plan 7.5). */
const STRESS_LAYERS = 8;

/** Distinct Space names, so the 24 seeds show 24 codes. */
const SPACE_NAMES = [
  "Harbor Lights",
  "Old Town",
  "Night Shift",
  "Field Lab",
  "Tokyo",
  "Istanbul",
  "Aile",
  "Kyoto Club",
  "Signal Room",
  "Hill Station",
  "Grid City",
  "Blue Hour",
  "Pier Nine",
  "Study Hall",
  "Mountain Base",
  "Book Club",
  "Garage Band",
  "Desert Camp",
  "Lake House",
  "Ferry Crew",
  "Rooftop",
  "Dev Ops",
  "Weekend Hikes",
  "Plateau",
];

const SEEDS = SPACE_NAMES.map((_, index) => `gallery-space-${String(index + 1).padStart(2, "0")}`);

const PEOPLE = [
  "Ada Lovelace",
  "Grace Hopper",
  "\u0130lke I\u015f\u0131k",
  "\u00c7a\u011flar \u00d6zt\u00fcrk",
  "Linus",
  "Margaret Hamilton",
  "\u015eule \u00dcnal",
  "Katherine Johnson",
  "Alan Turing",
  "Radia Perlman",
  "Tim Berners-Lee",
  "Frances Allen",
  "Emre G\u00fcl",
  "Hedy Lamarr",
  "Barbara Liskov",
  "Donald Knuth",
  "Aylin Y\u0131ld\u0131z",
  "Ken Thompson",
  "Joan Clarke",
  "Dennis Ritchie",
  "Sophie Wilson",
  "Cahit Arf",
  "Mary Allen Wilkins",
  "",
];

const CODE_NAMES = [
  "Tokyo",
  "Istanbul",
  "Night Shift",
  "Field Lab",
  "Aile",
  "\u0130zmir \u015eubesi",
  "Tokyo",
  "Kyoto Tokyo",
  "Ai",
  "Oya",
  "the design crew",
  "\u00c7ay Oca\u011f\u0131",
];

// ---------------------------------------------------------------------------
// The model renderer: the neutral default generator of design-system 11.4
// and 11.5, coloured by tokens so it reads in every look.

const ROLE_FILL: Record<ShapeRole, string> = {
  body: "var(--hub-text-primary)",
  accent: "var(--hub-accent)",
  light: "var(--hub-attention)",
  glass: "var(--hub-info)",
  shadow: "var(--hub-line-strong)",
};

function shapeElement(shape: Shape, key: number) {
  if (shape.type === "circle") {
    return <circle key={key} cx={shape.cx} cy={shape.cy} r={shape.r} fill={ROLE_FILL[shape.role]} />;
  }
  const points = shape.points.map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(" ");
  if (shape.type === "line") {
    return (
      <polyline key={key} points={points} fill="none" stroke={ROLE_FILL[shape.role]} strokeWidth={Math.max(0.6, shape.width)} />
    );
  }
  return <polygon key={key} points={points} fill={ROLE_FILL[shape.role]} />;
}

const BLUEPRINT = { w: 320, h: 180 };
const LAYER_FILL = ["var(--hub-line-default)", "var(--hub-text-tertiary)", "var(--hub-text-secondary)"];

/** Memoised: the lab re-renders at `navigate()`, inside the portal, and must stay cheap there. */
const PlaceBlueprint = memo(function PlaceBlueprint({ place }: { place: PlaceRef }) {
  const model = useMemo(() => derivePlace(place), [place]);
  const { w, h } = BLUEPRINT;
  const ground = model.horizonY * h;
  const ridges = (model.relief ?? []).map((ridge) => {
    const points: string[] = [];
    for (let step = 0; step <= 32; step += 1) {
      const x = step / 32;
      const y = ridge.baseY + ridge.waves.reduce((sum, wave) => sum + wave.amplitude * Math.sin(wave.frequency * x * Math.PI * 2 + wave.phase), 0);
      points.push(`${(x * w).toFixed(1)},${(y * h).toFixed(1)}`);
    }
    return `M0,${ground} L${points.join(" L")} L${w},${ground} Z`;
  });
  const skyline = model.layers.map((layer) =>
    layer.buildings
      .map((building) => {
        const x = building.x * w;
        const bw = building.w * w;
        const top = ground - building.h * h;
        return `M${x.toFixed(1)},${ground} V${top.toFixed(1)} H${(x + bw).toFixed(1)} V${ground} Z`;
      })
      .join(" "),
  );
  const landmark = landmarkShapes(model.landmark.kind, {
    x: model.landmark.x * w,
    baseY: ground,
    height: model.landmark.height * h,
    seed: model.key,
  });
  return (
    <svg
      viewBox={`0 0 ${w} ${h}`}
      preserveAspectRatio="xMidYMid slice"
      aria-hidden="true"
      data-hub-art=""
      style={{ display: "block", inlineSize: "100%", blockSize: "100%" }}
    >
      <rect width={w} height={h} fill="var(--hub-surface-sunken)" />
      {ridges.map((d, index) => (
        <path key={`ridge-${index}`} d={d} fill="var(--hub-line-subtle)" />
      ))}
      {skyline.map((d, index) => (
        <path key={`layer-${index}`} d={d} fill={LAYER_FILL[index]} />
      ))}
      {model.water !== null ? (
        <rect y={model.water.shoreY * h} width={w} height={h - model.water.shoreY * h} fill="var(--hub-info-soft)" />
      ) : null}
      <rect y={ground} width={w} height={h - ground} fill="var(--hub-surface-raised)" opacity={model.water === null ? 1 : 0} />
      {landmark.map(shapeElement)}
    </svg>
  );
});

// ---------------------------------------------------------------------------
// Layout helpers: token-only inline styles (CSSOM writes).

const grid = (min: number): CSSProperties => ({
  display: "grid",
  gridTemplateColumns: `repeat(auto-fill, minmax(${min}px, 1fr))`,
  gap: "var(--hub-space-3)",
});

const card: CSSProperties = {
  display: "grid",
  gap: "var(--hub-space-1-5)",
  padding: "var(--hub-space-2)",
  borderRadius: "var(--hub-radius-md)",
  background: "var(--hub-surface-reading-solid)",
  border: "1px solid var(--hub-line-subtle)",
  minInlineSize: 0,
};

const frame: CSSProperties = {
  aspectRatio: "16 / 9",
  overflow: "hidden",
  borderRadius: "var(--hub-radius-sm)",
  background: "var(--hub-surface-sunken)",
};

function Block({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section style={{ display: "grid", gap: "var(--hub-space-3)" }} aria-label={title}>
      <h3 data-type="section-label" style={{ color: "var(--hub-text-secondary)" }}>
        {title}
      </h3>
      {children}
    </section>
  );
}

// ---------------------------------------------------------------------------
// Art kinds.

function PlaceCard({ place, caption }: { place: PlaceRef; caption: string }) {
  const model = useMemo(() => derivePlace(place), [place]);
  const art = usePlaceArt({ place, kind: "thumb", size: 256 });
  return (
    <figure style={card} data-part="place-card" className={anatomyClass(undefined, "place-card")}>
      <div style={frame}>
        <PlaceBlueprint place={place} />
      </div>
      <div style={{ ...frame, aspectRatio: "4 / 1", display: "grid", placeItems: "center" }}>
        {art.status === "url" ? (
          <img src={art.url} alt="" style={{ inlineSize: "100%", blockSize: "100%", objectFit: "cover" }} />
        ) : (
          <span data-type="micro" style={{ color: "var(--hub-text-tertiary)" }}>
            {copy.noPackArt}
          </span>
        )}
      </div>
      <figcaption data-type="caption" style={{ color: "var(--hub-text-secondary)" }}>
        <span data-type="kicker" style={{ color: "var(--hub-text-primary)" }}>
          {caption}
        </span>{" "}
        {model.archetype} {"\u00b7"} {model.landmark.kind}
      </figcaption>
    </figure>
  );
}

function PlacesGallery() {
  const codes = useMemo(() => spaceCodes(SEEDS.map((seed, index) => ({ id: seed, name: SPACE_NAMES[index] }))), []);
  const places = useMemo(() => SEEDS.map((seed): PlaceRef => ({ kind: "generated", seed, variant: 0 })), []);
  const variants = useMemo(
    () => ([0, 1, 2, 3] as const).map((variant): PlaceRef => ({ kind: "generated", seed: SEEDS[0], variant })),
    [],
  );
  return (
    <>
      <Block title={`${copy.places} (${SEEDS.length})`}>
        <div style={grid(200)}>
          {places.map((place, index) => (
            <PlaceCard key={SEEDS[index]} place={place} caption={`${codes.get(SEEDS[index]) ?? ""} ${SPACE_NAMES[index]}`} />
          ))}
        </div>
      </Block>
      <Block title={copy.variants}>
        <div style={grid(200)}>
          {variants.map((place) => (
            <PlaceCard key={place.kind === "generated" ? place.variant : 0} place={place} caption={`v${place.kind === "generated" ? place.variant : 0}`} />
          ))}
        </div>
      </Block>
    </>
  );
}

function LandmarkTile({ kind }: { kind: LandmarkKind }) {
  const shapes = useMemo(() => landmarkShapes(kind, { x: 100, baseY: 110, height: 96, seed: kind }), [kind]);
  return (
    <figure style={card}>
      <svg viewBox="0 0 200 120" aria-hidden="true" data-hub-art="" style={{ display: "block", inlineSize: "100%" }}>
        <rect width={200} height={120} fill="var(--hub-surface-sunken)" />
        <rect y={110} width={200} height={10} fill="var(--hub-line-default)" />
        {shapes.map(shapeElement)}
      </svg>
      <figcaption data-type="caption" style={{ color: "var(--hub-text-secondary)" }}>
        {kind}
      </figcaption>
    </figure>
  );
}

function AvatarTile({ name, seed }: { name: string; seed: string }) {
  const url = useAvatarArt({ seed, name, size: 48 });
  const label = initials(name, userTextLocale(name)) || idInitials(seed);
  return (
    <figure style={{ ...card, justifyItems: "center", textAlign: "center" }}>
      <span
        aria-hidden="true"
        style={{
          display: "grid",
          placeItems: "center",
          inlineSize: 48,
          blockSize: 48,
          borderRadius: "var(--hub-radius-avatar)",
          background: "var(--hub-accent-soft)",
          color: "var(--hub-accent-ink)",
          overflow: "hidden",
        }}
        data-type={name === "" ? "micro" : "author"}
      >
        {url !== null ? <img src={url} alt="" style={{ inlineSize: "100%", blockSize: "100%" }} /> : label}
      </span>
      <figcaption data-type="caption" data-truncate="" style={{ color: "var(--hub-text-secondary)", maxInlineSize: "100%" }}>
        {name === "" ? seed : name}
      </figcaption>
    </figure>
  );
}

function EmptyArtGallery() {
  const EmptyArt = useDecor("EmptyArt");
  return (
    <div style={grid(140)}>
      {EMPTY_ART_KINDS.map((kind) => (
        <figure key={kind} style={{ ...card, justifyItems: "center" }}>
          <span style={{ display: "grid", placeItems: "center", inlineSize: 96, blockSize: 96, ...frame, aspectRatio: "1" }}>
            <EmptyArt kind={kind} size="panel" />
          </span>
          <figcaption data-type="caption" style={{ color: "var(--hub-text-secondary)" }}>
            {kind}
          </figcaption>
        </figure>
      ))}
    </div>
  );
}

function CodesGallery() {
  const codes = useMemo(() => spaceCodes(CODE_NAMES.map((name, index) => ({ id: `code-${index}`, name }))), []);
  return (
    <div style={grid(160)}>
      {CODE_NAMES.map((name, index) => (
        <div key={`code-${index}`} style={{ ...card, gridTemplateColumns: "auto 1fr", alignItems: "center" }}>
          <span data-type="kicker" data-numeric="" style={{ color: "var(--hub-accent)" }}>
            {codes.get(`code-${index}`)}
          </span>
          <span data-type="caption" data-truncate="" style={{ color: "var(--hub-text-body)" }}>
            {name}
          </span>
        </div>
      ))}
    </div>
  );
}

// ---------------------------------------------------------------------------
// The portal lab.

interface LabSpace {
  id: string;
  name: string;
  place: PlaceRef;
  members: number;
  channels: number;
}

const LAB_SPACES: readonly LabSpace[] = [
  { id: "lab-tokyo", name: "Tokyo", place: { kind: "generated", seed: "lab-tokyo", variant: 0 }, members: 12, channels: 5 },
  { id: "lab-night-shift", name: "Night Shift", place: { kind: "generated", seed: "lab-night-shift", variant: 0 }, members: 48, channels: 9 },
  { id: "lab-field-lab", name: "Field Lab", place: { kind: "generated", seed: "lab-field-lab", variant: 0 }, members: 7, channels: 3 },
];

const LAB_NAMES = ["crossfade", "late-arrival", "stress", "peer"] as const;
type LabName = (typeof LAB_NAMES)[number];

function tokenMs(name: string, root: HTMLElement): number {
  const value = getComputedStyle(root).getPropertyValue(name).trim();
  const parsed = Number.parseFloat(value);
  if (!Number.isFinite(parsed)) return 0;
  return value.endsWith("ms") ? parsed : parsed * 1_000;
}

/**
 * The synthetic stress portal (plan 7.5): eight full-screen layers built
 * hidden, entering over phase A on transform and opacity only and leaving
 * over phase B. Its timing is the look's `--hub-motion-portal`.
 */
function createStressDirector(): PortalDirector {
  const root = document.documentElement;
  const duration = Math.max(1, tokenMs("--hub-motion-portal", root));
  const coverAt = Math.round(duration * 0.35);
  const revealAt = Math.round(duration * 0.5);
  const ease = getComputedStyle(root).getPropertyValue("--hub-ease-standard").trim() || "linear";
  const fills = [
    "var(--hub-accent-soft)",
    "var(--hub-info-soft)",
    "var(--hub-positive-soft)",
    "var(--hub-attention-soft)",
    "var(--hub-surface-raised)",
    "var(--hub-warning-soft)",
    "var(--hub-surface-sunken)",
    "var(--hub-bg-window)",
  ];
  return {
    duration,
    coverAt,
    revealAt,
    prepare(_req, ctx): Promise<PreparedPortal> {
      const layers = fills.map((fill, index) => {
        const layer = ctx.root.ownerDocument.createElement("div");
        layer.setAttribute(PORTAL_LAYER_ATTRIBUTE, "");
        layer.setAttribute("aria-hidden", "true");
        layer.dataset.part = "stress-layer";
        syncAnatomy(layer);
        layer.style.background = `radial-gradient(circle at ${20 + index * 9}% ${30 + (index % 3) * 20}%, ${fill}, transparent 70%), ${fill}`;
        ctx.root.append(layer);
        return layer;
      });
      const scenes: Choreography[] = [];
      const step = (span: number) => span / (STRESS_LAYERS * 2);
      return Promise.resolve({
        async cover() {
          const scene = choreograph(
            layers.map((element, index) => ({
              element,
              keyframes: [
                { opacity: 0, transform: `translate(${index % 2 === 0 ? -8 : 8}%, 0) scale(1.08)` },
                { opacity: index === STRESS_LAYERS - 1 ? 1 : 0.55, transform: "none" },
              ],
              timing: { delay: index * step(coverAt), duration: coverAt - index * step(coverAt), easing: ease },
            })),
            { hold: true },
          );
          scenes.push(scene);
          await scene.finished;
        },
        async reveal() {
          const exit = duration - revealAt;
          const scene = choreograph(
            layers.map((element, index) => ({
              element,
              keyframes: [
                { opacity: index === STRESS_LAYERS - 1 ? 1 : 0.55, transform: "none" },
                { opacity: 0, transform: `translate(0, ${index % 2 === 0 ? 6 : -6}%) scale(0.96)` },
              ],
              timing: { delay: (STRESS_LAYERS - 1 - index) * step(exit), duration: exit - (STRESS_LAYERS - 1 - index) * step(exit), easing: ease },
            })),
            { hold: true },
          );
          scenes.push(scene);
          await scene.finished;
        },
        dispose() {
          for (const scene of scenes) scene.cancel();
          for (const layer of layers) layer.remove();
        },
      });
    },
  };
}

interface LabState {
  index: number;
  arrivalKey: string | null;
  late: boolean;
}

function LabStage({ space, arrivalKey, late }: { space: LabSpace; arrivalKey: string | null; late: boolean }) {
  const [ready, setReady] = useState(!late);
  useEffect(() => {
    if (!late) return undefined;
    const timer = window.setTimeout(() => setReady(true), LATE_ARRIVAL_MS);
    return () => window.clearTimeout(timer);
  }, [late]);
  usePortalArrival(arrivalKey, ready);
  return (
    <div style={{ display: "grid", alignContent: "start", gap: "var(--hub-space-3)", padding: "var(--hub-space-5)" }}>
      <h4 data-type="space-title" style={{ color: "var(--hub-text-primary)" }}>
        {space.name}
      </h4>
      {Array.from({ length: 5 }, (_, index) => (
        <div
          key={index}
          style={{
            blockSize: 14,
            inlineSize: `${90 - index * 11}%`,
            borderRadius: "var(--hub-radius-xs)",
            background: ready ? "var(--hub-line-default)" : "var(--hub-skeleton)",
          }}
        />
      ))}
      {ready ? null : (
        <span data-type="micro" style={{ color: "var(--hub-text-tertiary)" }}>
          {copy.labLoading}
        </span>
      )}
    </div>
  );
}

function PortalLab() {
  const [state, setState] = useState<LabState>({ index: 0, arrivalKey: null, late: false });
  const [slots, setSlots] = useState<[number, number]>([0, 1]);
  const current = useRef(0);
  const front = useRef(0);
  const sequence = useRef(0);
  const nav = useRef<HTMLDivElement>(null);
  const stage = useRef<HTMLDivElement>(null);
  const context = useRef<HTMLDivElement>(null);
  const chrome = useRef<HTMLDivElement>(null);
  const footer = useRef<HTMLDivElement>(null);
  const slotA = useRef<HTMLDivElement>(null);
  const slotB = useRef<HTMLDivElement>(null);
  const codes = useMemo(() => spaceCodes(LAB_SPACES), []);

  useLayoutEffect(() => {
    if (!nav.current || !stage.current || !context.current || !chrome.current || !footer.current || !slotA.current || !slotB.current) {
      return undefined;
    }
    setPortalRegions({
      nav: [nav.current, footer.current],
      stage: stage.current,
      context: context.current,
      chrome: chrome.current,
    });
    const unregister = registerPortalWorld(createWorldHandle([slotA.current, slotB.current]));
    return () => {
      unregister();
      setPortalRegions(null);
    };
  }, []);

  const travel = useCallback(async (name: LabName) => {
    const fromIndex = current.current;
    const toIndex = (fromIndex + 1) % LAB_SPACES.length;
    const back = 1 - front.current;
    // A peer portal keeps the world: it flies the destination's nav entry to the stage title.
    const peer = name === "peer";
    // The destination world goes into the back slot before Commit.
    if (!peer) {
      flushSync(() =>
        setSlots((previous) => {
          const next: [number, number] = [previous[0], previous[1]];
          next[back] = toIndex;
          return next;
        }),
      );
    }
    const entry = nav.current?.querySelectorAll<HTMLElement>("[data-type=\"nav-item\"]")[toIndex];
    const title = stage.current?.querySelector("h4")?.getBoundingClientRect();
    const origin = peer ? entry?.getBoundingClientRect() : undefined;
    const target = peer && title !== undefined ? new DOMRect(title.x, title.y, title.height, title.height) : undefined;
    sequence.current += 1;
    const arrivalKey = `lab:${LAB_SPACES[toIndex].id}:${sequence.current}`;
    const from = LAB_SPACES[fromIndex];
    const to = LAB_SPACES[toIndex];
    const req: PortalRequest = {
      kind: peer ? "peer" : "space",
      from: { place: from.place, label: from.name, code: codes.get(from.id), origin },
      to: {
        place: peer ? from.place : to.place,
        label: to.name,
        code: codes.get(to.id),
        target,
        facts: { members: to.members, channels: to.channels },
      },
      navigate: () => {
        current.current = toIndex;
        setState({ index: toIndex, arrivalKey, late: name === "late-arrival" });
      },
      arrivalKey,
    };
    const director =
      name === "stress" ? createStressDirector() : peer ? createPeerDirector(() => []) : createCrossfadeDirector();
    await portalEngine.travel(req, { director });
    if (!peer) front.current = back;
  }, [codes]);

  useEffect(() => {
    setPortalLab({ names: LAB_NAMES, travel: (name) => travel(LAB_NAMES.includes(name as LabName) ? (name as LabName) : "crossfade") });
    return () => setPortalLab(null);
  }, [travel]);

  const space = LAB_SPACES[state.index];
  const region: CSSProperties = {
    borderRadius: "var(--hub-radius-panel)",
    border: "1px solid var(--hub-line-subtle)",
    overflow: "hidden",
    minInlineSize: 0,
  };
  const slotStyle: CSSProperties = { position: "absolute", inset: 0 };
  return (
    <Block title={copy.lab}>
      <p data-type="caption" style={{ color: "var(--hub-text-secondary)" }}>
        {copy.labDetail}
      </p>
      <div style={{ display: "flex", flexWrap: "wrap", gap: "var(--hub-space-2)" }}>
        <HubButton variant="primary" onClick={() => void travel("crossfade")}>
          {copy.crossfade}
        </HubButton>
        <HubButton onClick={() => void travel("late-arrival")}>{copy.lateArrival}</HubButton>
        <HubButton onClick={() => void travel("stress")}>{copy.stress}</HubButton>
        <HubButton onClick={() => void travel("peer")}>{copy.peer}</HubButton>
      </div>
      <div
        data-part="portal-lab"
        className={anatomyClass(undefined, "portal-lab")}
        style={{ position: "relative", blockSize: "min(560px, 70vh)", borderRadius: "var(--hub-radius-stage)", overflow: "hidden" }}
      >
        <div ref={slotA} style={slotStyle} aria-hidden="true">
          <PlaceBlueprint place={LAB_SPACES[slots[0]].place} />
        </div>
        <div ref={slotB} style={slotStyle} aria-hidden="true">
          <PlaceBlueprint place={LAB_SPACES[slots[1]].place} />
        </div>
        <div
          style={{
            position: "absolute",
            inset: "var(--hub-space-3)",
            display: "grid",
            gridTemplateColumns: "200px minmax(0, 1fr) 220px",
            gridTemplateRows: "40px minmax(0, 1fr)",
            gap: "var(--hub-space-3)",
          }}
        >
          <div
            ref={chrome}
            style={{ ...region, gridColumn: "1 / -1", display: "flex", alignItems: "center", paddingInline: "var(--hub-space-3)", background: "var(--hub-surface-chrome-solid)" }}
          >
            <span data-type="kicker" style={{ color: "var(--hub-text-on-chrome)" }}>
              {codes.get(space.id)} {"\u00b7"} {space.name}
            </span>
          </div>
          <div style={{ display: "grid", gridTemplateRows: "minmax(0, 1fr) auto", gap: "var(--hub-space-2)", minBlockSize: 0 }}>
            <div ref={nav} style={{ ...region, background: "var(--hub-surface-nav-solid)", padding: "var(--hub-space-3)", display: "grid", alignContent: "start", gap: "var(--hub-space-2)" }}>
              <span data-type="section-label" style={{ color: "var(--hub-text-secondary)" }}>
                {copy.labNav}
              </span>
              {LAB_SPACES.map((entry, index) => (
                <span
                  key={entry.id}
                  data-type="nav-item"
                  style={{
                    color: index === state.index ? "var(--hub-text-primary)" : "var(--hub-text-secondary)",
                    background: index === state.index ? "var(--hub-surface-selected)" : "transparent",
                    borderRadius: "var(--hub-radius-row)",
                    paddingInline: "var(--hub-space-2)",
                  }}
                >
                  {codes.get(entry.id)} {entry.name}
                </span>
              ))}
            </div>
            <div ref={footer} style={{ ...region, background: "var(--hub-voice-panel-bg)", padding: "var(--hub-space-2)" }}>
              <span data-type="caption" style={{ color: "var(--hub-voice-panel-fg)" }}>
                {copy.labFooter}
              </span>
            </div>
          </div>
          <div ref={stage} style={{ ...region, background: "var(--hub-surface-reading-solid)" }}>
            <LabStage key={state.arrivalKey ?? "start"} space={space} arrivalKey={state.arrivalKey} late={state.late} />
          </div>
          <div ref={context} style={{ ...region, background: "var(--hub-surface-aside-solid)", padding: "var(--hub-space-3)", display: "grid", alignContent: "start", gap: "var(--hub-space-2)" }}>
            <span data-type="section-label" style={{ color: "var(--hub-text-secondary)" }}>
              {copy.labContext}
            </span>
            <span data-type="body" data-numeric="" style={{ color: "var(--hub-text-body)" }}>
              {space.members} {copy.labMembers}
            </span>
            <span data-type="body" data-numeric="" style={{ color: "var(--hub-text-body)" }}>
              {space.channels} {copy.labChannels}
            </span>
          </div>
        </div>
      </div>
      <PortalHost />
    </Block>
  );
}

// ---------------------------------------------------------------------------

export function ArtSection() {
  return (
    <section
      data-scope="gallery-art"
      className={anatomyClass("gallery-art", undefined)}
      aria-labelledby="gallery-art-title"
      style={{ display: "grid", gap: "var(--hub-space-8)", padding: "var(--hub-space-6)" }}
    >
      <header style={{ display: "grid", gap: "var(--hub-space-1)" }}>
        <h2 id="gallery-art-title" data-type="page-title" style={{ color: "var(--hub-text-primary)" }}>
          {copy.title}
        </h2>
        <p data-type="body" style={{ color: "var(--hub-text-secondary)" }}>
          {copy.detail}
        </p>
      </header>
      <PortalLab />
      <PlacesGallery />
      <Block title={`${copy.landmarks} (${LANDMARK_KINDS.length})`}>
        <div style={grid(150)}>
          {LANDMARK_KINDS.map((kind) => (
            <LandmarkTile key={kind} kind={kind} />
          ))}
        </div>
      </Block>
      <Block title={`${copy.avatars} (${PEOPLE.length})`}>
        <div style={grid(120)}>
          {PEOPLE.map((name, index) => (
            <AvatarTile key={`person-${index}`} name={name} seed={`account-${String(index + 1).padStart(2, "0")}-k7f2`} />
          ))}
        </div>
      </Block>
      <Block title={`${copy.emptyArt} (${EMPTY_ART_KINDS.length})`}>
        <EmptyArtGallery />
      </Block>
      <Block title={copy.codes}>
        <CodesGallery />
      </Block>
    </section>
  );
}
