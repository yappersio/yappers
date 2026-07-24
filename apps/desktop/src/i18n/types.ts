import type { enCatalog } from "./catalogs/en";

type WidenCatalog<T> = {
  [Key in keyof T]: T[Key] extends (...args: infer Args) => string
    ? (...args: Args) => string
    : T[Key] extends string
      ? string
      : WidenCatalog<T[Key]>;
};

export type MessageCatalog = WidenCatalog<typeof enCatalog>;
export type Locale = "en";
