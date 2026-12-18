import { useEffect, useRef, useState } from "react";
import CopyButton from "./CopyButton";
import Spinner from "./Spinner";

interface Props {
  licensingUrl: string;
  /** Download location of biteverything-mcp; empty while it is not published yet. */
  proDownloadUrl?: string;
  /** Poll interval and total wait, in milliseconds. */
  intervalMs?: number;
  timeoutMs?: number;
}

type State =
  | { kind: "loading" }
  | { kind: "missing" }
  | { kind: "waiting"; tries: number }
  | { kind: "ready"; license: string; tier: string }
  | { kind: "revoked" }
  | { kind: "timeout" };

const TIER_NAMES: Record<string, string> = { personal: "Personal", professional: "Professional", team: "Team" };

function Steps({ license, proDownloadUrl }: { license: string; proDownloadUrl: string }) {
  const activate = `biteverything-mcp activate ${license}`;
  const setup = "biteverything-mcp setup --install claude-desktop";
  return (
    <ol className="space-y-6">
      <li>
        <p className="font-semibold">1. Install BitEverything Pro (biteverything-mcp) and, for live results, the free app.</p>
        <p className="mt-1 text-muted-foreground">
          {proDownloadUrl ? (
            <a className="link" href={proDownloadUrl}>
              Download biteverything-mcp
            </a>
          ) : (
            <>The biteverything-mcp download is coming soon. Keep your key: it will work as soon as you install it.</>
          )}{" "}
          · <a className="link" href="/download/">Get the free app</a>
        </p>
      </li>
      <li className="space-y-2">
        <p className="font-semibold">2. Activate your license in a terminal:</p>
        <div className="flex flex-col gap-2 sm:flex-row sm:items-start">
          <pre className="code-block code-lines min-w-0 flex-1" tabIndex={0} role="region" aria-label="Activate command"><code><span className="ln">{activate}</span></code></pre>
          <CopyButton text={activate} label="Copy" />
        </div>
        <p className="text-muted-foreground">
          This leaves the key in your shell history. To avoid that, save the key in a file named license.txt and run{" "}
          <code className="q">biteverything-mcp activate license.txt</code>, or pipe it in with{" "}
          <code className="q">biteverything-mcp activate -</code>.
        </p>
      </li>
      <li className="space-y-2">
        <p className="font-semibold">3. Connect your assistant, for example Claude Desktop:</p>
        <div className="flex flex-col gap-2 sm:flex-row sm:items-start">
          <pre className="code-block code-lines min-w-0 flex-1" tabIndex={0} role="region" aria-label="Setup command"><code><span className="ln">{setup}</span></code></pre>
          <CopyButton text={setup} label="Copy" />
        </div>
      </li>
      <li>
        <p className="font-semibold">4. Restart the assistant and ask it to find a file in a folder you allowed.</p>
      </li>
    </ol>
  );
}

