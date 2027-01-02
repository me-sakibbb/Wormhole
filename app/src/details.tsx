/** The panel beside the list: everything about the selected download. */
import { Fragment, useEffect, useMemo, useState } from "react";
import { api, clock, duration, joining, moment, size, type Active, type Item, type SpeedGraph } from "./api";
import { Icon, IconButton, Problem, type Command } from "./ui";

export const HISTORY = 120;
const COLUMNS = 24;
const CELLS = COLUMNS * 9;
const KINDS = { file: "File", stream: "Video stream", video: "Video from a web page", torrent: "Torrent" };

export function Details({ item, live, commands, remedies, onClose, onCopy }: {
  item: Item; live?: Active; commands: Command[];
  /** What can be done about its problem. */
  remedies: Command[]; onClose: () => void; onCopy: () => void;
}) {
  const total = live?.total ?? item.total;
  const done = live?.done ?? item.done;
  const percent = total ? Math.min(100, Math.floor((done / total) * 100)) : null;
  return (
    <aside className="details" aria-label="Download details">
      <div className="details-head"><h2 title={live?.name || item.name}>{live?.name || item.name}</h2><IconButton icon="close" label="Close details" keys="Esc" onClick={onClose} /></div>
      <div className="details-body">
        {item.problem ? <div className={`trouble ${item.state}`} role={item.state === "failed" ? "alert" : "status"}>
          <h3>{item.problem.title}</h3>
          {item.problem.detail && <p>{item.problem.detail}</p>}
          {item.state === "waiting" && item.next_try !== null && <p>Next try at {clock(item.next_try)}.</p>}
          {remedies.length > 0 && <div>{remedies.map((c) => <button key={c.label} type="button" onClick={c.run}><Icon name={c.icon} />{c.label}</button>)}</div>}
        </div> : item.error && <Problem>{item.error}</Problem>}
        <div className="commands">{commands.map((c) => <button key={c.label} type="button" className={c.danger ? "danger" : ""} onClick={c.run}><Icon name={c.icon} />{c.label}</button>)}</div>
        {item.stopping === "saving" && <p className="none" role="status">Saving what was recorded.</p>}
        {live && !item.stopping && <>
          {live.live && !live.joining && <p className="none">This is live. Wormhole records it until it ends or you choose "Stop and save".</p>}
          {live.joining ? <section><h3>{joining(item)}</h3><p className="none">Everything has arrived. Large videos can take a while.</p></section> : <Speed live={live} />}
          {live.total !== null && (live.pieces.length > 0 || live.have.length > 0) && <FileMap live={live} total={live.total} percent={percent!} />}
          {live.routes.length > 1 && <section>
            <h3>Where the data comes from</h3>
            <table>
              <thead><tr><th>Route</th><th>Received</th><th>Per connection</th></tr></thead>
              <tbody>{[...live.routes].sort((a, b) => b[1] - a[1]).slice(0, 6).map(([label, bytes, speed]) => (
                <tr key={label}><td title={label}>{label}</td><td>{size(bytes)}</td><td>{size(speed)}/s</td></tr>
              ))}</tbody>
            </table>
          </section>}
        </>}
        {item.state !== "running" && <SavedSpeed key={item.id} item={item} />}
        <dl>
          <dt>Size</dt><dd>{total === null && !done ? "Not known yet" : live?.live ? `${size(done)} so far` : item.state === "done" || !done ? size(total) : `${size(done)} of ${size(total)}${percent === null ? "" : ` (${percent}%)`}`}</dd>
          <dt>Type</dt><dd>{KINDS[item.kind]}</dd>
          <dt>Folder</dt><dd><Path value={item.dir} /></dd>
          {item.move_to && <><dt>Moves to</dt><dd><Path value={item.move_to} /><small>as soon as it is finished</small></dd></>}
          <dt>Added</dt><dd>{moment(item.added)}</dd>
          {item.finished && <><dt>Finished</dt><dd>{moment(item.finished)}</dd></>}
          {item.state === "done" && item.took !== null && <><dt>Total time</dt><dd>{duration(item.took)}<small>from start to usable file, without pauses</small></dd></>}
          <dt>Link</dt><dd className="link"><span title={item.url}>{item.url}</span><IconButton icon="copy" label="Copy link" onClick={onCopy} /></dd>
        </dl>
      </div>
    </aside>
  );
}

