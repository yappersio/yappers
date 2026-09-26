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

import type { CommandIcon } from "./types";

export function CommandResultIcon({ icon }: { icon: CommandIcon }) {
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
