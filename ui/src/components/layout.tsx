import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, Outlet, useNavigate } from "@tanstack/react-router";
import { ExternalLinkIcon, LogOutIcon } from "lucide-react";
import { toast } from "sonner";
import { KynesMark, REPORT_ISSUE_URL } from "@/components/kynes-mark";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { describeError, signOutRequest } from "@/lib/api";
import { requestsQuery, useMe } from "@/lib/queries";

const NAV = [
  { to: "/tokens", label: "Tokens", exact: true },
  { to: "/requests", label: "Requests", exact: false },
  { to: "/tokens/new", label: "New token", exact: true },
  { to: "/key", label: "Key", exact: true },
  { to: "/settings", label: "Settings", exact: true },
] as const;

/** The frame of every view for a signed-in operator: where they are, who they are, and the way out. */
export function AppLayout() {
  const me = useMe();
  const waitingRequests = useQuery(requestsQuery("pending"));
  const waitingCount = waitingRequests.data?.length ?? 0;
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  const signOut = useMutation({
    mutationFn: signOutRequest,
    onSuccess: async () => {
      queryClient.clear();
      await navigate({ to: "/sign-in" });
    },
    onError: (error) =>
      toast.error(`Signing out failed. ${describeError(error)}`, {
        duration: Infinity,
      }),
  });

  return (
    <div className="flex min-h-dvh flex-col">
      <a
        href="#main"
        className="bg-primary text-primary-foreground sr-only rounded-md px-3 py-2 focus:not-sr-only focus:m-2 focus:inline-block"
      >
        Skip to content
      </a>
      <header className="bg-card border-b">
        <div className="mx-auto flex max-w-6xl flex-wrap items-center gap-x-6 gap-y-2 px-4 py-3 sm:px-6">
          <Link
            to="/tokens"
            className="flex items-center gap-2 text-lg font-semibold tracking-tight"
          >
            <KynesMark />
            Kynes
          </Link>
          <nav
            aria-label="Main"
            className="order-last w-full sm:order-none sm:w-auto"
          >
            <ul className="-mx-2 flex flex-wrap gap-1">
              {NAV.map((item) => (
                <li key={item.to}>
                  <Link
                    to={item.to}
                    activeOptions={{ exact: item.exact }}
                    className="group text-muted-foreground hover:bg-accent hover:text-accent-foreground aria-[current=page]:text-foreground aria-[current=page]:bg-accent inline-flex h-9 items-center gap-1.5 rounded-md px-3 text-sm font-medium aria-[current=page]:font-semibold"
                  >
                    <span className="group-aria-[current=page]:underline group-aria-[current=page]:decoration-2 group-aria-[current=page]:underline-offset-[6px]">
                      {item.label}
                    </span>
                    {item.to === "/requests" && waitingCount > 0 && (
                      <Badge
                        variant="info"
                        aria-label={`${waitingCount} waiting for you`}
                      >
                        {waitingCount}
                      </Badge>
                    )}
                  </Link>
                </li>
              ))}
            </ul>
          </nav>
          <div className="ml-auto flex items-center gap-3">
            {me.data && (
              <span className="text-muted-foreground text-sm">
                Signed in as{" "}
                <span className="text-foreground font-medium">
                  {me.data.operator}
                </span>
              </span>
            )}
            <Button
              variant="ghost"
              size="sm"
              onClick={() => signOut.mutate()}
              disabled={signOut.isPending}
            >
              <LogOutIcon aria-hidden />
              Sign out
            </Button>
          </div>
        </div>
      </header>
      <main
        id="main"
        className="mx-auto w-full max-w-6xl flex-1 px-4 py-8 sm:px-6"
      >
        <Outlet />
      </main>
      <footer className="border-t">
        <div className="mx-auto flex max-w-6xl items-center justify-end px-4 py-1.5 sm:px-6">
          <a
            href={REPORT_ISSUE_URL}
            target="_blank"
            rel="noopener noreferrer"
            className="text-muted-foreground hover:text-foreground focus-visible:outline-ring inline-flex min-h-11 items-center gap-1.5 rounded-sm px-1 text-sm underline-offset-4 hover:underline focus-visible:outline-2 focus-visible:outline-offset-2"
          >
            Report an issue
            <ExternalLinkIcon aria-hidden className="size-3.5" />
          </a>
        </div>
      </footer>
    </div>
  );
}
