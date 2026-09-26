// A `mockup-<exp>` preview world's device-local state (its Space places and
// its Dock document), seeded by `previewBackend.ts` before the preview backend
// mounts anything. Kept apart from that entry module so it can be tested
// without the router.

import {
  MOCKUP_EXPERIENCES,
  previewIds,
  type PreviewScenarioName,
} from "../../e2e/preview/index.mjs";
import type { DockLayout } from "../state/layout/schema";
import { seedPreviewDock, seedPreviewPushToTalkKey, seedPreviewSpaceArt } from "./previewLook";

/** Every `mockup-<exp>` world's own Dock folder holding its accepted contacts, out of the way of its five-or-so Spaces. */
const MOCKUP_PEOPLE_FOLDER_ID = "mockup-people";

/**
 * A `mockup-<exp>` world's own Space places and Dock document, seeded before
 * `installPreviewBackend` mounts anything else. None of the six concept
 * mockups (docs/design/mockups) show a switcher item for a person or a
 * device: this account's devices are already zeroed for a mockup world
 * (`scenarios.mjs`'s `readySnapshot`), but its contacts stay -- message
 * authors, voice participants and the member panel all need them to show a
 * real name instead of an account id prefix (`fixtures/mockups.mjs`'s own
 * comment). `DesktopShell`'s own mount effect still reconciles every accepted
 * contact into the Dock (design-system 9.5, owner decision D12: the Dock
 * merges into the switcher) -- that is real product behaviour, not a preview
 * seam this module can skip -- so the best this seed can do is keep that
 * reconcile from scattering them across the rail: it pre-claims each Space
 * (in the mockup's own switcher order) individually, and every contact
 * together inside one folder, so reconcile finds nothing left "missing" to
 * scatter as loose, unfoldered icons.
 */
export function seedMockupLocalState(scenario: PreviewScenarioName): void {
  if (!scenario.startsWith("mockup-")) return;
  const experience = MOCKUP_EXPERIENCES[scenario.slice("mockup-".length)];
  if (experience === undefined) return;
  seedPreviewSpaceArt(
    Object.fromEntries(
      Object.entries(experience.places).map(([spaceKey, place]) => [previewIds.space(spaceKey), place]),
    ),
  );
  const dock: DockLayout = {
    pinned: [],
    order: [
      ...experience.switcherOrder.map((spaceKey) => ({
        kind: "space" as const,
        spaceId: previewIds.space(spaceKey),
      })),
      { kind: "folder" as const, folderId: MOCKUP_PEOPLE_FOLDER_ID },
    ],
    folders: {
      [MOCKUP_PEOPLE_FOLDER_ID]: {
        label: "People",
        children: experience.contacts.map((contact) => ({
          kind: "contact" as const,
          accountId: contact.accountId,
        })),
      },
    },
    preferences: { placement: "left", density: "comfortable" },
  };
  seedPreviewDock(previewIds.localAccountId, dock);
  // Every mockup that names a bound push-to-talk key at all names "V"
  // (night's own vfoot hint); night is the only one of the six whose local
  // viewer currently has push-to-talk on (`localPushToTalk`, wired into
  // `voice.pushToTalk` by `scenarios.mjs` separately from this device-local
  // seam).
  seedPreviewPushToTalkKey(experience.localPushToTalk === true ? "KeyV" : null);
}
