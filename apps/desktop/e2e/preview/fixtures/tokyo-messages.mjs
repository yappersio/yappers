// Tokyo Crew's channel history, oldest first: `[author, minutesAgo, text,
// extra]`. `text` is `null` for an attachment-only message; `extra` marks an
// edit, a deletion, attachments, a content marker (`content`) or the local
// account's delivery tick (`delivery`, otherwise "delivered" for its own
// messages). Turkish letters are escaped to keep the source ASCII.

const itinerary = {
  file: "kamakura-itinerary.pdf",
  type: "application/pdf",
  bytes: 184_220,
  state: "not_downloaded",
};
/** A large file whose download runs for a while in the preview (test 0.0.1 #10-#12). */
const synth = {
  file: "5 Synth.wav",
  type: "audio/wav",
  bytes: 33_554_432,
  state: "not_downloaded",
};
const crossing = {
  file: "shibuya-crossing.jpg",
  type: "image/jpeg",
  bytes: 2_481_337,
  state: "available",
};
const izakayaMenu = {
  file: "izakaya-menu.png",
  type: "image/png",
  bytes: 734_912,
  state: "available",
};

export const TOKYO_MESSAGES = {
  general: [
    ["aiko", 1510, "Morning crew! Who's still up for Kamakura on Saturday?"],
    ["kenji", 1508, "Me. Bringing the Pentax, obviously"],
    ["sofia", 1502, "In! What time is the train from Shinjuku?"],
    ["aiko", 1499, "Shonan-Shinjuku line, 8:12. Meet at the south exit (timetable: https://timetable.example.com/shonan)"],
    ["deniz", 1490, "8:12 on a Saturday is a crime but fine, I'll be there"],
    ["mert", 1485, "lol same"],
    ["elif", 1470, "Can someone send me the itinerary again? Lost it in the scroll"],
    ["aiko", 1466, "Here you go", { attachments: [itinerary], pinned: true }],
    ["aiko", 1465, "Great Buddha first, then Hase-dera, then we eat our way down Komachi-dori"],
    ["elif", 1440, "Perfect, thank you!"],
    ["kenji", 1320, "Shot some test rolls in Shibuya tonight"],
    ["kenji", 1319, null, { attachments: [crossing] }],
    ["kenji", 1318, "Portra 400, pushed one stop"],
    ["sofia", 1310, "That crossing shot is unreal"],
    ["mert", 1305, "print it and put it in the hub office"],
    ["deniz", 1290, "We don't have an office, Mert"],
    ["mert", 1288, "we will. manifesting it"],
    ["elif", 1200, null, { content: "deleted" }],
    ["elif", 1199, "Wrong channel, sorry!"],
    [
      "aiko",
      780,
      "Reminder: karaoke is booked for 9pm Friday, Big Echo in Shinjuku",
      { edited: true, pinned: true },
    ],
    ["sofia", 776, "Is there a Turkish song in their catalogue? Asking for Elif"],
    ["elif", 772, "Tarkan. Always Tarkan. \u015e\u0131mar\u0131k is non-negotiable"],
    ["deniz", 770, "Kesinlikle. I'll do the backing vocals"],
    ["kenji", 700, "I'm bringing ear plugs"],
    ["aiko", 420, "Weather check: sunny Saturday, 24 degrees. Forecast: https://weather.example.com/kamakura"],
    ["sofia", 418, "Finally"],
    ["mert", 415, "sunscreen people. I'm looking at you Kenji"],
    ["kenji", 414, "one time. ONE time"],
    [
      "elif",
      300,
      "G\u00fcnayd\u0131n! Coffee before the train? There's a Blue Bottle near the south exit",
    ],
    ["deniz", 298, "Yes please, oat flat white"],
    ["aiko", 297, "Drip coffee for me, black"],
    ["sofia", 295, "Matcha latte"],
    ["mert", 294, "whatever is biggest"],
    ["elif", 290, "Writing it all down..."],
    ["aiko", 120, "@Deniz can you grab the IC cards from my desk before you leave?"],
    ["deniz", 118, "On it"],
    ["kenji", 95, "Found an izakaya in Kamakura with 4.6 stars that fits all of us: https://izakaya.example.com/kamakura"],
    ["kenji", 94, "Menu attached", { attachments: [izakayaMenu] }],
    ["sofia", 90, "Is it vegetarian friendly?"],
    ["kenji", 89, "They have a tofu course, so yes", { forwarded: true }],
    ["mert", 60, "booking it for 7?"],
    ["aiko", 58, "7 works. Under Tanaka please"],
    ["mert", 55, "done, booked for 7"],
    ["elif", 30, "Mert, ellerine sa\u011fl\u0131k"],
    ["mert", 28, "rica ederim"],
    ["sofia", 12, "See you all at 8. Don't be late, Deniz"],
    ["deniz", 5, "I will be there at 8:11, as tradition demands", { delivery: "sent" }],
    ["aiko", 2, "Classic"],
  ],
  "trip-planning": [
    ["aiko", 2900, "Starting a thread for the Kyoto trip in November"],
    ["aiko", 2899, "Dates so far: Nov 14 to Nov 17. Shout if that clashes"],
    ["sofia", 2880, "Works for me"],
    ["deniz", 2870, "Same, already asked for the days off"],
    ["kenji", 2600, "Can we do Fushimi Inari at sunrise? The light is ridiculous"],
    ["mert", 2590, "sunrise. voluntarily. ok"],
    ["elif", 2400, "I found a machiya near Gion that sleeps six"],
    ["elif", 2399, "Around 18k yen a night each"],
    ["aiko", 2300, "Booking it before it disappears"],
    ["sofia", 1800, "Who's in for Arashiyama on day two?"],
    ["kenji", 1790, "Me. Recorded the bell at Hase-dera last time", { attachments: [synth] }],
    ["mert", 1780, "me, but not at sunrise"],
    ["aiko", 900, "Shinkansen tickets are on sale next Monday, I'll grab a block of six"],
    ["elif", 880, "You're the best"],
  ],
  "food-spots": [
    ["kenji", 3000, "Tsuta in Sugamo for ramen, trust me"],
    ["elif", 2950, "Adding it to the list"],
    ["sofia", 1600, "Tempura Kondo was worth every yen"],
    ["mert", 900, "Afuri in Ebisu at 2am is a religious experience"],
    ["aiko", 600, "Omoide Yokocho for yakitori after karaoke"],
    ["aiko", 45, "@Deniz you still owe us that simit place recommendation"],
    // A member mention with a stable reference (#220): "@Sofi" was Sofia's name when it was
    // written; the chip shows her current name and opens her profile.
    ["kenji", 30, "@Sofi Tsuta opens at 11, be there early", { mentions: [["sofia", "@Sofi"]] }],
  ],
  announcements: [
    ["aiko", 9000, "Welcome to Tokyo Crew! Read #rules-and-faq before posting"],
    ["aiko", 4300, "Kyoto trip dates are set: Nov 14 to Nov 17"],
    ["aiko", 70, "Kamakura day trip is on. Train leaves Shinjuku at 8:12 Saturday"],
  ],
  "rules-and-faq": [
    [
      "aiko",
      9100,
      "1. Be kind. 2. Photos go in #general with credit. 3. No spoilers for anime nights",
    ],
    ["aiko", 9090, "Trip costs are split evenly unless we agree otherwise"],
  ],
  mods: [
    ["aiko", 3000, "Private channel for trip logistics and anything money related"],
    ["kenji", 2980, "Got it. Two join requests came in this week"],
    ["deniz", 2970, "I'll look at them tonight"],
    ["aiko", 150, "We banned that spam account again, heads up"],
  ],
  "polls-open": [
    ["aiko", 240, "Poll: Saturday dinner? (update to vote)", { poll: {
      question: "Saturday dinner?",
      options: [
        { text: "Izakaya in Komachi-dori", count: 4, chosen: false },
        { text: "Ramen near the station", count: 2, chosen: false },
        { text: "Cook at the hostel", count: 1, chosen: false },
      ],
      multiple: false, showVoters: true, endsAtMs: null, endedAtMs: null,
      totalVotes: 6, myChoices: 0, canVote: true, canEnd: true,
    } }],
  ],
  "polls-voted": [
    ["kenji", 230, "Poll: Which camera comes along? (update to vote)", { poll: {
      question: "Which camera comes along?",
      options: [
        { text: "Pentax 67", count: 3, chosen: true },
        { text: "Fuji X100V", count: 5, chosen: false },
        { text: "Phone only", count: 1, chosen: false },
      ],
      multiple: true, showVoters: true, endsAtMs: null, endedAtMs: null,
      totalVotes: 7, myChoices: 1, canVote: true, canEnd: true,
    } }],
  ],
  "polls-ended": [
    ["sofia", 220, "Poll: First stop after the train? (update to vote)", { poll: {
      question: "First stop after the train?",
      options: [
        { text: "Great Buddha", count: 8, chosen: false },
        { text: "Hase-dera", count: 3, chosen: false },
        { text: "Coffee first", count: 6, chosen: true },
      ],
      multiple: false, showVoters: true, endsAtMs: null, endedAtMs: 1_700_000_000_000,
      totalVotes: 12, myChoices: 4, canVote: false, canEnd: false,
    } }],
  ],
  "polls-counts": [
    ["mert", 210, "Poll: Karaoke set list? (update to vote)", { poll: {
      question: "Karaoke set list?",
      options: [
        { text: "Tarkan only", count: 2, chosen: false },
        { text: "Anime openings", count: 3, chosen: true },
        { text: "Let Elif decide", count: 4, chosen: false },
      ],
      multiple: true, showVoters: false, endsAtMs: null, endedAtMs: null,
      totalVotes: 5, myChoices: 2, canVote: true, canEnd: false,
    } }],
  ],
  welcome: [
    ["aiko", 9200, "Say hi and tell us your favourite konbini snack"],
    ["noah", 400, "Hi all! Noah here, moved to Nakameguro last month. Tamago sando forever"],
  ],
};
