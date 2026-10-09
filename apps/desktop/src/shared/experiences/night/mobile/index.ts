// Night Transit's phone kit: its condensed sign face. On Windows the skin's stacks start with the
// local Bahnschrift faces; a phone has none, so the bundled Hub Bahnschrift (Saira, with its width
// axis for the roles' 75 % stretch) comes first. Loaded lazily, only by the mobile runtime.

import type { MobileKit } from "../../../theme/mobileKit";

const SIGN = '"Hub Bahnschrift", "Inter", system-ui, sans-serif';

export const nightMobileKit: MobileKit = {
  fonts: {
    "--night-font-display": SIGN,
    "--night-font-sign": SIGN,
  },
};
