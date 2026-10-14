import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";
import type { ContactSnapshot } from "../../bridge/backend";
import { commandErrorCode } from "../../bridge/commandErrors";
import { createGroup, inviteToGroup, listGroups, updateGroupInfo, type CreatedGroup } from "../../bridge/groupsBridge";
import { productLocationState } from "../../app/router/routeDescriptors";
import { useCurrentSession } from "../../state/session/currentSession";
import { HubFileTrigger } from "../../shared/ui/primitive/HubFileTrigger";
import { PhotoCropDialog, PHOTO_ACCEPT } from "../../shared/ui/photo/PhotoCropDialog";
import { spaceIconSpec } from "../scopedSpaces/spaceIconPhoto";
import { encodeScopedSpaceAvatar } from "../scopedSpaces/scopedAvatarActions";
import { scopedSetSpaceAvatar } from "../../bridge/scopedAvatarBridge";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { useGroupsCopy } from "./groupsCopy";
import { refreshGroups } from "./groupData";
import "./groups.css";

export function CreateGroupSheet({ accountId, contacts, onClose }: { accountId:string; contacts:readonly ContactSnapshot[]; onClose():void }) {
  const copy=useGroupsCopy(), navigate=useNavigate();
  const [step,setStep]=useState<"people"|"details"|"result">("people"), [selected,setSelected]=useState<string[]>([]);
  const [query,setQuery]=useState(""), [name,setName]=useState(""), [description,setDescription]=useState("");
  const [busy,setBusy]=useState(false), [error,setError]=useState<string|null>(null), [result,setResult]=useState<CreatedGroup|null>(null), [uncertain,setUncertain]=useState(false);
  const [file,setFile]=useState<File|null>(null), [avatar,setAvatar]=useState<string|null>(null);
  const live=useRef(true); useEffect(()=>{live.current=true;return()=>{live.current=false;};},[]);
  const session=useCurrentSession();
  useEffect(()=>{if(!session?.current())onClose();},[session?.epoch]);
  const current=()=>live.current && session?.accountId===accountId && session.current();
  const people=contacts.filter(c=>c.state==="accepted" && c.accountId!==accountId);
  const personName=(id:string)=>people.find(c=>c.accountId===id)?.profile?.displayName ?? copy.member;
  const valid=name.trim().length>0 && new TextEncoder().encode(name.trim()).length<=128 && new TextEncoder().encode(description.trim()).length<=1024;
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
  async function retry(account:string) {
    if (!result || busy) return;
    setBusy(true);
    try { const invitation=await inviteToGroup(result.group.groupId,account); if(current()) setResult(r=>r ? {...r,invitations:r.invitations.map(i=>i.accountId===account ? invitation : i)} : r); }
    catch { if(current()) setError(copy.failedInvite); }
    finally { if(current()) setBusy(false); }
  }
  return <><HubDialog open title={step==="result" ? copy.created : copy.create} closeLabel={copy.close} onClose={onClose} dismissLocked={busy} size="md" feedback={error ? <p role="alert">{error}</p> : null}
    footer={step==="result" && result ? <HubButton variant="primary" onClick={()=>{ const id=result.group.groupId; onClose(); void navigate(`/messages/groups/${id}`,{state:productLocationState(accountId)}); }}>{copy.open}</HubButton>
      : <><HubButton onClick={step==="people" ? onClose : ()=>setStep("people")} disabled={busy}>{step==="people" ? copy.cancel : copy.back}</HubButton><HubButton variant="primary" disabled={busy || (step==="details" && (!valid || uncertain))} onClick={step==="people" ? ()=>setStep("details") : ()=>void submit()}>{busy ? copy.creating : step==="people" ? copy.next : copy.create}</HubButton></>}>
    {step==="people" ? <div className="group-create-people"><p>{copy.selectPeople} · {selected.length}/49</p><p className="group-caption">{copy.invitedHint}</p>
      <HubSearchField label={copy.search} placeholder={copy.search} clearLabel={copy.close} value={query} onValueChange={setQuery} />
      <div className="group-contact-picker">{people.filter(c=>(c.profile?.displayName ?? "").toLocaleLowerCase().includes(query.toLocaleLowerCase())).map(c=><HubCheckbox key={c.accountId} label={personName(c.accountId)} checked={selected.includes(c.accountId)} disabled={!selected.includes(c.accountId)&&selected.length>=49}
        onCheckedChange={checked=>setSelected(ids=>checked ? [...ids,c.accountId] : ids.filter(id=>id!==c.accountId))} />)}</div></div>
    : step==="details" ? <div className="group-form"><label>{copy.name}<HubTextField value={name} onChange={e=>setName(e.target.value)} maxLength={128} autoFocus /></label>
      <label>{copy.description}<textarea className="group-description-input" value={description} onChange={e=>setDescription(e.target.value)} maxLength={1024} rows={3} /></label><HubFileTrigger label={avatar ? copy.photoSelected : copy.photo} accept={PHOTO_ACCEPT} disabled={busy} onFiles={files=>{if(files[0])setFile(files[0]);}}/><p>{selected.length}/49 · {copy.invitedHint}</p></div>
    : <div className="group-created"><strong>{result?.group.name}</strong><p className="group-caption">{copy.invitedHint}</p>{result?.invitations.map(i=><div key={i.accountId} className="group-invite-result"><span>{personName(i.accountId)}</span><span>{i.failed ? copy.failedInvite : i.pendingApproval ? copy.pending : copy.invited}</span>
      {i.failed ? <HubButton disabled={busy} onClick={()=>void retry(i.accountId)}>{copy.retry}</HubButton> : i.linkText ? <HubButton onClick={()=>void navigator.clipboard.writeText(i.linkText!).catch(()=>setError(copy.failed))}>{copy.copyInvite}</HubButton> : null}</div>)}</div>}
  </HubDialog><PhotoCropDialog open={file!==null} file={file} title={copy.photo} applyLabel={copy.save} spec={spaceIconSpec} onFileChange={setFile} onClose={()=>setFile(null)} onApply={async photo=>{const result=encodeScopedSpaceAvatar(photo.bytes,photo.mediaType);if(result.kind!=="valid")return{ok:false,message:copy.failed};setAvatar(result.avatarBase64);setFile(null);return{ok:true};}}/></>;
}
