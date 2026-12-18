/** Loading indicator: a quarter arc that turns while a request runs. Still under reduced motion. */
export default function Spinner({ className = "text-brand" }: { className?: string }) {
  return (
    <svg className={"size-5 shrink-0 motion-safe:animate-spin " + className} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <circle cx="10" cy="10" r="8" stroke="currentColor" strokeOpacity="0.25" strokeWidth="2.5" />
      <path d="M10 2a8 8 0 0 1 8 8" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round" />
    </svg>
  );
}
