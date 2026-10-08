import { useEffect, useRef, useState } from "react";
import { mobileAudioSetSpeaker, mobileAudioState, type MobileAudioState } from "../bridge/mobileAudioBridge";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";
/** Route readback belongs to the current native session. It never optimistically claims a route. */
export function useMobileAudio(identity:string, live:boolean) {
  const [state,setState]=useState<MobileAudioState|null>(null);const [busy,setBusy]=useState(false);const [error,setError]=useState(false);
  const generation=useRef(0);const request=useRef(0);const command=useRef<object|null>(null);const current=useRef(identity);current.current=identity;
  useEffect(()=>{
    const owner=++generation.current;setState(null);setBusy(false);setError(false);command.current=null;let pending=false;
    const read=async()=>{if(pending||command.current||!isMobileRuntime())return;pending=true;const ticket=++request.current;try{const value=await mobileAudioState();if(owner===generation.current&&ticket===request.current)setState(value);}catch{}finally{pending=false;}};
    void read();const timer=live?setInterval(()=>void read(),650):null;
    return()=>{generation.current++;request.current++;command.current=null;if(timer!==null)clearInterval(timer);};
  },[identity,live]);
  const toggle=async()=>{
    if(!live||command.current||!state?.active||!state.supported||state.sessionKey===null)return;
    const owner=generation.current;const target=current.current;const token={};const wanted=!state.speaker;request.current++;command.current=token;setBusy(true);setError(false);
    try{const value=await mobileAudioSetSpeaker(wanted,state.sessionKey);if(owner===generation.current&&target===current.current){setState(value);setError(value.speaker!==wanted);}}catch{if(owner===generation.current&&target===current.current)setError(true);}finally{if(command.current===token)command.current=null;if(owner===generation.current)setBusy(false);}
  };
  return {state,busy,error,toggle,live};
}
