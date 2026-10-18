import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { mobileAudioSetSpeaker, mobileAudioState, type MobileAudioState } from "../bridge/mobileAudioBridge";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";
// One output switch at a time across every view of the call (the voice view and the bar each hold
// this hook, #9): while one runs, every output button waits and no poll lands under it.
let switching=false;const switchListeners=new Set<()=>void>();
function setSwitching(next:boolean){switching=next;for(const listener of switchListeners)listener();}
function subscribeSwitching(listener:()=>void){switchListeners.add(listener);return()=>{switchListeners.delete(listener);};}

/** Route readback belongs to the current native session. It never optimistically claims a route. */
export function useMobileAudio(identity:string, live:boolean) {
  const shared=useSyncExternalStore(subscribeSwitching,()=>switching,()=>false);
  // The route the last switch asked for, until a readback shows it: then a failure's notice goes (#9).
  const wanted=useRef<boolean|null>(null);
  const [state,setState]=useState<MobileAudioState|null>(null);const [busy,setBusy]=useState(false);const [error,setError]=useState(false);
  const [speaking,setSpeaking]=useState(false);
  const baseline=useRef<{identity:string;sessionKey:number;counter:number}|null>(null);
  const hold=useRef<ReturnType<typeof setTimeout>|null>(null);
  const generation=useRef(0);const request=useRef(0);const command=useRef<object|null>(null);const current=useRef(identity);current.current=identity;
  useEffect(()=>{
    const owner=++generation.current;setState(null);setBusy(false);setError(false);wanted.current=null;command.current=null;let pending=false;
    const reset=()=>{baseline.current=null;if(hold.current!==null)clearTimeout(hold.current);hold.current=null;setSpeaking(false);};
    const take=(value:MobileAudioState)=>{
      setState(value);
      if(wanted.current!==null&&value.active&&value.speaker===wanted.current){wanted.current=null;setError(false);}
      if(!live||document.visibilityState!=="visible"||!value.active||!value.captureActive||value.muted||value.sessionKey===null||value.speechActivity===null){reset();return;}
      const before=baseline.current;
      baseline.current={identity,sessionKey:value.sessionKey,counter:value.speechActivity};
      if(before===null||before.sessionKey!==value.sessionKey||value.speechActivity<before.counter){if(hold.current!==null)clearTimeout(hold.current);hold.current=null;setSpeaking(false);return;}
      if(value.speechActivity>before.counter){
        if(hold.current!==null)clearTimeout(hold.current);setSpeaking(true);
        const expiry:ReturnType<typeof setTimeout>=setTimeout(()=>{if(hold.current!==expiry)return;hold.current=null;if(owner===generation.current&&baseline.current?.sessionKey===value.sessionKey)setSpeaking(false);},600);
        hold.current=expiry;
      }
    };
    reset();
    const read=async()=>{if(pending||command.current||switching||document.visibilityState!=="visible"||!isMobileRuntime())return;pending=true;const ticket=++request.current;try{const value=await mobileAudioState();if(owner===generation.current&&ticket===request.current&&current.current===identity)take(value);}catch{if(owner===generation.current&&ticket===request.current&&current.current===identity)reset();}finally{pending=false;}};
    const visibility=()=>{request.current++;reset();if(document.visibilityState==="visible")void read();};
    document.addEventListener("visibilitychange",visibility);
    void read();const timer=live?setInterval(()=>void read(),250):null;
    return()=>{generation.current++;request.current++;command.current=null;reset();document.removeEventListener("visibilitychange",visibility);if(timer!==null)clearInterval(timer);};
  },[identity,live]);
  const toggle=async()=>{
    if(!live||switching||command.current||!state?.active||!state.supported||state.sessionKey===null)return;
    // The notice of an earlier failure stays up while this one runs; only a route that lands clears it.
    const owner=generation.current;const target=current.current;const token={};const speaker=!state.speaker;request.current++;command.current=token;wanted.current=speaker;setBusy(true);setSwitching(true);
    try{const value=await mobileAudioSetSpeaker(speaker,state.sessionKey);if(owner===generation.current&&target===current.current){setState(value);if(value.speaker===speaker){wanted.current=null;setError(false);}else setError(true);}}catch{if(owner===generation.current&&target===current.current)setError(true);}finally{if(command.current===token)command.current=null;setSwitching(false);if(owner===generation.current)setBusy(false);}
  };
  const localSpeaking=live&&document.visibilityState==="visible"&&speaking&&state?.active===true&&state.captureActive&&!state.muted&&state.speechActivity!==null&&state.sessionKey!==null&&baseline.current?.identity===identity&&baseline.current.sessionKey===state.sessionKey;
  return {state,busy:busy||shared,error,toggle,live,localSpeaking};
}
