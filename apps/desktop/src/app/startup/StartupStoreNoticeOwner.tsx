import {useEffect, useRef, useSyncExternalStore} from "react";
import {acknowledgeStartupStoreNotice, getStartupStoreNotice, type StartupStoreNotice} from "../../bridge/startupNoticeBridge";
import {useAppLockCovers} from "../../features/lock/appLockStore";
import {useI18n} from "../../i18n/I18nProvider";
import {layerStack} from "../../shared/ui/overlay/layerStack";
import {toast} from "../../shared/ui/overlay/toast";

/** One webview session. Native acknowledgement also survives a webview reload in this process. */
export function createStartupStoreNoticeSession(
  read:()=>Promise<StartupStoreNotice|null>, acknowledge:(kind:StartupStoreNotice["kind"])=>Promise<boolean>,
) {
  let request:Promise<StartupStoreNotice|null>|null=null;
  let notice:StartupStoreNotice|null=null;
  let displayed=false;
  let acknowledged=false;
  let acknowledgement:Promise<void>|null=null;
  const ack=():Promise<void> => {
    if(acknowledged || notice===null)return Promise.resolve();
    if(acknowledgement===null) acknowledgement=acknowledge(notice.kind).then(ok=>{acknowledged=ok;}).catch(()=>{}).finally(()=>{acknowledgement=null;});
    return acknowledgement;
  };
  return {
    async deliver(current:()=>boolean, publish:(value:StartupStoreNotice)=>void):Promise<void> {
      if(displayed){await ack();return;}
      if(request===null){const attempt=Promise.resolve().then(read);request=attempt;
        void attempt.catch(()=>{if(request===attempt)request=null;});}
      const loaded=await request;
      if(loaded===null || displayed || !current())return;
      // A failed/missing publisher never acknowledges a notice that the person could not see.
      publish(loaded);
      notice=loaded;displayed=true;
      await ack();
    },
  };
}

const session=createStartupStoreNoticeSession(getStartupStoreNotice,acknowledgeStartupStoreNotice);
const subscribeModal=(listener:()=>void)=>layerStack.subscribe(listener);

/** No account/snapshot fields; only the shared notification after the app is unlocked and no modal owns feedback. */
export function StartupStoreNoticeOwner() {
  const covered=useAppLockCovers();
  const modal=useSyncExternalStore(subscribeModal,()=>layerStack.modalDepth()>0,()=>false);
  const {messages}=useI18n();
  const cover=useRef(covered),words=useRef(messages.feedback);
  cover.current=covered;words.current=messages.feedback;
  useEffect(()=>{
    if(covered || modal)return;
    let live=true;
    void session.deliver(()=>live&&!cover.current&&layerStack.modalDepth()===0,notice=>{toast.show({tone:"warning",duration:"persistent",owner:"startup-store",
      title:notice.kind === "ios_backup_exclusion_failed" ? words.current.iosBackupProtectionFailedTitle : words.current.startupStoreConflictTitle,
      description:notice.kind === "ios_backup_exclusion_failed" ? words.current.iosBackupProtectionFailedDetail : words.current.startupStoreConflictDetail(notice.chosenPath,notice.legacyPath)});}).catch(()=>{});
    return ()=>{live=false;};
  },[covered,modal,messages.feedback]);
  return null;
}
