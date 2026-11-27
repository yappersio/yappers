import type { GifProvider } from "./gifProvider";
import { giphyProvider } from "./giphyProvider";

/** Every provider the picker and Settings offer. A second one is one entry here. */
export const GIF_PROVIDERS: readonly GifProvider[] = [giphyProvider];

export const DEFAULT_GIF_PROVIDER_ID = giphyProvider.id;

export function gifProviderById(id: string): GifProvider | null {
  return GIF_PROVIDERS.find((provider) => provider.id === id) ?? null;
}

/** The provider the picker uses; a registry entry always exists for it. */
export function defaultGifProvider(): GifProvider {
  const provider = gifProviderById(DEFAULT_GIF_PROVIDER_ID);
  if (provider === null) throw new Error("the default GIF provider is not registered");
  return provider;
}
