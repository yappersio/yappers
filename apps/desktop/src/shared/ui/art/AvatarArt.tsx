/** Image kits keep their colours; alpha-mask kits inherit the host's current ink. */
export function AvatarArt({ picture }: { picture: { url: string; mode: "image" | "mask" } }) {
  const props = { "data-scope": "avatar", "data-part": "image",
    className: "hub-avatar-image hub-has-scope hub-scope-avatar hub-has-part hub-part-image" };
  return picture.mode === "mask" ? <span {...props} aria-hidden="true" style={{
    maskImage: `url(${picture.url})`, maskSize: "100% 100%", maskMode: "alpha",
    backgroundColor: "currentColor",
  }} /> : <img {...props} src={picture.url} alt="" draggable={false} decoding="async" />;
}
