import { useEffect, useState } from "react";
import { Check, Download, ShoppingCart } from "lucide-react";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Card, CardContent, CardDescription, CardFooter, CardHeader, CardTitle } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

export interface PlanTier {
  id: string;
  name: string;
  price: number;
  users: number;
  devices: number;
  blurb: string;
  checkoutUrl: string;
  ready: boolean;
  highlighted?: boolean;
}

interface Props {
  tiers: PlanTier[];
  proIncludes: string[];
  freeIncludes: string[];
  downloadHref: string;
}

type Plan = "free" | "pro";

function Feature({ children }: { children: React.ReactNode }) {
  return (
    <li className="flex gap-2.5">
      <Check className="mt-0.5 size-4 shrink-0 text-brand" aria-hidden="true" />
      <span>{children}</span>
    </li>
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
      <div className="flex justify-center">
        <ToggleGroup
          type="single"
          value={plan}
          onValueChange={choose}
          variant="outline"
          aria-label="Show plan"
          className="rounded-full bg-muted p-1 shadow-none"
        >
          <ToggleGroupItem
            value="free"
            aria-controls="plan-free"
            className="h-10 rounded-full border-0 px-6 text-sm font-semibold text-foreground hover:bg-background/70 hover:text-foreground data-[state=on]:bg-primary data-[state=on]:text-primary-foreground data-[state=on]:shadow-sm data-[state=on]:hover:bg-primary data-[state=on]:hover:text-primary-foreground"
          >
            Free
          </ToggleGroupItem>
          <ToggleGroupItem
            value="pro"
            aria-controls="plan-pro"
            className="h-10 rounded-full border-0 px-6 text-sm font-semibold text-foreground hover:bg-background/70 hover:text-foreground data-[state=on]:bg-primary data-[state=on]:text-primary-foreground data-[state=on]:shadow-sm data-[state=on]:hover:bg-primary data-[state=on]:hover:text-primary-foreground"
          >
            Pro for AI assistants
          </ToggleGroupItem>
        </ToggleGroup>
      </div>

      {/* Both panels are in the HTML, and visible until hydration, so search engines and readers without JavaScript see every plan. */}
      <section id="plan-free" aria-labelledby="plan-free-title" hidden={mounted && plan !== "free"} className="mx-auto mt-10 max-w-xl">
        <h2 id="plan-free-title" className="sr-only">
          Free plan
        </h2>
        <Card className="shadow-none">
          <CardHeader>
            <CardTitle className="text-xl">BitEverything</CardTitle>
            <CardDescription>The complete search app, free forever under the MIT license.</CardDescription>
            <p className="mt-3 flex items-baseline gap-1.5">
              <span className="text-4xl font-semibold tracking-tight">$0</span>
              <span className="text-sm text-muted-foreground">no account</span>
            </p>
          </CardHeader>
          <CardContent>
            <ul className="space-y-2.5 text-sm">
              {freeIncludes.map((f) => (
                <Feature key={f}>{f}</Feature>
              ))}
            </ul>
          </CardContent>
          <CardFooter>
            <Button asChild size="lg" className="w-full">
              <a href={downloadHref}>
                <Download aria-hidden="true" /> Download free
              </a>
            </Button>
          </CardFooter>
        </Card>
      </section>

      <section id="plan-pro" aria-labelledby="plan-pro-title" hidden={mounted && plan !== "pro"} className="mt-10">
        <h2 id="plan-pro-title" className="sr-only">
          BitEverything Pro plans
        </h2>
        <ul className="grid gap-6 md:grid-cols-3">
          {tiers.map((t) => (
            <li key={t.id}>
              <Card
                className={cn(
                  "relative h-full shadow-none",
                  t.highlighted && "border-primary shadow-lg shadow-primary/10 ring-1 ring-primary",
                )}
              >
                {t.highlighted && (
                  <Badge className="absolute -top-3 left-1/2 -translate-x-1/2 rounded-full">Most devices per user</Badge>
                )}
                <CardHeader>
                  <CardTitle className="text-xl">
                    <h3>{t.name}</h3>
                  </CardTitle>
                  <CardDescription>{t.blurb}</CardDescription>
                  <p className="mt-3 flex items-baseline gap-1.5">
                    <span className="text-4xl font-semibold tracking-tight">${t.price}</span>
                    <span className="text-sm text-muted-foreground">USD, one-time</span>
                  </p>
                  <p className="text-sm font-medium">
                    {t.users} {t.users === 1 ? "user" : "users"} · {t.devices} devices
                  </p>
                </CardHeader>
                <CardContent className="flex-1">
                  <ul className="space-y-2.5 text-sm">
                    {proIncludes.map((f) => (
                      <Feature key={f}>{f}</Feature>
                    ))}
                  </ul>
                </CardContent>
                <CardFooter className="flex-col gap-2">
                  {t.ready ? (
                    <Button asChild size="lg" className="w-full" variant={t.highlighted ? "default" : "outline"}>
                      <a href={t.checkoutUrl} rel="noopener">
                        <ShoppingCart aria-hidden="true" /> Buy {t.name}
                      </a>
                    </Button>
                  ) : (
                    <Button size="lg" className="w-full" variant="outline" disabled aria-label={`Buy ${t.name}: coming soon`}>
                      Coming soon
                    </Button>
                  )}
                  <p className="text-xs text-muted-foreground">Secure checkout by Polar, merchant of record.</p>
                </CardFooter>
              </Card>
            </li>
          ))}
        </ul>
        <p className="mt-6 text-center text-sm text-muted-foreground">
          Pro is a separate program. The free app stays free, with no license, and Pro uses its live index when it runs.
        </p>
      </section>
    </div>
  );
}
