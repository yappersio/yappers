import { useEffect, useState } from "react";
import type { GroupInfo } from "../../bridge/groupsBridge";
import { scopedSearchMessages } from "../../bridge/scopedCategoriesBridge";
import { currentSessions } from "../../state/session/currentSession";
import { validateScopedSearchQuery } from "../scopedSpaces/scopedSearchModel";

const EMPTY:Readonly<Record<string,string>>=Object.freeze({});

/** Debounced indexed search; native history/key admission remains authoritative. */
export function useGroupSearch(accountId: string, groups: readonly GroupInfo[], query: string) {
  const identity=groups.map(g=>`${g.groupId}:${g.revision}:${g.syncing}:${g.archived}`).join(";");
  const [result,setResult]=useState<{query:string;identity:string;account:string;previews:Readonly<Record<string,string>>}|null>(null);
  useEffect(()=>{
    let live=true;const session=currentSessions.getSnapshot(), valid=validateScopedSearchQuery(query);
    if(!valid.ok)return;const needle=valid.query;
    const timer=setTimeout(()=>{void (async()=>{
      const queue=groups.filter(group=>!group.syncing&&!group.archived), previews:Record<string,string>={};
      const current=()=>live&&session?.accountId===accountId&&session.current();
      async function worker(){while(queue.length&&current()){
        const group=queue.shift()!;
        try{const page=await scopedSearchMessages(group.groupId,group.textChannelId,needle,null,1);const hit=page.results.find(hit=>hit.content.kind==="available");if(hit?.content.kind==="available"&&hit.content.text)previews[group.groupId]=hit.content.text;}catch{/* inaccessible history contributes no result */}
      }}
      await Promise.all([worker(),worker(),worker(),worker()]);
      if(current())setResult({account:accountId,query,identity,previews});
    })();},250);
    return()=>{live=false;clearTimeout(timer);};
  },[accountId,groups,query,identity]);
  return result?.account===accountId&&result.query===query&&result.identity===identity ? result.previews : EMPTY;
}
