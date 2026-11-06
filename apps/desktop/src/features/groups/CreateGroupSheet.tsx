import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";
import type { ContactSnapshot } from "../../bridge/backend";
import { commandErrorCode } from "../../bridge/commandErrors";
import { createGroup, listGroups, updateGroupInfo, type CreatedGroup, type GroupInvitation } from "../../bridge/groupsBridge";
import { productLocationState } from "../../app/router/routeDescriptors";
import { useCurrentSession } from "../../state/session/currentSession";
import { HubFileTrigger } from "../../shared/ui/primitive/HubFileTrigger";
import { PhotoCropDialog, PHOTO_ACCEPT } from "../../shared/ui/photo/PhotoCropDialog";
import { spaceIconSpec } from "../scopedSpaces/spaceIconPhoto";
import { encodeScopedSpaceAvatar } from "../scopedSpaces/scopedAvatarActions";
import { scopedSetSpaceAvatar } from "../../bridge/scopedAvatarBridge";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { inviteCandidates, personNameOf, searchCandidates } from "../scopedSpaces/inviteCandidates";
import { Check, X } from "lucide-react";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { deliverGroupInvitation, sendGroupInvite, type GroupInviteOutcome } from "./groupInvites";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { useGroupsCopy } from "./groupsCopy";
import { useGroupLabel } from "./groupMembers";
import { refreshGroups } from "./groupData";
import "./groups.css";