export default function ClaimLicense({ licensingUrl, proDownloadUrl = "", intervalMs = 3000, timeoutMs = 120000 }: Props) {
  const [state, setState] = useState<State>({ kind: "loading" });
  const stopped = useRef(false);

  useEffect(() => {
    const id = new URLSearchParams(window.location.search).get("checkout_id")?.trim();
    if (!id) {
      setState({ kind: "missing" });
      return;
    }
    stopped.current = false;
    const started = Date.now();
    let tries = 0;
    let timer: number | undefined;
    let controller: AbortController | undefined;

    async function poll() {
      if (stopped.current) return;
      tries += 1;
      setState({ kind: "waiting", tries });
      controller = new AbortController();
      try {
        const res = await fetch(`${licensingUrl}/v1/claim?checkout_id=${encodeURIComponent(id!)}`, {
          headers: { Accept: "application/json" },
          cache: "no-store",
          signal: controller.signal,
        });
        if (res.status === 200) {
          const body = (await res.json()) as { license?: string; tier?: string };
          if (body.license) {
            stopped.current = true;
            setState({ kind: "ready", license: body.license, tier: body.tier ?? "" });
            return;
          }
        } else if (res.status === 410) {
          stopped.current = true;
          setState({ kind: "revoked" });
          return;
        }
        // 404 {error:"pending"} and any other answer: the purchase is still being processed.
      } catch {
        // Network error: keep trying until the time runs out.
      }
      if (Date.now() - started + intervalMs > timeoutMs) {
        stopped.current = true;
        setState({ kind: "timeout" });
        return;
      }
      timer = window.setTimeout(poll, intervalMs);
    }

    poll();
    return () => {
      stopped.current = true;
      if (timer) window.clearTimeout(timer);
      controller?.abort();
    };
  }, [licensingUrl, intervalMs, timeoutMs]);

  return (
    <div aria-live="polite" aria-busy={state.kind === "loading" || state.kind === "waiting"}>
      {(state.kind === "loading" || state.kind === "waiting") && (
        <Note>
          <h2 className="flex items-center gap-3 text-xl font-semibold">
            <Spinner />
            Preparing your license
          </h2>
          <p className="mt-2 text-muted-foreground">
            Your payment went through. We are waiting for the store to confirm it, which usually takes a few seconds.
            Keep this page open.
          </p>
        </Note>
      )}

      {state.kind === "ready" && (
        <Note>
          <h2 className="text-xl font-semibold">
            Your BitEverything Pro license
            {state.tier && (
              <span className="ml-2 text-base font-normal text-muted-foreground">
                ({TIER_NAMES[state.tier] ?? state.tier} tier)
              </span>
            )}
          </h2>
          <p className="mt-2 text-muted-foreground">
            Keep this key somewhere safe. It is also sent to the email address you used to pay.
          </p>
          <div className="mt-5 flex flex-col gap-2 sm:flex-row sm:items-start">
            <pre className="code-block min-w-0 flex-1 break-all whitespace-pre-wrap" aria-label="License key">
              {state.license}
            </pre>
            <CopyButton text={state.license} label="Copy license" />
          </div>
          <section aria-labelledby="activate-title" className="mt-8">
            <h3 id="activate-title" className="mb-4 text-lg font-semibold">
              Activate it
            </h3>
            <Steps license={state.license} proDownloadUrl={proDownloadUrl} />
          </section>
        </Note>
      )}

      {state.kind === "revoked" && (
        <Note role="alert">
          <h2 className="text-xl font-semibold">This license has been revoked</h2>
          <p className="mt-2 text-muted-foreground">
            The purchase for this checkout was refunded or cancelled, so its license no longer works. If you think this
            is a mistake, contact support from your Polar receipt.
          </p>
        </Note>
      )}

      {state.kind === "timeout" && (
        <Note>
          <h2 className="text-xl font-semibold">This is taking longer than usual</h2>
          <p className="mt-2 text-muted-foreground">
            Your payment is safe. As soon as the store confirms it, your license key is emailed to the address you used
            at checkout. If it has not arrived in a few minutes, check your spam folder, reload this page, or{" "}
            <a className="link" href="/recover/">
              recover your license by email
            </a>
            .
          </p>
        </Note>
      )}

      {state.kind === "missing" && (
        <Note>
          <h2 className="text-xl font-semibold">No purchase to show</h2>
          <p className="mt-2 text-muted-foreground">
            This page shows your license right after checkout. If you already bought BitEverything Pro, your key is in
            the email from your purchase, or you can{" "}
            <a className="link" href="/recover/">
              recover it
            </a>
            . To buy a license, see{" "}
            <a className="link" href="/pricing/?plan=pro">
              pricing
            </a>
            .
          </p>
        </Note>
      )}
    </div>
  );
}

function Note({ children, role }: { children: React.ReactNode; role?: string }) {
  return (
    <div role={role} className="rounded-md border p-5 sm:p-6">
      {children}
    </div>
  );
}
