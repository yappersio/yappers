import { useEffect, useState } from "react";
import { ImagePlus, Users } from "lucide-react";
import type { GroupInfo } from "../../bridge/groupsBridge";
import { scopedSpaceAvatarImage, scopedFetchSpaceAvatar, scopedSetSpaceAvatar } from "../../bridge/scopedAvatarBridge";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubFileTrigger } from "../../shared/ui/primitive/HubFileTrigger";
import { PhotoCropDialog, PHOTO_ACCEPT } from "../../shared/ui/photo/PhotoCropDialog";
import { spaceIconSpec } from "../scopedSpaces/spaceIconPhoto";
import { encodeScopedSpaceAvatar } from "../scopedSpaces/scopedAvatarActions";
import { currentSessions } from "../../state/session/currentSession";
import { refreshGroups } from "./groupData";
import { useGroupsCopy } from "./groupsCopy";
import { useGroupLabel } from "./groupMembers";
export function GroupPhoto({ info, size = "xl" }: {
  info: GroupInfo; size?: "md" | "xl" | "2xl" | "lg";
}) {
  const [url,setUrl]=useState<string|null>(null), label=useGroupLabel();
  useEffect(()=> {
    let live=true, owned:string|null=null; setUrl(null);
    if(!info.avatarOperationId) return;
    void (async()=> {
      let image;
      try { image=(await scopedSpaceAvatarImage(info.groupId)).image; if(!image){await scopedFetchSpaceAvatar(info.groupId);image=(await scopedSpaceAvatarImage(info.groupId)).image;} }
      catch { try { await scopedFetchSpaceAvatar(info.groupId); image=(await scopedSpaceAvatarImage(info.groupId)).image; if(!image){await scopedFetchSpaceAvatar(info.groupId);image=(await scopedSpaceAvatarImage(info.groupId)).image;} } catch {return;} }
      if(!live || !image) return;
      const bytes=Uint8Array.from(atob(image.dataBase64),char=>char.charCodeAt(0));
      owned=URL.createObjectURL(new Blob([bytes],{type:image.mediaType})); setUrl(owned);
    })();
    return()=> {live=false;if(owned) URL.revokeObjectURL(owned);};
  },[info.groupId,info.avatarOperationId]);
  return <HubAvatar name={label(info)} size={size} image={url} glyph={<Users/>} standalone={false}/>;
}
export function GroupPhotoEditor({accountId,info}:{accountId:string;info:GroupInfo}) {
  const copy=useGroupsCopy(), [file,setFile]=useState<File|null>(null);
  return <><HubFileTrigger label={copy.photo} icon={<ImagePlus size={18}/>} accept={PHOTO_ACCEPT} disabled={!info.canEditInfo||info.syncing||info.archived}
    onFiles={files=>{if(files[0])setFile(files[0]);}}/>
    <PhotoCropDialog open={file!==null} file={file} title={copy.photo} applyLabel={copy.save} spec={spaceIconSpec} onFileChange={setFile} onClose={()=>setFile(null)}
      onApply={async photo=> {
        const captured=currentSessions.getSnapshot();
        if(captured?.accountId!==accountId || !captured.current()) return {ok:false,message:copy.unavailable};
        const encoded=encodeScopedSpaceAvatar(photo.bytes,photo.mediaType);if(encoded.kind!=="valid")return{ok:false,message:copy.failed};
        try {await scopedSetSpaceAvatar(info.groupId,encoded.avatarBase64);if(!captured.current())return{ok:false,message:copy.unavailable};refreshGroups();setFile(null);return{ok:true};}catch{return{ok:false,message:copy.failed};}
      }}/></>;
}
