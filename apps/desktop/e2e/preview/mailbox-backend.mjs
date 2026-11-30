// Preview-only configuration and effect-free probe outcomes use the current bridge shape.
import { hexId } from "./ids.mjs";
import { refuse } from "./scoped-context.mjs";
export const OPERATOR_MAILBOX_STORE_ID = hexId("store:operator-mailbox").slice(0,32);
export const PREVIEW_MAILBOX_SOURCE = {storeId:Array(16).fill(5),serviceKey:Array(32).fill(6),catalogEntry:[0]};
export function validSource(source) {
  const bytes = (value, count, exact) => Array.isArray(value) && value.length <= count && (!exact || value.length===count) && value.every((byte)=>Number.isInteger(byte)&&byte>=0&&byte<=255);
  return source && typeof source === "object" && Object.keys(source).sort().join(",")==="catalogEntry,serviceKey,storeId" && bytes(source.storeId,16,true) && bytes(source.serviceKey,32,true) && bytes(source.catalogEntry,2362,false);
}
export function sourceId(source) {return source.storeId.map((byte)=>byte.toString(16).padStart(2,"0")).join("");}
export function mailboxConfiguration(operatorAvailable, sources = []) {
  const configuredStores = [...new Set([
    ...(operatorAvailable ? [OPERATOR_MAILBOX_STORE_ID] : []), ...sources.map(sourceId),
  ])].sort();
  return { status: configuredStores.length ? "configured" : "missing_catalog", deliveryHealth: "unknown", signup: null, configuredStores, unavailableStores: [] };
}
export function mailboxHandlers(context) {
  const {state} = context;
  return {
    mailbox_settings() {return structuredClone(state.mailbox);},
    set_mailbox_settings({settings}) {
      const mailbox = state.mailbox;
      if(settings.choice === "operator") {
        mailbox.choice="operator";mailbox.customSources=null;
        Object.assign(mailbox, mailboxConfiguration(mailbox.operatorAvailable));
      } else if(settings.choice === "custom" && Array.isArray(settings.sources) && settings.sources.length<=64 && settings.sources.every(validSource)) {
        mailbox.choice="custom";mailbox.customSources=structuredClone(settings.sources);
        Object.assign(mailbox, mailboxConfiguration(mailbox.operatorAvailable, settings.sources));
      } else {refuse("mailbox_route_invalid");}
      mailbox.unavailableStores=[];
      return structuredClone(mailbox);
    },
    test_mailbox({source}) {
      if(!validSource(source)) return {ok:false,connectMs:null,error:"invalid_catalog"};
      if(context.offline || context.world.serverDown) return {ok:false,connectMs:null,error:"unreachable"};
      return {ok:true,connectMs:312,error:null};
    },
  };
}
