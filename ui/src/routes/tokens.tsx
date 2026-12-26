import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { BanIcon, BookmarkPlusIcon, PlusIcon, RotateCwIcon } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { toast } from "sonner";
import { CopyButton } from "@/components/copy-button";
import { PageHeading } from "@/components/page";
import { SetApart } from "@/components/set-apart";
import { SteadyLabel } from "@/components/steady-label";
import { DirectiveList, GrantList } from "@/components/token-contents";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "@/components/ui/alert-dialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { VisibleText } from "@/components/visible-text";
import { api, describeError, type TokenEntry } from "@/lib/api";
import { tokensQuery, useMe } from "@/lib/queries";
import { subjectKindLabel } from "@/lib/terms";
import { formatDateTime, formatRelative } from "@/lib/time";

/** A clock that ticks each minute, for relative times. */
function useNow(): Date {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const timer = setInterval(() => setNow(new Date()), 60_000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

/** The operator's tokens: the live ones, or every one. */
export function TokensView({ all, setAll }: { all: boolean; setAll: (all: boolean) => void }) {
  const switchId = useId();
  const tokens = useQuery(tokensQuery(all ? "all" : "live"));
  const me = useMe();
  const now = useNow();
  return (
    <>
      <PageHeading title="Tokens">
        <Button asChild>
          <Link to="/tokens/new">
            <PlusIcon aria-hidden />
            New token
          </Link>
        </Button>
      </PageHeading>
      <div className="mb-4 flex items-center gap-3">
        <Switch id={switchId} checked={all} onCheckedChange={setAll} />
        <Label htmlFor={switchId} className="text-base font-normal">
          Show expired and revoked tokens
        </Label>
      </div>
      {tokens.isPending ? (
        <ListSkeleton />
      ) : tokens.isError ? (
        <Alert variant="destructive">
          <AlertTitle>The tokens could not be loaded</AlertTitle>
          <AlertDescription>
            <p>{describeError(tokens.error)}</p>
            <Button variant="outline" size="sm" className="mt-2" onClick={() => tokens.refetch()}>
              <RotateCwIcon aria-hidden />
              Try again
            </Button>
          </AlertDescription>
        </Alert>
      ) : tokens.data.length === 0 ? (
        <EmptyList all={all} />
      ) : (
        <ul aria-label={all ? "All tokens" : "Live tokens"} className="bg-card divide-y rounded-lg border">
          {tokens.data.map((token) => (
            <TokenItem key={token.id} token={token} operator={me.data?.operator ?? ""} now={now} />
          ))}
        </ul>
      )}
    </>
  );
}

function EmptyList({ all }: { all: boolean }) {
  return (
    <div className="bg-card rounded-lg border px-6 py-10 text-center">
      <h2 className="text-lg font-semibold">{all ? "You have not issued a token" : "No live tokens"}</h2>
      <p className="text-muted-foreground mx-auto mt-1 mb-4 max-w-prose">
        {all
          ? "A token grants an agent thread or workflow your authority, and every token you issue is listed here."
          : "Every token you issued has expired or been revoked, or you have not issued one yet."}
      </p>
      <Button asChild>
        <Link to="/tokens/new">
          <PlusIcon aria-hidden />
          New token
        </Link>
      </Button>
    </div>
  );
}

function ListSkeleton() {
  return (
    <div role="status" aria-busy="true" aria-label="Loading tokens" className="bg-card divide-y rounded-lg border">
      {[0, 1, 2].map((row) => (
        <div key={row} className="grid gap-3 p-4 md:grid-cols-[minmax(0,14rem)_minmax(0,1fr)_12rem_auto]">
          <div className="bg-muted h-5 w-40 animate-pulse rounded" />
          <div className="bg-muted h-5 w-64 animate-pulse rounded" />
          <div className="bg-muted h-5 w-32 animate-pulse rounded" />
          <div className="bg-muted h-8 w-44 animate-pulse rounded" />
        </div>
      ))}
    </div>
  );
}

const STATE_BADGE = {
  live: { variant: "success", text: "Live" },
  expired: { variant: "secondary", text: "Expired" },
  revoked: { variant: "destructive", text: "Revoked" },
} as const;

function TokenItem({ token, operator, now }: { token: TokenEntry; operator: string; now: Date }) {
  const headingId = useId();
  const expires = token["expires-at"];
  const badge = STATE_BADGE[token.state];
  return (
    <li
      aria-labelledby={headingId}
      className="grid gap-x-6 wrap-anywhere gap-y-3 p-4 md:grid-cols-[minmax(0,14rem)_minmax(0,1fr)_12rem_auto]"
    >
      <div className="min-w-0">
        <h2 id={headingId} className="font-semibold">
          <VisibleText text={token.label} />
        </h2>
        <p className="text-muted-foreground mt-0.5 text-sm">
          {subjectKindLabel(token.subject.kind)}: <VisibleText text={token.subject.id} className="font-mono" />
        </p>
        {token["voucher-id"] && (
          <Link
            to="/vouchers/$id"
            params={{ id: token["voucher-id"] }}
            className="text-primary inline-block py-1 text-sm underline underline-offset-4"
          >
            From voucher
          </Link>
        )}
      </div>
      <div className="flex min-w-0 flex-col gap-2">
        <GrantList operator={operator} choice={token["operator-choice"]} grants={token.grants} />
        <DirectiveList directives={token.directives} />
      </div>
      <div className="text-sm">
        <Badge variant={badge.variant} className="mb-1">
          {badge.text}
        </Badge>
        {token.state === "revoked" && token["revoked-at"] ? (
          <p>Revoked {formatDateTime(token["revoked-at"])}</p>
        ) : expires ? (
          <p>
            {token.state === "expired" ? "Expired" : "Expires"} {formatRelative(expires, now)}
            <span className="text-muted-foreground block">{formatDateTime(expires)}</span>
          </p>
        ) : (
          <p>Never expires</p>
        )}
      </div>
      <div className="flex flex-wrap items-start gap-y-2 md:flex-nowrap">
        {/* In a row of columns they are one under the other, so that the grants keep their room. */}
        <div className="flex flex-wrap gap-2 md:flex-col">
          <CopyButton value={token.token} label="token" />
          <Button asChild variant="outline" size="sm">
            <Link to="/templates/new" search={{ token: token.id }}>
              <BookmarkPlusIcon aria-hidden />
              Save as template
            </Link>
          </Button>
        </div>
        {token.state === "live" && (
          <SetApart>
            <RevokeButton token={token} />
          </SetApart>
        )}
      </div>
    </li>
  );
}

function RevokeButton({ token }: { token: TokenEntry }) {
  const queryClient = useQueryClient();
  const revoke = useMutation({
    mutationFn: () => api.revoke(token.id),
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: ["tokens"] });
      toast.success(
        <span>
          Revoked <VisibleText text={token.label} />. It and every token delegated from it now fail verification.
        </span>,
      );
    },
    onError: (error) => toast.error(`The token was not revoked. ${describeError(error)}`, { duration: Infinity }),
  });
  return (
    <AlertDialog>
      <AlertDialogTrigger asChild>
        <Button variant="outline" size="sm" className="text-destructive" disabled={revoke.isPending}>
          <SteadyLabel
            icon={<BanIcon aria-hidden />}
            labels={["Revoke", "Revoking…"]}
            shown={revoke.isPending ? "Revoking…" : "Revoke"}
          />
        </Button>
      </AlertDialogTrigger>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>
            Revoke <VisibleText text={token.label} />?
          </AlertDialogTitle>
          <AlertDialogDescription>
            Revoking cannot be undone. This token and every token delegated from it will fail verification, so the
            agents holding them lose the authority it grants.
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>Cancel</AlertDialogCancel>
          <AlertDialogAction onClick={() => revoke.mutate()}>Revoke token</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
