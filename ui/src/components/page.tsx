import { type ReactNode, useEffect, useRef } from "react";

let firstPage = true;

/**
 * A view's heading. It names the page in the title, and after a navigation it takes the focus so a screen reader announces the new view.
 */
export function PageHeading({ title, label, children }: { title: string; label?: ReactNode; children?: ReactNode }) {
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    document.title = `${title} · Kynes`;
    if (firstPage) firstPage = false;
    else heading.current?.focus();
  }, [title]);
  return (
    <div className="mb-6 flex flex-wrap items-end justify-between gap-4">
      <h1
        ref={heading}
        tabIndex={-1}
        className="min-w-0 text-2xl font-semibold tracking-tight wrap-anywhere outline-none"
      >
        {label ?? title}
      </h1>
      {children}
    </div>
  );
}

export function Section({
  title,
  description,
  children,
}: {
  title?: string;
  description?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section className="bg-card text-card-foreground rounded-lg border p-6">
      {title && <h2 className={description ? "mb-1 text-lg font-semibold" : "mb-4 text-lg font-semibold"}>{title}</h2>}
      {description && <div className="text-muted-foreground mb-4 max-w-prose">{description}</div>}
      {children}
    </section>
  );
}
