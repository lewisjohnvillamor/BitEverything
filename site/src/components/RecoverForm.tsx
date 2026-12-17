import { useState } from "react";
import { Loader2, MailCheck } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";

export default function RecoverForm({ licensingUrl }: { licensingUrl: string }) {
  const [email, setEmail] = useState("");
  const [sending, setSending] = useState(false);
  const [done, setDone] = useState(false);
  const [error, setError] = useState("");
  const [failed, setFailed] = useState(false);

  async function submit(e: React.FormEvent<HTMLFormElement>) {
    e.preventDefault();
    const value = email.trim();
    if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value)) {
      setError("Enter the email address you used at checkout.");
      return;
    }
    setError("");
    setFailed(false);
    setSending(true);
    // The service answers 200 whether or not the address bought a license (and when it is
    // rate-limited), so any other answer, or no answer, is a real fault worth showing.
    let ok = false;
    try {
      const res = await fetch(`${licensingUrl}/v1/recover`, {
        method: "POST",
        headers: { "Content-Type": "application/json", Accept: "application/json" },
        body: JSON.stringify({ email: value }),
      });
      ok = res.ok;
    } catch {
      ok = false;
    }
    setSending(false);
    if (ok) {
      setDone(true);
    } else {
      setFailed(true);
    }
  }

  if (done) {
    return (
      <Alert role="status">
        <MailCheck aria-hidden="true" />
        <AlertTitle>
          <h2>Check your inbox</h2>
        </AlertTitle>
        <AlertDescription>
          <p>
            If that address bought BitEverything Pro, we have emailed its license key to it. It can take a few minutes;
            check your spam folder too. Still nothing? Make sure you used the address from your Polar receipt.
          </p>
          <button
            type="button"
            className="mt-2 font-medium text-brand underline underline-offset-4"
            onClick={() => {
              setDone(false);
              setEmail("");
            }}
          >
            Try another address
          </button>
        </AlertDescription>
      </Alert>
    );
  }

  return (
    <form onSubmit={submit} noValidate className="space-y-4">
      <div className="space-y-2">
        <Label htmlFor="recover-email">Email used at checkout</Label>
        <Input
          id="recover-email"
          name="email"
          type="email"
          autoComplete="email"
          inputMode="email"
          required
          value={email}
          onChange={(e) => setEmail(e.target.value)}
          aria-invalid={error ? true : undefined}
          aria-describedby={error ? "recover-error" : undefined}
          placeholder="you@example.com"
          className="h-11"
        />
        {error && (
          <p id="recover-error" className="text-sm text-destructive">
            {error}
          </p>
        )}
      </div>
      {failed && (
        <p role="alert" className="text-sm text-destructive">
          We could not reach the license service. Try again in a minute, or contact support from your Polar receipt.
        </p>
      )}
      <Button type="submit" size="lg" disabled={sending} className="w-full sm:w-auto">
        {sending && <Loader2 className="animate-spin" aria-hidden="true" />}
        {sending ? "Sending…" : "Email my license"}
      </Button>
    </form>
  );
}
