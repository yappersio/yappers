import {
  Activity,
  AudioLines,
  Boxes,
  Hash,
  Home,
  Keyboard,
  Laptop,
  MessageCircle,
  MicOff,
  Palette,
  PhoneOff,
  Plus,
  Settings,
  Users,
} from "lucide-react";

import { GameIconWithFallback } from "../../shared/ui/icons/game/GameIconWithFallback";
import type { CommandIcon } from "./types";

/**
 * A result's glyph: `gameIcon`, a channel's own icon, when the result has one the library holds;
 * else the glyph `icon` names.
 */
export function CommandResultIcon({
  icon,
  gameIcon = null,
}: {
  icon: CommandIcon;
  gameIcon?: string | null;
}) {
  const glyph = <CommandGlyph icon={icon} />;
  return gameIcon === null ? (
    glyph
  ) : (
    <GameIconWithFallback id={gameIcon} size={16} fallback={glyph} />
  );
}

function CommandGlyph({ icon }: { icon: CommandIcon }) {
  const props = { "aria-hidden": true, size: 16 } as const;
  switch (icon) {
    case "home":
      return <Home {...props} />;
    case "people":
      return <Users {...props} />;
    case "message":
      return <MessageCircle {...props} />;
    case "device":
      return <Laptop {...props} />;
    case "activity":
      return <Activity {...props} />;
    case "settings":
      return <Settings {...props} />;
    case "add-person":
      return <Plus {...props} />;
    case "space":
      return <Boxes {...props} />;
    case "channel":
      return <Hash {...props} />;
    case "voice":
      return <AudioLines {...props} />;
    case "voice-leave":
      return <PhoneOff {...props} />;
    case "mute":
      return <MicOff {...props} />;
    case "appearance":
      return <Palette {...props} />;
    case "keyboard":
      return <Keyboard {...props} />;
  }
}
