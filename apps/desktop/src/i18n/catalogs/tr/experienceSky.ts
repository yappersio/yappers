// Turkish catalog mirror of ../en/experienceSky.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const experienceSkyMessages: MessageCatalog["experienceSky"] = {
  header: {
    refreshing: "Yeti\u015fiyor\u2026",
    failed: "Yenilenemedi",
    encrypted: "Uçtan uca şifreli",
  },
  channelStart: "#{name} kanal\u0131na ho\u015f geldin",
  portal: {
    members: (count: number) => `${count} \u00fcye`,
    channels: (count: number) => `${count} kanal`,
  },
};
