import {
  Activity,
  Home,
  Laptop,
  MessageCircle,
  Plus,
  RotateCcw,
  Settings,
  Users,
} from "lucide-react";

import type { CommandIcon } from "./types";

export function CommandResultIcon({ icon }: { icon: CommandIcon }) {
  const props = { "aria-hidden": true, size: 18 } as const;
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
    case "recovery":
      return <RotateCcw {...props} />;
  }
}
