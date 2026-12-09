import { OverlayApp } from "./components/OverlayApp";
import { PinApp } from "./components/PinApp";
import { ShelfApp } from "./components/ShelfApp";

export function App() {
  const params = new URLSearchParams(window.location.search);
  const view = params.get("view");

  if (view === "overlay") {
    const monitorIndex = Number.parseInt(params.get("monitor") ?? "0", 10);
    return (
      <OverlayApp
        monitorIndex={Number.isFinite(monitorIndex) ? monitorIndex : 0}
      />
    );
  }

  if (view === "pin") {
    const captureId = params.get("id") ?? "";
    if (captureId) {
      return <PinApp captureId={captureId} />;
    }
  }

  return <ShelfApp />;
}

export default App;
