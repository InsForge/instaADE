import { useId, useRef, useState } from "react";
import type { KeyboardEvent, ReactNode } from "react";
import { AdeBadge, modeName, NO_ADE_LINE } from "./ades";
import type { Mode } from "./ades";
import { openExternal, thisComputer } from "./common";
import { Check } from "./icons";
import { Wordmark } from "./MainHeader";
import type { AppState } from "./types";

interface Props {
  state: AppState;
  /** The error and notice banners, under the header. */
  banners: ReactNode;
  /** Saves the pick. */
  onContinue: (mode: Mode) => void;
}

/**
 * Asks once, after sign-in, where the user codes. It lists the ADEs like the switcher's menu:
 * the ones on this computer, then the others, then No ADE, which is picked at first. An ADE
 * that is not here can be picked too: the list then offers its download.
 */
export default function AdePicker({ state, banners, onContinue }: Props) {
  const [picked, setPicked] = useState<Mode>("instabox");
  const group = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const here = state.ades.filter((a) => a.version !== null);
  const missing = state.ades.filter((a) => a.version === null);
  const computer = thisComputer();

  // A radio group: the arrow keys, Home and End move the pick and the focus.
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const list = [...(group.current?.querySelectorAll<HTMLButtonElement>('[role="radio"]') ?? [])];
    const i = list.indexOf(document.activeElement as HTMLButtonElement);
    if (i < 0) return;
    let to: number;
    if (e.key === "ArrowDown" || e.key === "ArrowRight") to = i + 1;
    else if (e.key === "ArrowUp" || e.key === "ArrowLeft") to = i - 1;
    else if (e.key === "Home") to = 0;
    else if (e.key === "End") to = -1;
    else return;
    e.preventDefault();
    const next = list[(to + list.length) % list.length];
    next.focus();
    setPicked(next.dataset.mode as Mode);
  };

  const radio = (m: Mode, line: string, download?: string) => {
    const checked = m === picked;
    const name = modeName(state, m);
    return (
      <div key={m} className={`pick-ade-row${download ? " has-get" : ""}`}>
        <button
          role="radio"
          aria-checked={checked}
          tabIndex={checked ? 0 : -1}
          data-mode={m}
          className="ade-item"
          onClick={() => setPicked(m)}
        >
          <AdeBadge id={m} size={24} />
          <span className="ade-item-text">
            <span className="strong">{name}</span>
            <span className="small muted">{line}</span>
          </span>
          {checked && <Check />}
        </button>
        {/* Next to the row, not in it: getting an ADE does not pick it. */}
        {download && (
          <button className="tag pick-ade-get" aria-label={`Get it: download ${name}`} onClick={() => openExternal(download)}>
            Get it
          </button>
        )}
      </div>
    );
  };

  return (
    <>
      <div className="main-list-header">
        <header className="main-hero-toolbar main-nav-compact" data-tauri-drag-region="deep">
          <Wordmark />
        </header>
        {banners}
      </div>
      <div className="scroll pick-ade">
        <div className="pick-ade-head">
          <h1 id={titleId} className="list-title">
            Where do you code?
          </h1>
          <p className="small muted">Your sandboxes open in this app. You can change it anytime from the top bar.</p>
        </div>
        <div ref={group} role="radiogroup" aria-labelledby={titleId} className="pick-ade-list" onKeyDown={onKeyDown}>
          {here.length > 0 && <span className="ade-menu-label">On {computer}</span>}
          {here.map((a) => radio(a.id, `On ${computer}`))}
          {here.length > 0 && missing.length > 0 && <div className="menu-sep" role="separator" />}
          {missing.length > 0 && <span className="ade-menu-label">Not on {computer}</span>}
          {missing.map((a) => radio(a.id, "Download it first", a.downloadUrl || undefined))}
          {state.ades.length > 0 && <div className="menu-sep" role="separator" />}
          {radio("instabox", NO_ADE_LINE)}
        </div>
      </div>
      <div className="foot">
        <button className="btn primary lg" onClick={() => onContinue(picked)}>
          {picked === "instabox" ? "Continue" : `Continue with ${modeName(state, picked)}`}
        </button>
      </div>
    </>
  );
}
