// Turkish catalog mirror of ../en/experienceSky.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const experienceSkyMessages: MessageCatalog["experienceSky"] = {
  header: {
    refreshing: "Eşitleniyor…",
    failed: "Yenilenemedi",
  },
  portal: {
    members: (count: number) => `${count} \u00fcye`,
    channels: (count: number) => `${count} kanal`,
  },
};
