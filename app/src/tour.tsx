/** The setup guide. It opens by itself once, and again from the settings. */
import { useEffect, useRef, useState, type ReactNode } from "react";
import type { Settings } from "./api";
import { BrowserSetup, ExtraSpeed, SavingSettings, ThemeSetting, useSettings, VideoSettings } from "./settings";
import { Dialog, Problem } from "./ui";

export function Tour({ initial, onSaved, onClose }: { initial: Settings; onSaved: (s: Settings) => void; onClose: () => void }) {
  const { s, set, latest, error } = useSettings(initial, onSaved);
  const [at, setAt] = useState(0);
  const next = useRef<HTMLButtonElement>(null);
  useEffect(() => next.current?.focus(), [at]);
  const steps: { title: string; text: string; body: ReactNode }[] = [
    { title: "Welcome to Wormhole", text: "This guide takes about two minutes. Every step is optional, and you can change it all later in Settings.",
      body: <div className="card"><ThemeSetting /></div> },
    { title: "Where should files go?", text: "You can still pick another folder for a single download.",
      body: <div className="card"><SavingSettings s={s} set={set} /></div> },
    { title: "Connect your browser", text: "Downloads you click then open in Wormhole, and videos get a download button.",
      body: <div className="card"><BrowserSetup /></div> },
    { title: "Videos", text: "Pages such as YouTube need extra tools. Skip them if you only download files.",
      body: <div className="card"><VideoSettings s={s} set={set} /></div> },
    { title: "Extra speed", text: "Everything that proved faster in tests is already on. These only help in some cases and have a downside, so the choice is yours.",
      body: <div className="card"><ExtraSpeed s={s} set={set} /></div> },
    { title: "You are ready", text: "Three ways to start a download:",
      body: <ul className="ways">
        <li>Click a download in your browser, once it is connected.</li>
        <li>Copy a link, then press Ctrl+V in Wormhole.</li>
        <li>Choose "Add download" for several links, a torrent file or more options.</li>
      </ul> },
  ];
  const last = at === steps.length - 1;
  const finish = async () => {
    await set({ toured: true });
    // Close even if saving failed; the guide then simply returns next time.
    onSaved({ ...latest.current, toured: true });
    onClose();
  };
  const { title, text, body } = steps[at];
  return (
    <Dialog title={title} onClose={finish}>
      <div className="tour">
        <p>{text}</p>
        {error && <Problem>Not saved. {error}</Problem>}
        {body}
      </div>
      <footer>
        <span className="start hint">Step {at + 1} of {steps.length}</span>
        {!last && <button onClick={finish}>Skip guide</button>}
        {at > 0 && <button onClick={() => setAt(at - 1)}>Back</button>}
        <button ref={next} className="primary" onClick={() => (last ? finish() : setAt(at + 1))}>{last ? "Finish" : "Next"}</button>
      </footer>
    </Dialog>
  );
}