/** Breaks between folder names instead of inside them. */
function Path({ value }: { value: string }) {
  return value.split(/(?<=[\\/])/).map((part, i) => <Fragment key={i}>{part}<wbr /></Fragment>);
}

/** `room` is how many values fit across the full width. */
function Graph({ values, room, top, label }: { values: number[]; room: number; top: number; label: string }) {
  const x = (i: number) => (i / (room - 1)) * 100;
  const points = values.map((v, i) => `${x(i)},${40 - (v / top) * 38}`).join(" ");
  return (
    <svg className="graph" viewBox="0 0 100 40" preserveAspectRatio="none" role="img" aria-label={label}>
      <polygon points={`0,40 ${points} ${x(values.length - 1)},40`} />
      <polyline points={points} />
    </svg>
  );
}

/** The speed over the whole download, once it has stopped. */
function SavedSpeed({ item }: { item: Item }) {
  // Undefined while loading, so that nothing flashes up.
  const [saved, setSaved] = useState<SpeedGraph | null>();
  useEffect(() => {
    let current = true;
    api.speeds(item.id).then((s) => { if (current) setSaved(s); }).catch(() => {});
    return () => { current = false; };
  }, [item.id, item.state]);
  if (saved === undefined || (!saved && !item.done)) return null;
  if (!saved) return <section><h3>Speed</h3><p className="none">No speed was recorded for this download.</p></section>;
  const top = Math.max(...saved.speeds, 1);
  const values = saved.speeds.length > 1 ? saved.speeds : [saved.speeds[0], saved.speeds[0]];
  const time = saved.seconds < 1 ? "under 1 s" : duration(saved.seconds);
  return (
    <section>
      <h3>Speed<span>{size(saved.average)}/s on average</span></h3>
      <Graph values={values} room={values.length} top={top} label={`Speed over the whole download: ${size(saved.average)} per second on average, highest ${size(top)} per second, in ${time}`} />
      <div className="caption"><span>Receiving data, {time}</span><span>Highest {size(top)}/s</span></div>
    </section>
  );
}

function Speed({ live }: { live: Active }) {
  const top = Math.max(...live.history, 1);
  const left = live.total !== null && live.speed > 0 ? duration((live.total - live.done) / live.speed) : "";
  return (
    <section>
      <div className="speed"><strong>{size(live.speed)}/s</strong><span>{left && `${left} left`}</span></div>
      <Graph values={live.history} room={HISTORY} top={top} label={`Speed over the last minute, highest ${size(top)} per second`} />
      <div className="caption"><span>Last minute</span><span>Highest {size(top)}/s</span></div>
    </section>
  );
}

/** The whole file as a grid. Each cell is an equal share of it, filled as its data arrives. */
function FileMap({ live, total, percent }: { live: Active; total: number; percent: number }) {
  const cells = useMemo(() => {
    const share = total / CELLS;
    const filled = new Float64Array(CELLS), busy = new Set<number>();
    const ranges = [...live.have, ...live.pieces.map(([start, pos]) => [start, pos] as [number, number])].sort((a, b) => a[0] - b[0]);
    let reached = 0; // Ranges overlap; count every byte once.
    for (const [start, end] of ranges) {
      const from = Math.max(start, reached);
      if (end <= from) continue;
      reached = end;
      for (let c = Math.floor(from / share); c < CELLS && c * share < end; c++)
        filled[c] += (Math.min(end, (c + 1) * share) - Math.max(from, c * share)) / share;
    }
    for (const [, pos, end] of live.pieces) if (pos < end) busy.add(Math.min(CELLS - 1, Math.floor(pos / share)));
    return Array.from(filled, (f, c) => ({ f, busy: busy.has(c) }));
  }, [live, total]);
  return (
    <section>
      <h3>File map<span>{live.connections} {live.connections === 1 ? "connection" : "connections"}</span></h3>
      <svg className="map" viewBox={`0 0 ${COLUMNS * 12 - 2} ${(CELLS / COLUMNS) * 12 - 2}`} role="img" aria-label={`${percent}% of the file received by ${live.connections} connections`}>
        {cells.map(({ f, busy }, c) => (
          <rect key={c} x={(c % COLUMNS) * 12} y={Math.floor(c / COLUMNS) * 12} width="10" height="10" rx="2"
            className={busy ? "busy" : f > 0.999 ? "full" : f > 0 ? "part" : ""} />
        ))}
      </svg>
      <div className="caption legend"><span className="full">Received</span><span className="busy">Arriving</span><span>To come</span></div>
    </section>
  );
}
