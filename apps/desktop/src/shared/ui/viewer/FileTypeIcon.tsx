import {
  File,
  FileArchive,
  FileCode,
  FileImage,
  FileMusic,
  FileText,
  FileType,
  FileVideoCamera,
  type LucideIcon,
} from "lucide-react";

import type { FileIcon } from "../../files/fileKind";

const ICONS: Readonly<Record<FileIcon, LucideIcon>> = {
  image: FileImage,
  video: FileVideoCamera,
  audio: FileMusic,
  code: FileCode,
  text: FileText,
  document: FileType,
  archive: FileArchive,
  file: File,
};

/** The glyph of a file's type (image, video, audio, code, text, document, archive or any file). */
export function FileTypeIcon({ icon }: { icon: FileIcon }) {
  const Icon = ICONS[icon];
  return <Icon aria-hidden="true" focusable={false} />;
}
