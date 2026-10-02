import type { EmojiWorkerResult } from "../../shared/emoji/emojiDataWorker";
import type { EmojiCatalog } from "./emojiCatalog";
import { buildEmojiCatalog } from "./emojiCatalogData";

let result: EmojiWorkerResult<EmojiCatalog>;
try { result = { ok: true, value: buildEmojiCatalog() }; }
catch (error) { result = { ok: false, error: error instanceof Error ? error.message : "emoji_catalog_unavailable" }; }
self.postMessage(result);
