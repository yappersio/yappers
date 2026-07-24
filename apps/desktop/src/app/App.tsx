import { useCanonicalStore } from "../state/canonical/canonicalStore";
import { ShellGate } from "./shell/ShellGate";

export function App() {
  const state = useCanonicalStore((store) => store.loadState);
  const acceptSnapshot = useCanonicalStore((store) => store.acceptSnapshot);

  return <ShellGate state={state} onSnapshot={acceptSnapshot} />;
}
