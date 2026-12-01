/**
 * Points at the ADE switcher once, from its left, after the pick or the first run of this
 * version. Got it, or opening the switcher, ends it for good for the user on this computer
 * (useTip in mode.ts). It sits in the bar, but its text does not drag the window.
 */
export default function AdeTip({ onDone }: { onDone: () => void }) {
  return (
    <div className="ade-tip" role="note" aria-label="Tip" data-tauri-drag-region="false">
      <span className="ade-tip-arrow" aria-hidden="true" />
      <span className="strong">Switch ADE, or use No ADE</span>
      <button className="btn sm primary" onClick={onDone}>
        Got it
      </button>
    </div>
  );
}
