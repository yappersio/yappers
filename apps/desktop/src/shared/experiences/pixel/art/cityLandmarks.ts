import type { LandmarkSprite } from "./sprites";

// Original city silhouettes in the skyline's stone, brick, steel and lamp colours.
export const CITY_LANDMARKS = {
  "harbour-crane": {
    palette: { Y: "#f0b429", y: "#c48a12", A: "#56697a", k: "#1b2530" },
    rows: [
      "...........Y.........", "..........YY.........", ".........Y.Y.........",
      "........Y..Y.........", ".......Y...Y.........", "..YYYYYYYYYYYYYYYYY..",
      "..y....y...Y....y.y..", "..y...y....Y.....y...", "..yyyyyyyyyYyyyyyyy..",
      "..k.......yYY........", "..k.......yYY........", "..kk......yYY........",
      "..........yYY........", "..........yYY........", ".........yYYYY.......",
      "........yY....Y......", ".......yY......Y.....", "......AAA......AAA...",
    ],
  },
  "castle-keep": {
    palette: { S: "#e6ddc6", s: "#b3a88f", A: "#56697a", k: "#1b2530", R: "#d9482b" },
    rows: [
      "........kRRR.......", "........kRR........", "........k..........",
      ".SS.SS.SSS.SS.SS...", ".sSSSSSSSSSSSSSs...", ".sSSSSSSSSSSSSSs...",
      "..sSSSSSSSSSSSs....", "..sSSkSSSSkSSSs....", "..sSSkSSSSkSSSs....",
      "..sSSSSSSSSSSSs....", "..sssssssssssss....", "..sSSSSSSSSSSSs....",
      "..sSSSSkkkSSSSs....", "..sSSSkkkkkSSSs....", "..sSSSkkkkkSSSs....",
      "..sSSSkkkkkSSSs....", ".sSSSSkkkkkSSSSs...", "AAAAAAAAAAAAAAAAAAA",
    ],
  },
  library: {
    palette: { S: "#e6ddc6", s: "#b3a88f", A: "#56697a", k: "#1b2530", R: "#c0603f" },
    rows: [
      "....SSSSSSSSSSSSS....", "....sssssssssssss....", "....SRSSSSASSSRSS....",
      "....SRSSRkRSSSRSS....", "....SSRRRkRRRSSSS....", "SSSSSSSSSSSSSSSSSSSSS",
      "sssssssssssssssssssss", "sSSSSSSSSSSSSSSSSSSSs", "sSkkSSkkSSkSSkkSSkkSs",
      "sSkkSSkkSSkSSkkSSkkSs", "sSSSSSSSSSSSSSSSSSSSs", "sSSSSSSSSkkkSSSSSSSSs",
      "sSkkSSkkSkkkSkkSSkkSs", "sSkkSSkkSkkkSkkSSkkSs", "sssssssssAAAsssssssss",
      ".......AAAAAAA.......", "......AAAAAAAAA......",
    ],
  },
  "market-hall": {
    palette: { R: "#d9482b", r: "#9b2d1a", W: "#f7f2e4", w: "#cfc6b2", k: "#1b2530" },
    rows: [
      "..........r..........", ".........rRr.........", "........rRRRr........",
      ".......rRRRRRr.......", "......rRRRRRRRr......", ".....rRRRRRRRRRr.....",
      "....rRRRRRRRRRRRr....", "...wwwwwwwwwwwwwww...", "...wWWWkWWWkWWWkWw...",
      "..RRWWRRWWRRWWRRWWR..", ".RRRWWRRWWRRWWRRWWRR.", "rrwwrrwwrrwwrrwwrrwwr",
      ".w..WWW..w..WWW..w.w.", ".w..WRW..w..WRW..w.w.", ".wWWWWWW.wWWWWWW.w.w.",
      ".wwwwwww.wwwwwww.www.", "kkkkkkkkkkkkkkkkkkkkk",
    ],
  },
  ferry: {
    palette: { W: "#f7f2e4", w: "#cfc6b2", R: "#d9482b", A: "#56697a", B: "#5c9bd6" },
    rows: [
      "............A............", "............A............", ".......RR...A............",
      ".......AA...A............", ".....WWWWWWWWWWW.........", ".....WBWBWBWBWBW.........",
      "..WWWWWWWWWWWWWWWWWWWWW..", "..wBWBWBWBWBWBWBWBWBWBw..", "..wwwwwwwwwwwwwwwwwwwww..",
      ".AAAAAAAAAAAAAAAAAAAAAAA.", "..ARRRRRRRRRRRRRRRRRRRA..", "...ARRRRRRRRRRRRRRRRRA...",
      "BBBBBBBBBBBBBBBBBBBBBBBBB", "BBWWBBBBWWBBBBWWBBBBWWBBB",
    ],
  },
  stadium: {
    palette: { W: "#f7f2e4", w: "#cfc6b2", R: "#d9482b", G: "#6b8b4d", k: "#1b2530" },
    rows: [
      "..W...............W..", "WWWWW...........WWWWW", "..w...............w..",
      "..w..wwwwwwwwwww..w..", "...wwWWWWWWWWWWWww...", "..wWWRRRRRRRRRRRWWw..",
      ".wWWRRkkkkkkkkkRRWWw.", "wWWRRkkGGGGGGGkkRRWWw", "wWWRRkGWWWWWWWGkRRWWw",
      "wWWRRkGWGGWGGWGkRRWWw", ".wWWRRkWWWWWWWkRRWWw.", "..wWWRRkkkkkkkRRWWw..",
      "..wwWWRRRRRRRRRWWww..", "...wwWWWWWWWWWWWww...", ".....wwwwwwwwwww.....",
    ],
  },
  dam: {
    palette: { S: "#cfd6dc", s: "#8e9aa5", A: "#56697a", B: "#5c9bd6", W: "#f7f2e4" },
    rows: [
      "AA.................AA", "AAA.SSSSSSSSSSSSS.AAA", "AAAAsSSSSSSSSSSSsAAAA",
      "AAAAsSSSSSSSSSSSsAAAA", "AAAAsSAASAAASAASsAAAA", "AAAAsSABSABASBASsAAAA",
      "AAAAsSABSABASBASsAAAA", "AAAAsSABSABASBASsAAAA", "AAAsSSABSABASBASSsAAA",
      "AAAsSSWBSWBWSBWSSsAAA", "AAsSSSWBSWBWSBWSSSsAA", "AAsSSSWBSWBWSBWSSSsAA",
      "AsSSSSWBSWBWSBWSSSSsA", "AsSSSSWBSWBWSBWSSSSsA", "BBBBBBWBBWBBWBBWBBBBB",
      "BBBWWBBBBWWBBBBWWBBBB",
    ],
  },
  "rocket-pad": {
    palette: { W: "#f7f2e4", w: "#cfc6b2", R: "#d9482b", A: "#56697a", Y: "#ffd66e" },
    rows: [
      ".........R.......", "..AAA...RRR......", "..A.A...WWW......", "..AAA...WWW......",
      "..A.A..wWWWW.....", "..AAA..wWRWW.....", "..A.A..wRRRW.....", "..AAAAAwWRWW.....",
      "..A.A..wWWWW.....", "..AAA..wWWWW.....", "..A.A..wWWWW.....", "..AAA.RwWWWWR....",
      "..A.ARwwWWWWRR...", "..AAARRwWWWWRR...", "..A.A...RRR......", "..AAA...YYY......",
      "..A.A..YwYwY.....", "AAAAAAAAAAAAAAAAA",
    ],
  },
  "radio-telescope": {
    palette: { W: "#f7f2e4", w: "#cfc6b2", A: "#56697a", a: "#8e9aa5", R: "#d9482b" },
    rows: [
      "..R...............", "..A...............", "..A.........w.....", "..AA.......wW.....",
      "..W.A.....wWW.....", "..WW.A...wWWW.....", "..WWW.A.wWWWW.....", "...WWWAAWWWWw.....",
      "...wWWWWWWWw......", "....wWWWWWw.......", ".....wwwww........", ".......Aa.........",
      "......aAAa........", "......A..A........", ".....aA..Aa.......", ".....A....A.......",
      "....aA....Aa......", "..AAAAAAAAAAAAAA..",
    ],
  },
  "oil-rig": {
    palette: { Y: "#f0b429", y: "#c48a12", A: "#56697a", B: "#5c9bd6", R: "#d9482b" },
    rows: [
      "........R..........", ".......yYy.........", ".......y.Y.........", "......yYYYy........",
      "......y...Y........", ".....yYYYYYy.......", ".....y.....Y.......", "....yYYYYYYYy......",
      "....y.......Y......", ".YYYYYYYYYYYYYYYYY.", ".yYYyYYyYYyYYyYYyY.", ".AAAAAAAAAAAAAAAAA.",
      "...AA....AA...AA...", "...AA....AA...AA...", "...AA....AA...AA...", "...AA....AA...AA...",
      "BBBABBBBBABBBBBABBB", "BBBBBBABBBBBABBBBBB",
    ],
  },
  "train-station": {
    palette: { R: "#c0603f", r: "#8e3f2a", W: "#f3e6c4", w: "#cdb382", k: "#1b2530" },
    rows: [
      "..........r..........", ".........rRr.........", "........rRRRr........",
      ".......wWWWWWw.......", ".......wWkkWWw.......", ".......wWWkWWw.......",
      "..rRRRRwWWWWWwRRRRr..", ".rRRRRRRRRRRRRRRRRRr.", "rrrrrrrrrrrrrrrrrrrrr",
      "wWWWWWWWWWWWWWWWWWWWw", "wWWkkWWkkkkkkkWWkkWWw", "wWWkkWkkkkkkkkkWkkWWw",
      "wWWWWWkkkkkkkkkWWWWWw", "wwwwwwkkkkkkkkkwwwwww", "...k...kk...kk...k...",
      "kkkkkkkkkkkkkkkkkkkkk", "...k....k...k....k...",
    ],
  },
  pyramid: {
    palette: { S: "#f3e6c4", s: "#cdb382", T: "#c0603f", k: "#8e3f2a" },
    rows: [
      "..........s..........", ".........SSs.........", "........SSSss........",
      ".......SSSSsss.......", "......SSSSSSsss......", ".....SSSSSSSssss.....",
      "....SSSSSSSSsssss....", "...SSSSSSSSSSsssss...", "..SSSSSSSSSSSssssss..",
      ".SSSSSSSSkkSSSssssss.", "SSSSSSSSSkkSSSsssssss", "TTTTTTTTTTTTTTTTTTTTT",
    ],
  },
  aqueduct: {
    palette: { S: "#e6ddc6", s: "#b3a88f", A: "#8aa0b1", B: "#5c9bd6" },
    rows: [
      "SSSSSSSSSSSSSSSSSSSSSSS", "sssssssssssssssssssssss", "SSSSSSSSSSSSSSSSSSSSSSS",
      "sSS.SSS.SSS.SSS.SSS.SSs", "sS...S...S...S...S...Ss", "sS...S...S...S...S...Ss",
      "SSSSSSSSSSSSSSSSSSSSSSS", "sssssssssssssssssssssss", "sSSSSSSSSSSSSSSSSSSSSSs",
      "sSS..SSSSS..SSSSS..SSSs", "sS....SSS....SSS....SSs", "sS....SSS....SSS....SSs",
      "sS....SSS....SSS....SSs", "sS....SSS....SSS....SSs", "AA....AAA....AAA....AAA",
      "BBABBABBBBABBABBBBABBAB",
    ],
  },
  "cable-car": {
    palette: { A: "#56697a", a: "#8e9aa5", R: "#d9482b", r: "#9b2d1a", W: "#8fe0ef" },
    rows: [
      "...................AA", "...............AAAA..", "...........AAAA......",
      ".......AAAA..........", "...AAAAA.......A.....", "AAA...AA.......A.....",
      "......AA....rrrrrrr..", ".....aAAa...RWWRWWR..", ".....A..A...RWWRWWR..",
      ".....A..A...RRRRRRR..", "....aA..Aa..rRRRRRr..", "....A....A...rrrrr...",
      "....A....A...........", "...aA....Aa..........", "...A......A..........",
      "..AAA....AAA.........",
    ],
  },
  "coastal-beacon": {
    palette: { W: "#f7f2e4", w: "#cfc6b2", A: "#56697a", a: "#8e9aa5", Y: "#ffd66e" },
    rows: [
      ".......A.......", "......AAA......", ".....AAAAA.....", ".....AYYYA.....",
      ".....AYYYA.....", "....AAAAAAA....", "......wWW......", "......wWW......",
      ".....wWWWW.....", ".....wWAWW.....", ".....wWAWW.....", "....wWWWWWW....",
      "....wWWWWWW....", "....wWWAWWW....", "...wWWWAWwWW...", "...wWWWWWWWW...",
      "..AAAwWWWWAAA..", ".AAaAAAAAAaAAA.", "AAaAAAaAAAaAAAA",
    ],
  },
  campsite: {
    palette: { R: "#d9482b", r: "#9b2d1a", Y: "#ffd66e", W: "#f3e6c4", k: "#1b2530" },
    rows: [
      "......W..............", ".....WRW.............", ".....RRR.............",
      "....RRrRR............", "....RRrRR............", "...RRRkrRR...........",
      "...RRkkkrR...........", "..RRRkkkRRR..........", "..RRkkkkkRR..........",
      ".RRRkkkkkRRR....Y....", ".RRkkkkkkkRR...RYR...", "RRRkkkkkkkRRR..RYY...",
      "WrrrrrrrrrrrW..rYR...", "..............krrkk..", "...............kk....",
    ],
  },
} as const satisfies Readonly<Record<string, LandmarkSprite>>;
