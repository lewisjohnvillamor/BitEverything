import { useEffect, useId, useRef, useState } from "react";
import { Menu, X } from "lucide-react";

interface Props {
  items: { href: string; label: string }[];
  current: string;
}

export default function MobileMenu({ items, current }: Props) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const button = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setOpen(false);
        button.current?.focus();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [open]);

  return (
    <div className="md:hidden">
      <button
        ref={button}
        type="button"
        aria-expanded={open}
        aria-controls={id}
        aria-label={open ? "Close menu" : "Open menu"}
        onClick={() => setOpen((v) => !v)}
        className="inline-flex size-9 items-center justify-center rounded-md text-foreground hover:bg-accent"
      >
        {open ? <X className="size-5" aria-hidden /> : <Menu className="size-5" aria-hidden />}
      </button>
      <nav
        id={id}
        aria-label="Mobile"
        hidden={!open}
        className="absolute inset-x-0 top-16 border-b bg-background px-4 pt-2 pb-4 shadow-lg"
      >
        <ul className="flex flex-col">
          {[...items, { href: "/download/", label: "Download free" }].map((item, i) => (
            <li key={item.href + i}>
              <a
                href={item.href}
                aria-current={current === item.href ? "page" : undefined}
                className="block rounded-md px-3 py-3 text-base font-medium text-foreground hover:bg-accent aria-[current=page]:text-brand"
                onClick={() => setOpen(false)}
              >
                {item.label}
              </a>
            </li>
          ))}
        </ul>
      </nav>
    </div>
  );
}
