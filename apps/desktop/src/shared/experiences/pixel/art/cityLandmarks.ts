import { BLINK, LIT, type LandmarkSprite } from "./sprites";

// Original city silhouettes in the skyline's shared materials (see `sprites.ts`): a 1-px ink
// outline around solid masses, light from the top left, thin members left unoutlined.
export const CITY_LANDMARKS = {
  "harbour-crane": {
    palette: { E: "#e8704f", H: "#fffdf4", J: "#3f5a6d", L: "#8fc3ea", R: "#d9482b", U: "#ffd66e", W: "#f7f2e4", Y: "#f0b429", Z: BLINK, a: "#56697a", k: "#1b2530", r: "#9b2d1a", w: "#cfc6b2", y: "#c48a12" },
    lit: { Z: LIT.blink },
    rows: [
      "..............Z......", "............aaay.....", "......aaaaaaY..y.....",
      ".kkaaakkkkkYkkkkykkk.", "kUYYYYYYYYYYYYYYYYYyk", "kyyyyyyyyyyyyyyyyyyyk",
      ".kkkJJkkkkkHWWWWwkkk.", "....aa....kHWLLWwk...", "....aa....kkkwwwkk...",
      "..kkkkkk..kYykkkYyk..", ".kERrRrrk.kYykkkYyk..", ".kERrRrrk.kYYYYYYyk..",
      "..kkkkkk..kYykkkYyk..", "..........kYyk.kYyk..", "..........kYyk.kYyk..",
      "..........kYyk.kYyk..", ".........kaJJakaJJak.", "..........kkkk.kkkk..",
    ],
  },
  "castle-keep": {
    palette: { H: "#fffdf4", I: "#cfd6dc", R: "#d9482b", S: "#e6ddc6", U: "#ffd66e", W: "#f7f2e4", a: "#56697a", k: "#1b2530", q: "#8a7f69", r: "#9b2d1a", s: "#b3a88f", w: "#cfc6b2" },
    rows: [
      ".........IRRR......", ".........arr.......", "..kk..kk.akk..kkk..",
      ".kHSkkWSkkWSkkWSsk.", ".kHSSSSSSSSSSSSSsk.", ".kHSsSSsSSsSSsSSsk.",
      "..kwwwwwwwwwwwwwwk.", "..kHSSSSSSSSSSSsk..", "..kHSskSSsSSksSsk..",
      "..kHSSUSSSSSUSSsk..", "..kHSSSSSSSSSSSsk..", "..kHsSSsSSsSSsSsk..",
      "..kHSSSSkkkSSSSsk..", "..kHSSSkqqqkSSSsk..", "..kHSsSkqqqkSsSsk..",
      ".kHSSSSkqqqkSSSSsk.", ".kHSSSSkqqqkSSSSsk.", "..kkkkk.kkk.kkkkk..",
    ],
  },
  library: {
    palette: { H: "#fffdf4", S: "#e6ddc6", U: "#ffd66e", W: "#f7f2e4", k: "#1b2530", s: "#b3a88f", w: "#cfc6b2" },
    rows: [
      ".....................", "..........k..........", "........kkHkk........",
      "......kkHHWWwkk......", "....kkHHWWWWWwwkkk...", "..kkHWWWWkUkWWWwwwkk.",
      ".kHHWWWWWWWWWWWWWwwwk", "kHWWWWWWWWWWWWWWWWWwk", ".kssssssssssssssssssk",
      ".kHSkHSkHSkHSkHSkHsk.", ".kHSkHSkHSkHSkHSkHsk.", ".kHSkHSkHSkHSkHSkHsk.",
      ".kHSkHSkHSkHSkHSkHsk.", ".kHSkHSkHSkHSkHSkHsk.", "kSSSSSSSSSSSSSSSSSSsk",
      "SSSSSSSSSSSSSSSSSSSSs", "kkkkkkkkkkkkkkkkkkkkk",
    ],
  },
  "market-hall": {
    palette: { E: "#e8704f", H: "#fffdf4", R: "#d9482b", U: "#ffd66e", W: "#f7f2e4", k: "#1b2530", r: "#9b2d1a", w: "#cfc6b2" },
    rows: [
      "..........k..........", ".........kEk.........", "........kERrk........",
      ".......kERRRrk.......", "......kERrRrRrk......", ".....kERRkUkRRrk.....",
      "....kERrRrRrRrRrk....", "...kERRRRRRRRRRRrk...", "..kERrRrRrRrRrRrRrk..",
      ".kErrrrrrrrrrrrrrrrk.", ".kHWWWWWWWWWWWWWWWwk.", ".kHWkkWWkkWWWkkWWkwk.",
      ".kHkUUkkUUkWkUUkkUwk.", ".kHkUUkkUUkWkUUkkUwk.", ".kHWWWWWWWWWWWWWWWwk.",
      "kwwwwwwwwwwwwwwwwwwwk", ".kkkkkkkkkkkkkkkkkkk.",
    ],
  },
  ferry: {
    palette: { A: "#8e9aa5", B: "#5c9bd6", E: "#e8704f", H: "#fffdf4", I: "#cfd6dc", L: "#8fc3ea", R: "#d9482b", V: "#a9d2f0", W: "#f7f2e4", a: "#56697a", k: "#1b2530", r: "#9b2d1a", w: "#cfc6b2" },
    rows: [
      ".........................", "..............I..........", "..............a..........",
      "..........kk..a..........", ".........kERk.a..........", ".......kkkkkkkak.........",
      "......kHWWWWWWWwk........", "...kkkkHLWLWLWLwkkkkkk...", "..kHWWWWWWWWWWWWWWWWWwk..",
      "..kHLWLWLWLWLWLWLWLWLwkk.", ".kIAAAAAAAAAAAAAAAAAAAAak", "..kERRRRRRRRRRRRRRRRRrkk.",
      "...krrrrrrrrrrrrrrrrrk...", "VVBBBBVVBBBBVVBBBBVVBBBBV",
    ],
  },
  stadium: {
    palette: { H: "#fffdf4", R: "#d9482b", U: "#ffd66e", W: "#f7f2e4", X: "#8fae62", a: "#56697a", k: "#1b2530", w: "#cfc6b2", x: "#6b8b4d" },
    rows: [
      ".kkk.............kkk.", ".UUU.............UUU.", "..a...............a..",
      "..a...............a..", "..a......kkk......a..", "..a.kkkkkHWWkkkkk.a..",
      "..akHHHRRRRRRRWWWka..", ".kaHRRHxxXXxxXWRRWak.", "kWWRWXXxxXXxxXXxwRwwk",
      "kWRWxXXxxHHHxXXxxwRwk", "kWRWWXXxxXXxxXXxwwRwk", "kWWRWWWxxXXxxXwwwRwwk",
      ".kWWRRWWWWwwwwwRRwwk.", "..kkwwwRRRRRRRwwwkk..", "....kkkkkwwwkkkkk....",
    ],
  },
  dam: {
    palette: { B: "#5c9bd6", H: "#fffdf4", I: "#cfd6dc", J: "#3f5a6d", S: "#e6ddc6", V: "#a9d2f0", X: "#8fae62", a: "#56697a", k: "#1b2530", s: "#b3a88f", x: "#6b8b4d" },
    rows: [
      ".....................", "..x..kkkkkkkkkkk..x..", ".xXJkIIIIIIIIIIIkaXx.",
      "xXJaHSSSSSSSSSSSsJaXx", "aJaaHSSSSSSSSSSSsaaaa", "JaaaHSkSSkSSSkSSsaaaJ",
      "aaaHSSVSSVSSSVSSSsaJa", "aaaHSSVSSVSSSVSSSsJaa", "aaJHSSVSSVSSSVSSSsaaa",
      "aJHSSSVSSVSSSVSSSSsaa", "JaHSSSVSSVSSSVSSSSsaJ", "aaHSSSVSSVSSSVSSSSsJa",
      "aHSSSSVSSVSSSVSSSSSsa", "aHSSSSVSSVSSSVSSSSSsa", "BBBBBBVBBVBBBVBBBBBBB",
      "BBVVBBBBBVVBBBBBVVBBB",
    ],
  },
  "rocket-pad": {
    palette: { A: "#8e9aa5", E: "#e8704f", H: "#fffdf4", I: "#cfd6dc", J: "#3f5a6d", R: "#d9482b", U: "#ffd66e", W: "#f7f2e4", Y: "#f0b429", Z: BLINK, a: "#56697a", k: "#1b2530", r: "#9b2d1a", w: "#cfc6b2", y: "#c48a12" },
    lit: { Z: LIT.blink },
    rows: [
      "...Z......k......", "..AJa....kEk.....", "..A.a...kERrk....",
      "..AJa...kHWwk....", "..A.a..kHWWWwk...", "..AJaaaaHWkWwk...",
      "..A.a..kHWWWwk...", "..AJa..kHWWWwk...", "..A.a..kERRRrk...",
      "..AJaaaaHWWWwk...", "..A.a..kHWWWwk...", "..AJa.kEHWWWwrk..",
      "..A.akERHWWWwRrk.", "..AJakERkaaakRrk.", "..A.a.kkkUYykkk..",
      "..AJakkkkYUYkkkk.", ".kIAAAAAAAAAAAAak", "..kkkkkkkkkkkkkk.",
    ],
  },
  "radio-telescope": {
    palette: { A: "#8e9aa5", H: "#fffdf4", I: "#cfd6dc", J: "#3f5a6d", S: "#e6ddc6", U: "#ffd66e", W: "#f7f2e4", Z: BLINK, a: "#56697a", k: "#1b2530", s: "#b3a88f", w: "#cfc6b2" },
    lit: { Z: LIT.blink },
    rows: [
      "..Z...............", "...IA....kkkkk....", "...Aaa..kHHHHIk...",
      ".....AakHWWWWIak..", "......AaWWwwWIak..", ".....kHAawwwWIak..",
      "....kHWWwwwWIaak..", "....kHWwwwwwIaJk..", "...kHWwwwwwIaJk...",
      "...kHWWWWwIaJk....", "...kHIWWIIaJk.....", "....kIIIaaJk......",
      ".....kaaaAAak.....", "......kIAAAak.....", "....kkIAkUkAak....",
      "...kHSSSSSSSSsk...", "..kHSSSSSSSSSSsk..", "...kkkkkkkkkkkk...",
    ],
  },
  "oil-rig": {
    palette: { B: "#5c9bd6", H: "#fffdf4", J: "#3f5a6d", L: "#8fc3ea", U: "#ffd66e", V: "#a9d2f0", W: "#f7f2e4", Y: "#f0b429", Z: BLINK, a: "#56697a", b: "#2b70b1", k: "#1b2530", w: "#cfc6b2", y: "#c48a12" },
    lit: { Z: LIT.blink },
    rows: [
      "..........Z........", ".........Yyy.......", ".........Yay.......",
      ".........Y.y.......", "........Yyyyy......", "........Y.a.y.....Y",
      "........Y...y....U.", ".......Yyyyyyy...a.", "..kkkk.Y..a..y..a..",
      ".kHWWwkY.....y.a...", ".kHLWwYyyyyyyyakkk.", "kUYYYYYYYYYYYYYYYyk",
      "kyyyyyyyyyyyyyyyyyk", ".kkaJkkkkaJkkkkaJk.", "...aJJJJJJJJJJJJJ..",
      "...aJ....aJ....aJ..", "VVBaJBVVBaJBVVBaJBV", "bbbVbbbbbVbbbbbVbbb",
    ],
  },
  "train-station": {
    palette: { F: "#e08a66", H: "#fffdf4", I: "#cfd6dc", J: "#3f5a6d", T: "#c0603f", U: "#ffd66e", W: "#f7f2e4", a: "#56697a", k: "#1b2530", t: "#8e3f2a", w: "#cfc6b2" },
    rows: [
      ".....................", "..........k..........", ".........kIk.........",
      "........kFTtk........", ".......kFTTTtk.......", ".......kHWWWwk.......",
      ".......kHHkWwk.......", "..kkkkkkHHkWwkkkkkk..", ".kFTTTTTHWWWwTTTTTtk.",
      "kFTTTTTTTTTTTTTTTTTtk", "ktttttttttttttttttttk", "kHWWWWWWWWWWWWWWWWWwk",
      "kHWkUWkUWkkkWkUWkUWwk", "kHWkUWkUWkJkWkUWkUWwk", "kHWWWWWWWkJkWWWWWWWwk",
      ".kkkkkkkk.k.kkkkkkkk.", "ataataataataataataata",
    ],
  },
  pyramid: {
    palette: { N: "#f3e6c4", U: "#ffd66e", k: "#1b2530", m: "#a8905f", n: "#cdb382", q: "#8a7f69" },
    rows: [
      "..........U..........", ".........knk.........", "........kNnmk........",
      ".......kNnnmmk.......", "......kNNNnmmmk......", ".....kNnNNnqmmmk.....",
      "....kNNNNNnmmmmmk....", "...kNnNNNnnmmqmmmk...", "..kNNNNNNNnmmmmmmmk..",
      ".kNnNNNnNNkqmmmqmmmk.", "kNNNNNNNNNkmmmmmmmmmk", ".NNNnNNNnNNNnNNNnNNN.",
    ],
  },
  aqueduct: {
    palette: { B: "#5c9bd6", H: "#fffdf4", S: "#e6ddc6", V: "#a9d2f0", k: "#1b2530", s: "#b3a88f" },
    rows: [
      "kkkkkkkkkkkkkkkkkkkkkkk", "BVVVBVVVBVVVBVVVBVVVBVV", "SSSSSSSSSSSSSSSSSSSSSSS",
      "sssssssssssssssssssssss", "HssSSssSSssSSssSSssSSss", "HkkHskkHskkHskkHskkHskk",
      "HkkHskkHskkHskkHskkHskk", "sssssssssssssssssssssss", "HSSSSSSSSSSSSSSSSSSSSSs",
      "HSskkkHSSskkkHSSskkkHSs", "Hsk...kHsk...kHsk...kHs", "Hsk...kHsk...kHsk...kHs",
      "Hsk...kHsk...kHsk...kHs", "Hsk...kHsk...kHsk...kHs", "kkkkkkkkkkkkkkkkkkkkkkk",
      "VVBBBVVBBBVVBBBVVBBBVVB",
    ],
  },
  "cable-car": {
    palette: { A: "#8e9aa5", E: "#e8704f", J: "#3f5a6d", L: "#8fc3ea", R: "#d9482b", a: "#56697a", k: "#1b2530", r: "#9b2d1a" },
    rows: [
      "...................aa", "...............aAaa..", "...........aaaAJ.....",
      ".......aaaa....J.....", "...AAAAAAa.....J.....", "aaa..A.a.......J.....",
      ".....AJa....kkkJkk...", ".....A.a...kERRRRrk..", "....A.J.a.kELLRLLRrk.",
      "....A...a.kELLRLLRrk.", "....A.J.a.kERRRRRRrk.", "....A...a.krrrrrrrrk.",
      "...A..J..a.kkkkkkkk..", "...A.....a...........", "...A..J..a...........",
      "..Aaaaaaaaa..........",
    ],
  },
  "coastal-beacon": {
    palette: { A: "#8e9aa5", B: "#5c9bd6", E: "#e8704f", H: "#fffdf4", I: "#cfd6dc", J: "#3f5a6d", R: "#d9482b", V: "#a9d2f0", W: "#f7f2e4", Z: BLINK, a: "#56697a", k: "#1b2530", r: "#9b2d1a", w: "#cfc6b2" },
    lit: { Z: "#ffd66e" },
    rows: [
      ".......k.......", "......kak......", ".....kERrk.....",
      "....kERRRrk....", ".....kZZZk.....", "....kkZZZkk....",
      "...kIAAAAAak...", "....kkHWwkk....", ".....kHWwk.....",
      "....kHWWWwk....", "....kHWkWwk....", "....kHWWWwk....",
      "...kHWWWWWwk...", "...kHWWWWWwk...", "...kHWWkWWwk...",
      "..kHWWWkWWWwk..", ".kIAAAAAAAAAak.", "kIAAaAAAJAAAaak",
      "VVBBBVVBBBVVBBB",
    ],
  },
  campsite: {
    palette: { E: "#e8704f", J: "#3f5a6d", R: "#d9482b", T: "#c0603f", U: "#ffd66e", X: "#8fae62", Y: "#f0b429", Z: BLINK, g: "#4e6b38", k: "#1b2530", r: "#9b2d1a", t: "#8e3f2a", x: "#6b8b4d" },
    lit: { Z: "#ffd66e" },
    rows: [
      ".....................", "..................k..", "......k..........kXk.",
      ".....kEk........kXXxk", "....kERrk.......kXXxk", "...kERRrrk.....kXXxxg",
      "...kERRrrk.....kXXxxg", "..kERRRrrrk...kXXxxxg", "..kERRrrrrk...ZXxxxgg",
      ".kERRRkrrrrk..Ukkktkk", ".kERRkJkrrrk.UYE.ktk.", "kERRRkJJkrrrkYRY.ktk.",
      "kERRkJJJJkrrtTtTtktk.", "xkkkkkkkkkkkxxxxxxxxx", "ggggggggggggggggggggg",
    ],
  },
} as const satisfies Readonly<Record<string, LandmarkSprite>>;
