import { useState } from "react";
import Spinner from "./Spinner";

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
      <div role="status">
        <h2 className="text-xl font-semibold">Check your inbox</h2>
        <p className="mt-2 text-muted-foreground">
          If that address bought BitEverything Pro, we have emailed its license key to it. It can take a few minutes;
          check your spam folder too. Still nothing? Make sure you used the address from your Polar receipt.
        </p>
        <button
          type="button"
          className="btn-quiet mt-4"
          onClick={() => {
            setDone(false);
            setEmail("");
          }}
        >
          Try another address
        </button>
      </div>
    );
  }

  return (
    <form onSubmit={submit} noValidate className="space-y-4">
      <div className="space-y-2">
        <label htmlFor="recover-email" className="block font-semibold">
          Email used at checkout
        </label>
        <input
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
          placeholder="email@example.com"
          className="block min-h-11 w-full rounded-md border border-input bg-background px-3 text-base placeholder:text-muted-foreground aria-invalid:border-destructive aria-invalid:border-2"
        />
        {error && (
          <p id="recover-error" className="text-destructive">
            {error}
          </p>
        )}
      </div>
      {failed && (
        <p role="alert" className="text-destructive">
          We could not reach the license service. Try again in a minute, or contact support from your Polar receipt.
        </p>
      )}
      <button type="submit" disabled={sending} className="btn-primary w-full disabled:opacity-70 sm:w-auto">
        {sending && <Spinner className="text-current" />}
        {sending ? "Sending" : "Email my license"}
      </button>
    </form>
  );
}
