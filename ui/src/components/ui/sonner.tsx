import type { CSSProperties } from "react";
import { Toaster as Sonner, type ToasterProps } from "sonner";

// One toast at a time, themed by the system's colour scheme like the rest of the interface.
const Toaster = (props: ToasterProps) => (
  <Sonner
    theme="system"
    visibleToasts={1}
    className="toaster group"
    style={
      {
        "--normal-bg": "var(--popover)",
        "--normal-text": "var(--popover-foreground)",
        "--normal-border": "var(--border)",
      } as CSSProperties
    }
    {...props}
  />
);

export { Toaster };
