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
  "h-11 rounded-[5px] border-0 px-5 text-[0.9375rem] font-medium text-muted-foreground hover:bg-accent hover:text-foreground " +
  "data-[state=on]:bg-background data-[state=on]:font-semibold data-[state=on]:text-foreground data-[state=on]:shadow-[0_0_0_1px_var(--input)] " +
  "data-[state=on]:hover:bg-background focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-offset-2 focus-visible:outline-ring focus-visible:ring-0";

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
        className="rounded-md bg-muted p-1"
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
        <div className="rounded-md border p-6 sm:p-8">
          <h2 id="plan-free-title" className="text-xl font-semibold">
            BitEverything, the search app
          </h2>
          <p className="mt-2 flex items-baseline gap-2">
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

        <table className="mt-6 w-full max-w-4xl border-collapse text-left">
          <caption className="sr-only">BitEverything Pro tiers compared</caption>
          <thead className="max-sm:sr-only">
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
              <tr key={t.id} className="border-b max-sm:grid max-sm:grid-cols-3 max-sm:gap-x-3 max-sm:gap-y-1 max-sm:py-4">
                <th scope="row" className="py-4 pr-4 align-top font-normal max-sm:col-span-3 max-sm:py-0">
                  <span className="block font-semibold">{t.name}</span>
                  <span className="block text-sm text-muted-foreground">{t.blurb}</span>
                </th>
                <td className="py-4 pr-4 text-right align-top tabular-nums max-sm:py-0 max-sm:text-left">
                  <span className="text-sm text-muted-foreground sm:hidden">Users </span>
                  {t.users}
                </td>
                <td className="py-4 pr-4 text-right align-top tabular-nums max-sm:py-0 max-sm:text-left">
                  <span className="text-sm text-muted-foreground sm:hidden">Devices </span>
                  {t.devices}
                </td>
                <td className="py-4 pr-4 text-right align-top font-semibold tabular-nums max-sm:py-0 max-sm:text-left">
                  ${t.price}
                </td>
                <td className="py-3 text-right align-top max-sm:col-span-3 max-sm:pt-2 max-sm:text-left">
                  {t.ready ? (
                    <a href={t.checkoutUrl} rel="noopener" className="btn-primary">
                      Buy {t.name}
                    </a>
                  ) : (
                    // TODO: enable once the Polar checkout link for this tier is set (src/config.ts, POLAR_CHECKOUT).
                    <button type="button" disabled className="btn-disabled" aria-label={`Buy ${t.name}: coming soon`}>
                      Coming soon
                    </button>
                  )}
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
