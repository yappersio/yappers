// Turkish catalog mirror of ../en/experienceLens.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const experienceLensMessages: MessageCatalog["experienceLens"] = {
  header: {
    here: (formatted: string) => `${formatted} ki\u015fi burada`,
    refreshing: "Yenileniyor\u2026",
    failed: "Yenilenemedi",
  },
  peek: {
    here: "Buradas\u0131n",
  },
  channelStart: {
    title: "#{name} kanal\u0131na ho\u015f geldin",
    body: "Bu kanal \u00fcyelerinin cihazlar\u0131nda ya\u015far ve ikiniz her kar\u015f\u0131la\u015ft\u0131\u011f\u0131n\u0131zda e\u015fitlenir.",
  },
  portal: {
    members: (count: number) => `${count} \u00fcye`,
    channels: (count: number) => `${count} kanal`,
    encrypted: "U\u00e7tan uca \u015fifreli",
    id: (code: string) => `K\u0130ML\u0130K ${code}`,
  },
};
