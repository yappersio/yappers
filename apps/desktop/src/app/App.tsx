import { useCanonicalStore } from "../state/canonical/canonicalStore";
import { ShellGate } from "./shell/ShellGate";
import { OpenIntentGateOwner } from "./open-intents/OpenIntentOwners";
import { NativeOpenIntentOwner } from "./open-intents/nativeOpenIntents";
import { CommandSurface } from "./command/CommandSurface";
import { productRouter } from "./router/router";

export function App() {
  const state = useCanonicalStore((store) => store.loadState);
  const acceptSnapshot = useCanonicalStore((store) => store.acceptSnapshot);

  return (
    <>
      <OpenIntentGateOwner state={state} />
      <NativeOpenIntentOwner />
      <ShellGate state={state} onSnapshot={acceptSnapshot} />
      <CommandSurface navigate={productRouter.navigate} />
    </>
  );
}
