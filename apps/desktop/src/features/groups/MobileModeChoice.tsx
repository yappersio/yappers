import { useState } from "react";
import { Building2, MessagesSquare } from "lucide-react";
import { OnboardingCard } from "../onboarding/OnboardingCard";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { useGroupsCopy } from "./groupsCopy";
import type { ChatMode } from "./chatModel";
import "./groups.css";
export function MobileModeChoice({ onContinue }: { onContinue(mode:ChatMode):void }) {
  const copy=useGroupsCopy(), [mode,setMode]=useState<ChatMode>("lite");
  return <OnboardingCard step="chat-mode" size="lg" wordmark title={copy.question}
    actions={<HubButton variant="primary" onClick={()=>onContinue(mode)}>{copy.continue}</HubButton>}>
    <div className="group-mode-choices" role="radiogroup" aria-label={copy.question}>
      <button type="button" role="radio" aria-checked={mode==="lite"} onClick={()=>setMode("lite")} className="group-mode-choice"><MessagesSquare aria-hidden="true" /><strong>{copy.simple}</strong><span data-multiline="">{copy.simpleHint}</span></button>
      <button type="button" role="radio" aria-checked={mode==="spaces"} onClick={()=>setMode("spaces")} className="group-mode-choice"><Building2 aria-hidden="true" /><strong>{copy.communities}</strong><span data-multiline="">{copy.communitiesHint}</span></button>
    </div>
  </OnboardingCard>;
}
