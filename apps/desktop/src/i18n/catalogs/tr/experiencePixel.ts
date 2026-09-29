// Turkish catalog mirror of ../en/experiencePixel.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const experiencePixelMessages: MessageCatalog["experiencePixel"] = {
  encryption: {
    short: "E2E",
    full: "U\u00e7tan uca \u015fifreli",
  },
  skyline: {
    create: "Yeni",
    join: "Kat\u0131l",
  },
  place: {
    refreshing: "Yenileniyor",
    refreshFailed: "Yenilenemedi",
    retry: "Yeniden dene",
    hereNow: (count: string) => `${count} ki\u015fi burada`,
    members: (_count: number, shown: string) => `${shown} \u00fcye`,
  },
  peek: {
    channels: (count: number) => `${count} kanal`,
    unread: (count: number) => `${count} okunmam\u0131\u015f`,
    voice: "Burada ses a\u00e7\u0131k",
    owner: "Sahibi",
  },
  channelStart: {
    welcome: "#{name} kanal\u0131na ho\u015f geldin",
    body: "{space} i\u00e7inde bu kanal\u0131n ba\u015f\u0131. Mesajlar u\u00e7tan uca \u015fifrelidir ve \u00fcyelerin cihazlar\u0131nda durur.",
  },
  linkMap: {
    you: "Sen",
    more: (count: number) => `+${count}`,
    pathDirect: "do\u011frudan",
    pathRelayed: "bir r\u00f6le \u00fczerinden",
    pathConnecting: "ba\u011flan\u0131yor",
    pathOnline: "\u00e7evrimi\u00e7i, canl\u0131 ba\u011flant\u0131 yok",
    yourDevice: "senin cihaz\u0131n",
  },
  portal: {
    entering: "Giri\u015f",
    channels: (count: number) => `${count} kanal`,
    members: (count: number) => `${count} \u00fcye`,
  },
};
