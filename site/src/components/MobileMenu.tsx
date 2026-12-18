import { useEffect, useId, useRef, useState } from "react";

interface Props {
  items: { href: string; label: string }[];
  current: string;
}

const isActive = (current: string, href: string) => current === href || (href !== "/" && current.startsWith(href));

export default function MobileMenu({ items, current }: Props) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLElement>(null);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setOpen(false);
        button.current?.focus();
      }
    };
    const onClick = (e: MouseEvent) => {
      const target = e.target as Node;
      if (!panel.current?.contains(target) && !button.current?.contains(target)) setOpen(false);
    };
    document.addEventListener("keydown", onKey);
    document.addEventListener("click", onClick);
    return () => {
      document.removeEventListener("keydown", onKey);
      document.removeEventListener("click", onClick);
    };
  }, [open]);

  return (
    <div className="lg:hidden">
      <button
        ref={button}
        type="button"
        aria-expanded={open}
        aria-controls={id}
        onClick={() => setOpen((v) => !v)}
        className="inline-flex min-h-11 items-center gap-2 rounded-md border border-input px-3 text-[0.9375rem] font-medium text-foreground transition-colors hover:bg-accent"
      >
        <svg className="size-4" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.75" aria-hidden="true">
          {open ? <path d="M3.5 3.5l9 9M12.5 3.5l-9 9" /> : <path d="M2 4h12M2 8h12M2 12h12" />}
        </svg>
        {open ? "Close" : "Menu"}
      </button>
      <nav
        ref={panel}
        id={id}
        aria-label="Main"
        hidden={!open}
        className="absolute inset-x-0 top-full border-b bg-background"
      >
        <ul className="mx-auto flex max-w-6xl flex-col px-4 py-2 sm:px-6">
          {[...items, { href: "/download/", label: "Download" }].map((item, i) => {
            const active = i < items.length && isActive(current, item.href);
            return (
              <li key={item.href + i} className="border-b last:border-b-0">
                <a
                  href={item.href}
                  aria-current={active ? "page" : undefined}
                  className={
                    "flex min-h-12 items-center text-base " +
                    (active ? "font-semibold underline decoration-2 underline-offset-[6px]" : "text-foreground hover:underline")
                  }
                  onClick={() => setOpen(false)}
                >
                  {item.label}
                </a>
              </li>
            );
          })}
        </ul>
      </nav>
    </div>
  );
}
