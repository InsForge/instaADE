import { Check } from "./icons";

/** Steps InstaADE follows: a tick on each one done, a pulsing dot on the one the user is on,
 * the number on the later ones. Nothing else says that InstaADE follows. */
export default function FollowedSteps({ steps, done }: { steps: string[]; done: number }) {
  return (
    <ol className="dialog-steps followed">
      {steps.map((s, i) => {
        const at = i < done ? "done" : i === done ? "current" : "later";
        return (
          <li key={s} className={at} aria-current={at === "current" ? "step" : undefined} aria-label={at === "done" ? `Done: ${s}` : undefined}>
            <span className="next-step-marker" aria-hidden="true">
              {at === "done" ? <Check /> : at === "current" ? <span className="next-step-dot" /> : `${i + 1}.`}
            </span>
            <span>{s}</span>
          </li>
        );
      })}
    </ol>
  );
}
