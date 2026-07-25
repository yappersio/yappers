import { useCanonicalStore } from "../state/canonical/canonicalStore";
import { ShellGate } from "./shell/ShellGate";
import { OpenIntentGateOwner } from "./open-intents/OpenIntentOwners";

export function App() {
  const state = useCanonicalStore((store) => store.loadState);
  const acceptSnapshot = useCanonicalStore((store) => store.acceptSnapshot);

  return (
    <>
      <OpenIntentGateOwner state={state} />
      <ShellGate state={state} onSnapshot={acceptSnapshot} />
    </>
  );
}
