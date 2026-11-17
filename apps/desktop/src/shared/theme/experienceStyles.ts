// URL imports emit processed CSS assets without applying or fetching their styles.
// A link is ready only after onload. Failed links are removed before a retry.
import completionUrl from "../../styles/completion.css?url";
import { EXPERIENCE_IDS, type ExperienceId } from "./experiences";
import { createResourceLoader } from "./resourceLoader";

const styleModules = import.meta.glob<string>("../../styles/imports/*.css", {
  query: "?url",
  import: "default",
});
/** Each look's entry manifest, derived from the pack ids (a test checks every file exists). */
const imports = Object.fromEntries(EXPERIENCE_IDS.map((id) => [
  id,
  styleModules[`../../styles/imports/${id}.css`],
])) as Record<ExperienceId, () => Promise<string>>;

const links = new Map<string, HTMLLinkElement>();
function linkStyles(name: string, url: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const link = document.createElement("link");
    link.rel = "stylesheet";
    link.dataset.hubStyles = name;
    link.onload = () => {
      link.dataset.hubStylesReady = "";
      links.set(name, link);
      resolve();
    };
    link.onerror = () => {
      link.remove();
      reject(new Error(`Unable to load ${name} styles`));
    };
    link.href = url;
    // Both chunks use the same layers. Preserve the original source order and specificity:
    // shared foundations, loaded experience skins, then shared completion/polish rules.
    document.head.insertBefore(link, links.get("completion") ?? null);
  });
}

const common = createResourceLoader(() => linkStyles("completion", completionUrl));
const styles = createResourceLoader(async (id: ExperienceId) => {
  await ensureCommonStyles();
  const url = await imports[id]();
  await linkStyles(id, url);
});

export function ensureCommonStyles(): Promise<void> {
  return common.ensure("completion");
}

export function loadExperienceStyles(id: ExperienceId): Promise<void> {
  return styles.ensure(id);
}

export function isExperienceStyleReady(id: ExperienceId): boolean {
  return styles.isReady(id);
}
