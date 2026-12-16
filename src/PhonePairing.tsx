import { useCallback, useEffect, useId, useRef, useState } from "react";
import { t3PhonePairing, toErrorView } from "./api";
import { Check, Close, Copy } from "./icons";
import type { PhonePairingView } from "./types";

/**
 * Pairs T3 Code's mobile app with a sandbox's T3: scan the QR code, or type the server URL and
 * the pairing code. Each opening asks for a new code, and New code asks again. The code lives
 * only in this dialog, never in the app's state.
 */
export default function PhonePairing({ id, name, onClose }: { id: string; name: string; onClose: () => void }) {
  const titleId = useId();
  const box = useRef<HTMLDivElement>(null);
  const [pairing, setPairing] = useState<PhonePairingView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState<"url" | "code" | null>(null);

  const load = useCallback(() => {
    setPairing(null);
    setError(null);
    setCopied(null);
    let live = true;
    t3PhonePairing(id).then(
      (p) => live && setPairing(p),
      (e) => live && setError(toErrorView(e).message),
    );
    return () => {
      live = false;
    };
  }, [id]);

  useEffect(() => load(), [load]);

  useEffect(() => {
    box.current?.focus({ preventScroll: true });
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      onClose();
    };
    document.addEventListener("keydown", key);
    return () => document.removeEventListener("keydown", key);
  }, [onClose]);

  const copy = (what: "url" | "code", text: string) => {
    void navigator.clipboard?.writeText(text).then(
      () => setCopied(what),
      () => setCopied(null),
    );
  };

  const field = (what: "url" | "code", label: string, value: string) => (
    <div className="phone-field">
      <span className="small muted">{label}</span>
      <div className="ssh dialog-copy">
        <code className="ssh-box" aria-label={label}>
          <span>{value}</span>
        </code>
        <button className="btn md" onClick={() => copy(what, value)}>
          {copied === what ? <Check /> : <Copy />}
          {copied === what ? "Copied" : "Copy"}
        </button>
      </div>
    </div>
  );

  return (
    <div className="dialog-scrim">
      <div ref={box} className="dialog" role="dialog" aria-modal="true" aria-labelledby={titleId} tabIndex={-1}>
        <div className="dialog-head">
          <h2 id={titleId} className="dialog-title">
            Pair a phone with {name}
          </h2>
          <button className="icon-btn" aria-label="Close" onClick={onClose}>
            <Close />
          </button>
        </div>
        {error ? (
          <p className="small red" role="alert">
            {error}
          </p>
        ) : !pairing ? (
          <p className="muted" role="status">
            Making a pairing code…
          </p>
        ) : (
          <>
            <p className="muted">In T3 Code on your phone, scan this code, or add an environment with the server URL and pairing code.</p>
            <img className="phone-qr" alt={`QR code to pair a phone with ${name}`} src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(pairing.qrSvg)}`} />
            {field("url", "Server URL", pairing.serverUrl)}
            {field("code", "Pairing code", pairing.code)}
            <p className="small muted">
              Works once, within {pairing.expiresMinutes} minutes.
            </p>
          </>
        )}
        <div className="dialog-foot">
          <button className="btn md" onClick={load} disabled={!pairing && !error}>
            New code
          </button>
          <button className="btn md primary" onClick={onClose}>
            Done
          </button>
        </div>
      </div>
    </div>
  );
}
