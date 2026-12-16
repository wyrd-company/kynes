import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Link, Outlet, useNavigate } from "@tanstack/react-router";
import { KeyRoundIcon, LogOutIcon } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { describeError, signOutRequest } from "@/lib/api";
import { useMe } from "@/lib/queries";

const NAV = [
  { to: "/tokens", label: "Tokens", exact: true },
  { to: "/tokens/new", label: "New token", exact: true },
  { to: "/key", label: "Key", exact: true },
  { to: "/settings", label: "Settings", exact: true },
] as const;

/** The frame of every view for a signed-in operator: where they are, who they are, and the way out. */
export function AppLayout() {
  const me = useMe();
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  const signOut = useMutation({
    mutationFn: signOutRequest,
    onSuccess: async () => {
      queryClient.clear();
      await navigate({ to: "/sign-in" });
    },
    onError: (error) => toast.error(`Signing out failed. ${describeError(error)}`, { duration: Infinity }),
  });

  return (
    <div className="min-h-dvh">
      <a
        href="#main"
        className="bg-primary text-primary-foreground sr-only rounded-md px-3 py-2 focus:not-sr-only focus:absolute focus:top-2 focus:left-2 focus:z-50"
      >
        Skip to content
      </a>
      <header className="bg-card border-b">
        <div className="mx-auto flex max-w-6xl flex-wrap items-center gap-x-6 gap-y-2 px-4 py-3 sm:px-6">
          <Link to="/tokens" className="flex items-center gap-2 text-lg font-semibold tracking-tight">
            <KeyRoundIcon aria-hidden className="text-primary size-5" />
            Kynes
          </Link>
          <nav aria-label="Main" className="order-last w-full sm:order-none sm:w-auto">
            <ul className="-mx-2 flex flex-wrap gap-1">
              {NAV.map((item) => (
                <li key={item.to}>
                  <Link
                    to={item.to}
                    activeOptions={{ exact: item.exact }}
                    className="text-muted-foreground hover:bg-accent hover:text-accent-foreground aria-[current=page]:text-foreground aria-[current=page]:bg-accent inline-flex h-9 items-center rounded-md px-3 text-sm font-medium aria-[current=page]:font-semibold aria-[current=page]:underline aria-[current=page]:decoration-2 aria-[current=page]:underline-offset-[6px]"
                  >
                    {item.label}
                  </Link>
                </li>
              ))}
            </ul>
          </nav>
          <div className="ml-auto flex items-center gap-3">
            {me.data && (
              <span className="text-muted-foreground text-sm">
                Signed in as <span className="text-foreground font-medium">{me.data.operator}</span>
              </span>
            )}
            <Button variant="ghost" size="sm" onClick={() => signOut.mutate()} disabled={signOut.isPending}>
              <LogOutIcon aria-hidden />
              Sign out
            </Button>
          </div>
        </div>
      </header>
      <main id="main" className="mx-auto max-w-6xl px-4 py-8 sm:px-6">
        <Outlet />
      </main>
    </div>
  );
}