export function CreateGroupSheet({ accountId, contacts, onClose }: { accountId:string; contacts:readonly ContactSnapshot[]; onClose():void }) {
  const copy=useGroupsCopy(), navigate=useNavigate(), label=useGroupLabel();
  const [step,setStep]=useState<"people"|"details"|"result">("people"), [selected,setSelected]=useState<string[]>([]);
  const [query,setQuery]=useState(""), [name,setName]=useState(""), [description,setDescription]=useState("");
  const [busy,setBusy]=useState(false), [error,setError]=useState<string|null>(null), [result,setResult]=useState<CreatedGroup|null>(null), [uncertain,setUncertain]=useState(false);
  const [file,setFile]=useState<File|null>(null), [avatar,setAvatar]=useState<string|null>(null);
  // #73: each picked friend's invite goes out as a DM the moment the group exists.
  const [sent,setSent]=useState<Readonly<Record<string,"sending"|GroupInviteOutcome|"failed">>>({});
  const live=useRef(true); useEffect(()=>{live.current=true;return()=>{live.current=false;};},[]);
  const session=useCurrentSession();
  useEffect(()=>{if(!session?.current())onClose();},[session?.epoch]);
  const current=()=>live.current && session?.accountId===accountId && session.current();
  // #11: the friends by the name each row shows (a short id for one without a name), searched on that
  // same name, accents and case aside.
  const people=inviteCandidates(contacts,new Set([accountId]));
  const personName=(id:string)=>personNameOf(contacts,id);
  const toggle=(id:string)=>setSelected(ids=>ids.includes(id) ? ids.filter(other=>other!==id) : ids.length<49 ? [...ids,id] : ids);
  // The name is optional: an unnamed group goes by its members' names.
  const valid=new TextEncoder().encode(name.trim()).length<=128 && new TextEncoder().encode(description.trim()).length<=1024;
  async function submit() {
    if (busy || !valid || uncertain) return;
    setBusy(true); setError(null);
    let before=new Set<string>();
    try {
      before=new Set((await listGroups()).map(g=>g.groupId));
      if (!current()) return;
      const created=await createGroup(name.trim(),selected);
      if (!current()) return;
      setResult(created); setStep("result"); refreshGroups();
      void Promise.all(created.invitations.map(invitation=>deliver(invitation.accountId,()=>deliverGroupInvitation(invitation))));
      if(avatar){try{await scopedSetSpaceAvatar(created.group.groupId,avatar);}catch{if(current())setError(copy.failed);}}
      if (description.trim()) {
        try { await updateGroupInfo(created.group.groupId,null,description.trim()); }
        catch { if (current()) setError(copy.failed); }
      }
    } catch (failure) {
      if (!current()) return;
      setUncertain(true); setError(copy.uncertain);
      // A lost command response is not proof of rollback. Only a unique
      // canonical new group can be recovered; otherwise return to the list.
      try {
        const candidates=(await listGroups()).filter(g=>!before.has(g.groupId) && g.name===name.trim());
        if (!current()) return;
        if (candidates.length===1) { setResult({group:candidates[0],genesisOperationId:"",invitations:[]}); setStep("result"); setError(copy.chooseExisting); refreshGroups(); }
        else setError(commandErrorCode(failure)==="scoped_space_full" ? copy.full : copy.chooseExisting);
      } catch { if (current()) setError(copy.chooseExisting); }
    } finally { if (current()) setBusy(false); }
  }
  async function deliver(account:string,send:()=>Promise<GroupInviteOutcome>) {
    setSent(held=>({...held,[account]:"sending"}));
    let outcome:"sending"|GroupInviteOutcome|"failed";
    try { outcome=await send(); } catch { outcome="failed"; }
    if(current()) setSent(held=>({...held,[account]:outcome}));
  }
  const status=(invitation:GroupInvitation)=>sent[invitation.accountId] ?? (invitation.failed ? "failed" : "sending");
  return <><HubDialog open title={step==="result" ? copy.created : copy.create} closeLabel={copy.close} onClose={onClose} dismissLocked={busy} size="md" contentProps={{ "data-mobile-page": "" }} feedback={error ? <p role="alert">{error}</p> : null}
    footer={step==="result" && result ? <HubButton variant="primary" onClick={()=>{ const id=result.group.groupId; onClose(); void navigate(`/messages/groups/${id}`,{state:productLocationState(accountId)}); }}>{copy.open}</HubButton>
      : <><HubButton onClick={step==="people" ? onClose : ()=>setStep("people")} disabled={busy}>{step==="people" ? copy.cancel : copy.back}</HubButton><HubButton variant="primary" disabled={busy || (step==="details" && (!valid || uncertain))} onClick={step==="people" ? ()=>setStep("details") : ()=>void submit()}>{busy ? copy.creating : step==="people" ? copy.next : copy.create}</HubButton></>}>
    {step==="people" ? <div className="group-create-people">
      {/* A people picker (WhatsApp, Telegram, Signal "new group"): the picked people as chips on top,
          the search, then rows of avatar and name that toggle as a whole with a round check. */}
      {selected.length>0 && <ul className="group-picked">{selected.map(id=><li key={id}>
        <button type="button" className="group-picked-chip" aria-label={copy.removePerson(personName(id))} onClick={()=>toggle(id)}>
          <HubAvatar seed={id} name={personName(id)} size="sm" standalone={false} />
          <span data-user-text="" dir="auto">{personName(id)}</span><X size={14} aria-hidden="true" />
        </button></li>)}</ul>}
      <HubSearchField label={copy.searchPeople} placeholder={copy.searchPeople} clearLabel={copy.close} value={query} onValueChange={setQuery} />
      <p className="group-picked-count">{selected.length}/49</p>
      <div className="group-contact-picker" role="group" aria-label={copy.selectPeople}>{searchCandidates(people,query).map(c=>{
        const checked=selected.includes(c.accountId);
        return <button key={c.accountId} type="button" role="checkbox" aria-checked={checked} className="group-person-row"
          disabled={!checked&&selected.length>=49} onClick={()=>toggle(c.accountId)}>
          <HubAvatar seed={c.accountId} name={c.name} size="md" standalone={false} />
          <span className="group-person-name" data-user-text="" dir="auto">{c.label}</span>
          <span className="group-person-check" data-checked={checked || undefined} aria-hidden="true">{checked && <Check size={14} />}</span>
        </button>;
      })}</div></div>
    : step==="details" ? <div className="group-form"><HubField label={copy.name}><HubTextField value={name} onChange={e=>setName(e.target.value)} maxLength={128} placeholder={copy.namePlaceholder} autoFocus /></HubField>
      <HubField label={copy.description}><HubTextArea value={description} onChange={e=>setDescription(e.target.value)} maxLength={1024} rowsMin={3} /></HubField><HubFileTrigger label={avatar ? copy.photoSelected : copy.photo} accept={PHOTO_ACCEPT} disabled={busy} onFiles={files=>{if(files[0])setFile(files[0]);}}/></div>
    : <div className="group-created"><strong dir="auto">{result && label(result.group)}</strong>{result?.invitations.map(i=>{const state=status(i);return <div key={i.accountId} className="group-invite-result"><HubAvatar seed={i.accountId} name={personName(i.accountId)} size="sm" standalone={false} /><span>{personName(i.accountId)}</span>
      {state==="sending" ? <HubSpinner size={16} label={copy.sending} /> : <span>{state==="sent" ? copy.invited : state==="pending" ? copy.pending : copy.failedInvite}</span>}
      {state==="failed" && result && <HubButton size="sm" onClick={()=>void deliver(i.accountId,()=>sendGroupInvite(result.group.groupId,i.accountId))}>{copy.retry}</HubButton>}</div>;})}</div>}
  </HubDialog><PhotoCropDialog open={file!==null} file={file} title={copy.photo} applyLabel={copy.save} spec={spaceIconSpec} onFileChange={setFile} onClose={()=>setFile(null)} onApply={async photo=>{const result=encodeScopedSpaceAvatar(photo.bytes,photo.mediaType);if(result.kind!=="valid")return{ok:false,message:copy.failed};setAvatar(result.avatarBase64);setFile(null);return{ok:true};}}/></>;
}
