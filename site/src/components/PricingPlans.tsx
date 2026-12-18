import { useEffect, useState } from "react";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";

export interface PlanTier {
  id: string;
  name: string;
  price: number;
  users: number;
  devices: number;
  blurb: string;
  checkoutUrl: string;
  ready: boolean;
}

interface Props {
  tiers: PlanTier[];
  proIncludes: string[];
  freeIncludes: string[];
  downloadHref: string;
}

type Plan = "free" | "pro";

const toggleItem =
  "h-11 justify-center rounded-[5px] max-sm:w-full max-sm:px-2 border-0 px-5 text-[0.9375rem] font-medium text-muted-foreground hover:bg-accent hover:text-foreground " +
  "data-[state=on]:bg-background data-[state=on]:font-semibold data-[state=on]:text-foreground data-[state=on]:shadow-[0_0_0_1px_var(--input)] " +
  "data-[state=on]:hover:bg-background focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-2 focus-visible:outline-ring focus-visible:ring-0";

function BuyAction({ tier, className = "" }: { tier: PlanTier; className?: string }) {
  return tier.ready ? (
    <a href={tier.checkoutUrl} rel="noopener" className={"btn-primary " + className}>
      Buy {tier.name}
    </a>
  ) : (
    // TODO: enable once the Polar checkout link for this tier is set (src/config.ts, POLAR_CHECKOUT).
    <button type="button" disabled className={"btn-disabled " + className} aria-label={`Buy ${tier.name}: coming soon`}>
      Coming soon
    </button>
  );
}

export default function PricingPlans({ tiers, proIncludes, freeIncludes, downloadHref }: Props) {
  const [plan, setPlan] = useState<Plan>("pro");
  // False in the server HTML and the first client render, so both panels stay visible
  // without JavaScript; only after hydration is the inactive panel hidden.
  const [mounted, setMounted] = useState(false);

  useEffect(() => {
    setMounted(true);
    const url = new URL(window.location.href);
    const wanted = url.searchParams.get("plan") ?? url.hash.replace("#", "");
    if (wanted === "free" || wanted === "pro") setPlan(wanted);
  }, []);

  function choose(value: string) {
    if (value !== "free" && value !== "pro") return; // ignore deselect
    setPlan(value);
    const url = new URL(window.location.href);
    url.searchParams.set("plan", value);
    url.hash = "";
    window.history.replaceState(null, "", url);
  }

  return (
    <div>
      <ToggleGroup
        type="single"
        value={plan}
        onValueChange={choose}
        aria-label="Show plan"
        spacing={1}
        className="rounded-md bg-muted p-1 max-sm:grid max-sm:w-full max-sm:grid-cols-2"
      >
        <ToggleGroupItem value="free" aria-controls="plan-free" className={toggleItem}>
          Free app
        </ToggleGroupItem>
        <ToggleGroupItem value="pro" aria-controls="plan-pro" className={toggleItem}>
          Pro for AI assistants
        </ToggleGroupItem>
      </ToggleGroup>

      {/* Both panels are in the HTML, and visible until hydration, so search engines and readers without JavaScript see every plan. */}
      <section id="plan-free" aria-labelledby="plan-free-title" hidden={mounted && plan !== "free"} className="mt-10 max-w-3xl">
        <div className="rounded-md border p-5 sm:p-8">
          <h2 id="plan-free-title" className="text-xl font-semibold">
            BitEverything, the search app
          </h2>
          <p className="mt-2 flex flex-col items-start gap-1 sm:flex-row sm:items-baseline sm:gap-2">
            <span className="text-4xl font-semibold tracking-tight">$0</span>
            <span className="text-muted-foreground">free under the MIT license, no account</span>
          </p>
          <ul className="mt-6 grid list-disc gap-x-8 gap-y-1.5 pl-5 sm:grid-cols-2">
            {freeIncludes.map((f) => (
              <li key={f}>{f}</li>
            ))}
          </ul>
          <a href={downloadHref} className="btn-primary mt-7">
            Download for Windows
          </a>
        </div>
      </section>

      <section id="plan-pro" aria-labelledby="plan-pro-title" hidden={mounted && plan !== "pro"} className="mt-10">
        <h2 id="plan-pro-title" className="text-xl font-semibold">
          BitEverything Pro: three tiers, the same program
        </h2>
        <p className="mt-2 max-w-[40rem] text-muted-foreground">
          The tiers differ only in how many people and devices may use the license. Each is a one-time payment in US dollars.
        </p>

        {/* Phones: each tier is its own block, price beside the name, counts in one aligned row. */}
        <ul className="mt-6 space-y-3 sm:hidden">
          {tiers.map((t) => (
            <li key={t.id} className="rounded-md border p-5">
              <div className="flex items-baseline justify-between gap-4">
                <h3 className="text-lg font-semibold">{t.name}</h3>
                <p className="text-2xl font-semibold tracking-tight tabular-nums">${t.price}</p>
              </div>
              <p className="mt-1 text-muted-foreground">{t.blurb}</p>
              <dl className="mt-4 grid grid-cols-2 gap-4 border-t pt-3">
                <div>
                  <dt className="text-sm text-muted-foreground">Users</dt>
                  <dd className="font-semibold tabular-nums">{t.users}</dd>
                </div>
                <div>
                  <dt className="text-sm text-muted-foreground">Devices</dt>
                  <dd className="font-semibold tabular-nums">{t.devices}</dd>
                </div>
              </dl>
              <BuyAction tier={t} className="mt-4" />
            </li>
          ))}
        </ul>

        <table className="mt-6 w-full max-w-4xl border-collapse text-left max-sm:hidden">
          <caption className="sr-only">BitEverything Pro tiers compared</caption>
          <thead>
            <tr className="border-b-2 border-foreground/80">
              <th scope="col" className="py-2.5 pr-4 font-semibold">Tier</th>
              <th scope="col" className="py-2.5 pr-4 text-right font-semibold">Users</th>
              <th scope="col" className="py-2.5 pr-4 text-right font-semibold">Devices</th>
              <th scope="col" className="py-2.5 pr-4 text-right font-semibold">Price</th>
              <th scope="col" className="py-2.5 font-semibold">
                <span className="sr-only">Buy</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {tiers.map((t) => (
              <tr key={t.id} className="border-b">
                <th scope="row" className="py-4 pr-4 align-top font-normal">
                  <span className="block font-semibold">{t.name}</span>
                  <span className="block text-sm text-muted-foreground">{t.blurb}</span>
                </th>
                <td className="py-4 pr-4 text-right align-top tabular-nums">{t.users}</td>
                <td className="py-4 pr-4 text-right align-top tabular-nums">{t.devices}</td>
                <td className="py-4 pr-4 text-right align-top text-lg font-semibold tabular-nums">${t.price}</td>
                <td className="py-3 text-right align-top">
                  <BuyAction tier={t} />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        <p className="mt-3 text-sm text-muted-foreground">
          Checkout by Polar, the merchant of record, which handles payment and tax.
          {tiers.some((t) => !t.ready) && " Buying opens as soon as checkout is set up."}
        </p>

        <h3 className="mt-10 text-lg font-semibold">Every tier includes</h3>
        <ul className="mt-3 max-w-[40rem] list-disc space-y-1.5 pl-5">
          {proIncludes.map((f) => (
            <li key={f}>{f}</li>
          ))}
        </ul>
        <p className="mt-5 max-w-[40rem] text-muted-foreground">
          Pro is a separate program. The free app stays free, with no license, and Pro uses its live index when it runs.
        </p>
      </section>
    </div>
  );
}
