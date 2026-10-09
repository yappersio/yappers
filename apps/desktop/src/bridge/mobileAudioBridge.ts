import { invoke } from "@tauri-apps/api/core";
import { assertBoolean, assertClosedValue, assertOptionalString, assertSafeCount, exactKeys, record } from "./scopedValidation";
export interface MobileAudioState { supported:boolean; active:boolean; sessionKey:number|null; route:"speaker"|"earpiece"|"wired"|"bluetooth"|"other"|null; speaker:boolean; aecAvailable:boolean|null; aecEnabled:boolean|null; bluetoothPermissionNeeded:boolean; muted:boolean;idleMuted:boolean;serviceActive:boolean;notificationVisible:boolean;captureActive:boolean;speechActivity:number|null;error:string|null }
function parse(value:unknown):MobileAudioState {
  const data=record(value,"Mobile audio state");exactKeys(data,["supported","active","sessionKey","route","speaker","aecAvailable","aecEnabled","bluetoothPermissionNeeded","muted","idleMuted","serviceActive","notificationVisible","captureActive","speechActivity","error"],"Mobile audio state");
  for(const key of ["supported","active","speaker","bluetoothPermissionNeeded","muted","idleMuted","serviceActive","notificationVisible","captureActive"] as const)assertBoolean(data[key],key);
  if(data.speechActivity!==null)assertSafeCount(data.speechActivity,"speechActivity");
  if(data.sessionKey!==null)assertSafeCount(data.sessionKey,"sessionKey");if(data.route!==null)assertClosedValue(data.route,["speaker","earpiece","wired","bluetooth","other"] as const,"route");
  if(data.aecAvailable!==null)assertBoolean(data.aecAvailable,"aecAvailable");if(data.aecEnabled!==null)assertBoolean(data.aecEnabled,"aecEnabled");assertOptionalString(data.error,"error");
  return data as unknown as MobileAudioState;
}
export async function mobileAudioState():Promise<MobileAudioState>{return parse(await invoke("mobile_audio_state"));}
export async function mobileAudioSetSpeaker(speaker:boolean,expectedSessionKey:number):Promise<MobileAudioState>{assertSafeCount(expectedSessionKey,"sessionKey");return parse(await invoke("mobile_audio_set_speaker",{speaker,expectedSessionKey}));}
