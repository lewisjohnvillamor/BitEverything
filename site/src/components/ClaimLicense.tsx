import { useEffect, useRef, useState } from "react";
import { AlertTriangle, CheckCircle2, Clock, Loader2, MailQuestion } from "lucide-react";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import CopyButton from "./CopyButton";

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
    <ol className="space-y-4">
      <li>
        <p className="font-medium">1. Install BitEverything Pro (biteverything-mcp) and, for live results, the free app.</p>
        <p className="mt-1 text-sm text-muted-foreground">
          {proDownloadUrl ? (
            <a className="font-medium text-brand underline underline-offset-4" href={proDownloadUrl}>
              Download biteverything-mcp
            </a>
          ) : (
            <>The biteverything-mcp download is coming soon. Keep your key: it will work as soon as you install it.</>
          )}{" "}
          · <a className="font-medium text-brand underline underline-offset-4" href="/download/">Get the free app</a>
        </p>
      </li>
      <li className="space-y-2">
        <p className="font-medium">2. Activate your license in a terminal:</p>
        <div className="flex items-start gap-2">
          <pre className="min-w-0 flex-1 overflow-x-auto rounded-lg border bg-muted px-3 py-2 text-sm"><code>{activate}</code></pre>
          <CopyButton text={activate} label="Copy" />
        </div>
        <p className="text-sm text-muted-foreground">
          This leaves the key in your shell history. To avoid that, save the key in a file named license.txt and run{" "}
          <code className="rounded bg-muted px-1 py-0.5">biteverything-mcp activate license.txt</code>, or pipe it in with{" "}
          <code className="rounded bg-muted px-1 py-0.5">biteverything-mcp activate -</code>.
        </p>
      </li>
      <li className="space-y-2">
        <p className="font-medium">3. Connect your assistant, for example Claude Desktop:</p>
        <div className="flex items-start gap-2">
          <pre className="min-w-0 flex-1 overflow-x-auto rounded-lg border bg-muted px-3 py-2 text-sm"><code>{setup}</code></pre>
          <CopyButton text={setup} label="Copy" />
        </div>
      </li>
      <li>
        <p className="font-medium">4. Restart the assistant and ask it to find a file in a folder you allowed.</p>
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
        <Card className="shadow-none">
          <CardHeader>
            <CardTitle className="flex items-center gap-2 text-xl">
              <Loader2 className="size-5 animate-spin text-brand" aria-hidden="true" />
              <h2>Preparing your license…</h2>
            </CardTitle>
            <CardDescription>
              Your payment went through. We are waiting for the store to confirm it, which usually takes a few
              seconds. Keep this page open.
            </CardDescription>
          </CardHeader>
        </Card>
      )}

      {state.kind === "ready" && (
        <Card className="border-primary/40 shadow-none">
          <CardHeader>
            <CardTitle className="flex flex-wrap items-center gap-2 text-xl">
              <CheckCircle2 className="size-5 text-green-600 dark:text-green-400" aria-hidden="true" />
              <h2>Your BitEverything Pro license</h2>
              {state.tier && <Badge variant="secondary">{TIER_NAMES[state.tier] ?? state.tier}</Badge>}
            </CardTitle>
            <CardDescription>Keep this key somewhere safe. It is also sent to the email address you used to pay.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-8">
            <div className="flex flex-col gap-2 sm:flex-row sm:items-start">
              <pre
                className="min-w-0 flex-1 rounded-lg border bg-muted px-3 py-3 font-mono text-sm break-all whitespace-pre-wrap"
                aria-label="License key"
              >
                {state.license}
              </pre>
              <CopyButton text={state.license} label="Copy license" />
            </div>
            <section aria-labelledby="activate-title">
              <h3 id="activate-title" className="mb-3 text-lg font-semibold">
                Activate it
              </h3>
              <Steps license={state.license} proDownloadUrl={proDownloadUrl} />
            </section>
          </CardContent>
        </Card>
      )}

      {state.kind === "revoked" && (
        <Alert variant="destructive">
          <AlertTriangle aria-hidden="true" />
          <AlertTitle>
            <h2>This license has been revoked</h2>
          </AlertTitle>
          <AlertDescription>
            <p>
              The purchase for this checkout was refunded or cancelled, so its license no longer works. If you think
              this is a mistake, contact support from your Polar receipt.
            </p>
          </AlertDescription>
        </Alert>
      )}

      {state.kind === "timeout" && (
        <Alert>
          <Clock aria-hidden="true" />
          <AlertTitle>
            <h2>This is taking longer than usual</h2>
          </AlertTitle>
          <AlertDescription>
            <p>
              Your payment is safe. As soon as the store confirms it, your license key is emailed to the address you
              used at checkout. If it has not arrived in a few minutes, check your spam folder, reload this page, or{" "}
              <a className="font-medium text-brand underline underline-offset-4" href="/recover/">
                recover your license by email
              </a>
              .
            </p>
          </AlertDescription>
        </Alert>
      )}

      {state.kind === "missing" && (
        <Alert>
          <MailQuestion aria-hidden="true" />
          <AlertTitle>
            <h2>No purchase to show</h2>
          </AlertTitle>
          <AlertDescription>
            <p>
              This page shows your license right after checkout. If you already bought BitEverything Pro, your key is
              in the email from your purchase, or you can{" "}
              <a className="font-medium text-brand underline underline-offset-4" href="/recover/">
                recover it
              </a>
              . To buy a license, see{" "}
              <a className="font-medium text-brand underline underline-offset-4" href="/pricing/?plan=pro">
                pricing
              </a>
              .
            </p>
          </AlertDescription>
        </Alert>
      )}
    </div>
  );
}
