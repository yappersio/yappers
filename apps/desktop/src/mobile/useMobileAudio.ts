import { useEffect, useRef, useState } from "react";
import { mobileAudioSetSpeaker, mobileAudioState, type MobileAudioState } from "../bridge/mobileAudioBridge";
import { commandErrorCode, safeCommandErrorCode } from "../bridge/commandErrors";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";
/** Route readback belongs to the current native session. It never optimistically claims a route. */
interface MobileAudioResult {
  state: MobileAudioState | null; busy: boolean; error: boolean; errorCode?: string | null;
  toggle(): Promise<void>; live: boolean; localSpeaking: boolean;
}
export function useMobileAudio(identity:string, live:boolean): MobileAudioResult {
  const [state,setState]=useState<MobileAudioState|null>(null);const [busy,setBusy]=useState(false);const [error,setError]=useState(false);
  const [speaking,setSpeaking]=useState(false);
  const [errorCode,setErrorCode]=useState<string|null>(null);
  const baseline=useRef<{identity:string;sessionKey:number;counter:number}|null>(null);
  const hold=useRef<ReturnType<typeof setTimeout>|null>(null);
  const generation=useRef(0);const request=useRef(0);const command=useRef<object|null>(null);const current=useRef(identity);current.current=identity;
  useEffect(()=>{
    const owner=++generation.current;setState(null);setBusy(false);setError(false);setErrorCode(null);command.current=null;let pending=false;
    const reset=()=>{baseline.current=null;if(hold.current!==null)clearTimeout(hold.current);hold.current=null;setSpeaking(false);};
    const take=(value:MobileAudioState)=>{
      setState(value);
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
    const read=async()=>{if(pending||command.current||document.visibilityState!=="visible"||!isMobileRuntime())return;pending=true;const ticket=++request.current;try{const value=await mobileAudioState();if(owner===generation.current&&ticket===request.current&&current.current===identity)take(value);}catch{if(owner===generation.current&&ticket===request.current&&current.current===identity)reset();}finally{pending=false;}};
    const visibility=()=>{request.current++;reset();if(document.visibilityState==="visible")void read();};
    document.addEventListener("visibilitychange",visibility);
    void read();const timer=live?setInterval(()=>void read(),250):null;
    return()=>{generation.current++;request.current++;command.current=null;reset();document.removeEventListener("visibilitychange",visibility);if(timer!==null)clearInterval(timer);};
  },[identity,live]);
  const toggle=async()=>{
    if(!live||command.current||!state?.active||!state.supported||state.sessionKey===null)return;
    const owner=generation.current;const target=current.current;const token={};const wanted=!state.speaker;request.current++;command.current=token;setBusy(true);setError(false);setErrorCode(null);
    try{const value=await mobileAudioSetSpeaker(wanted,state.sessionKey);if(owner===generation.current&&target===current.current){setState(value);setError(value.speaker!==wanted);setErrorCode(value.speaker!==wanted?safeCommandErrorCode(value.error??"mobile_audio_route_unchanged"):null);}}catch(error){if(owner===generation.current&&target===current.current){setError(true);setErrorCode(commandErrorCode(error));}}finally{if(command.current===token)command.current=null;if(owner===generation.current)setBusy(false);}
  };
  const localSpeaking=live&&document.visibilityState==="visible"&&speaking&&state?.active===true&&state.captureActive&&!state.muted&&state.speechActivity!==null&&state.sessionKey!==null&&baseline.current?.identity===identity&&baseline.current.sessionKey===state.sessionKey;
  return {state,busy,error,errorCode,toggle,live,localSpeaking};
}
