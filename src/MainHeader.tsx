import { lazy, Suspense, useEffect, useRef, useState } from "react";
import symbol from "./assets/main-view/instabox-symbol.svg";
import AdeSwitcher from "./AdeSwitcher";
import AdeTip from "./AdeTip";
import type { Mode } from "./ades";
import { themeOf } from "./hero/AppBackground";
import HeroAtmosphere from "./hero/HeroAtmosphere";
import { useHeroSettings } from "./hero/HeroSettings";
import type { AppState } from "./types";

// The cube is a browser preview layout only, so the desktop build leaves out its renderer.
const HeroCube = import.meta.env.DEV ? lazy(() => import("./hero/HeroCube").then((m) => ({ default: m.HeroCube }))) : null;

interface Props {
  state: AppState;
  mode: Mode;
  switcherOpen: boolean;
  onSwitcherOpenChange: (open: boolean) => void;
  onChoose: (mode: Mode) => void;
  /** The one-time tip under the switcher. */
  tip: boolean;
  onTipDone: () => void;
  showHero?: boolean;
}

/** The instabox mark at the left of the header. */
export const Wordmark = () => (
  <div className="main-wordmark" role="img" aria-label="InstaBox">
    <img className="main-wordmark-symbol" src={symbol} alt="" />
  </div>
);

/** The list's header: the instabox mark and the ADE switcher, over the mode's background. */
export default function MainHeader(props: Props) {
  const { state, mode, switcherOpen, onSwitcherOpenChange, onChoose, tip, onTipDone, showHero = false } = props;
  const theme = themeOf(mode);
  const settings = useHeroSettings(theme);
  const toolbar = useRef<HTMLElement>(null);
  const [stuck, setStuck] = useState(false);

  useEffect(() => {
    if (!showHero) return;
    const nav = toolbar.current;
    const scroll = nav?.closest(".scroll");
    const heading = scroll?.querySelector(".list-head");
    if (!nav || !scroll || !heading) return;
    // The solid header begins when the sandbox heading docks below the nav.
    const update = () => setStuck(heading.getBoundingClientRect().top <= nav.getBoundingClientRect().bottom);
    update();
    scroll.addEventListener("scroll", update, { passive: true });
    window.addEventListener("resize", update);
    return () => {
      scroll.removeEventListener("scroll", update);
      window.removeEventListener("resize", update);
    };
  }, [showHero]);

  // The bar drags the window, except on its buttons. With the ADE menu open, a press on the bar
  // closes the menu instead.
  return (
    <>
      <header
        ref={toolbar}
        className={`main-hero-toolbar${showHero ? "" : " main-nav-compact"}`}
        data-stuck={stuck}
        data-tauri-drag-region={switcherOpen ? undefined : "deep"}
      >
        <Wordmark />
        <AdeSwitcher state={state} mode={mode} open={switcherOpen} onOpenChange={onSwitcherOpenChange} onChoose={onChoose} />
      </header>
      {/* Out of the bar, so its text does not drag the window. It floats over the list, so
          nothing moves, and covers New sandbox until Got it. */}
      {tip && <AdeTip onDone={onTipDone} />}
      {showHero && HeroCube && (
        <div className="main-hero" style={settings.style}>
          <HeroAtmosphere ade={theme} patternSettings={settings.values} />
          <Suspense fallback={null}>
            <HeroCube ade={theme} />
          </Suspense>
        </div>
      )}
    </>
  );
}
