import type { enCatalog } from "./catalogs/en";

export type { Locale } from "./locale";

type WidenCatalog<T> = {
  [Key in keyof T]: T[Key] extends (...args: infer Args) => string
    ? (...args: Args) => string
    : T[Key] extends string
      ? string
      : WidenCatalog<T[Key]>;
};

export type MessageCatalog = WidenCatalog<typeof enCatalog>;
