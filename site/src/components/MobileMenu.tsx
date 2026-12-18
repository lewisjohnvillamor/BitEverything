import { useEffect, useId, useRef, useState } from "react";

interface Props {
  items: { href: string; label: string }[];
  current: string;
  /** Source link: the header hides its GitHub icon on phones, so the menu offers it instead. */
  sourceHref: string;
}

const isActive = (current: string, href: string) => current === href || (href !== "/" && current.startsWith(href));

export default function MobileMenu({ items, current, sourceHref }: Props) {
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
        className="inline-flex min-h-11 min-w-11 items-center gap-2 rounded-md px-2.5 text-[0.9375rem] font-medium text-foreground transition-colors hover:bg-accent active:bg-accent"
      >
        <svg className="size-4" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.75" aria-hidden="true">
          {open ? <path d="M3.5 3.5l9 9M12.5 3.5l-9 9" /> : <path d="M2 4h12M2 8h12M2 12h12" />}
        </svg>
        {open ? "Close" : "Menu"}
      </button>
      {open && (
        // Dims the page under the open menu so the panel has a clear edge; a tap on it closes the menu.
        <div aria-hidden="true" className="fixed inset-0 -z-10 bg-background/80" onClick={() => setOpen(false)} />
      )}
      <nav
        ref={panel}
        id={id}
        aria-label="Main"
        hidden={!open}
        className="absolute inset-x-0 top-full border-b bg-background shadow-[0_16px_24px_-16px_rgb(0_0_0/0.3)]"
      >
        <ul className="mx-auto flex max-w-6xl flex-col px-4 pt-2 sm:px-6 sm:pb-2">
          {[...items.filter((item) => item.href !== "/download/"), { href: sourceHref, label: "Source on GitHub" }].map((item, i) => {
            const active = isActive(current, item.href);
            return (
              <li key={item.href + i} className="border-b sm:last:border-b-0">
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
        {/* From 640px the header shows its own Download button, so the menu leaves it out. */}
        <div className="mx-auto max-w-6xl px-4 pt-4 pb-5 sm:hidden">
          <a
            href="/download/"
            aria-current={isActive(current, "/download/") ? "page" : undefined}
            className="btn-primary w-full"
            onClick={() => setOpen(false)}
          >
            Download for Windows
          </a>
        </div>
      </nav>
    </div>
  );
}
