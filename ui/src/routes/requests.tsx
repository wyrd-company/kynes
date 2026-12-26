import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { PlusIcon, RotateCwIcon } from "lucide-react";
import { useId } from "react";
import { PageHeading } from "@/components/page";
import { RequestClient } from "@/components/request-client";
import { decisionWord, RequestStatusBadge } from "@/components/request-status";
import { WHOEVER_SIGNS } from "@/components/template-contents";
import { DirectiveList, GrantList } from "@/components/token-contents";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { VisibleText } from "@/components/visible-text";
import { describeError, type RequestEntry } from "@/lib/api";
import { requestsQuery, useMe } from "@/lib/queries";
import { subjectKindLabel } from "@/lib/terms";
import { formatDateTime, formatDuration } from "@/lib/time";

/** Token requests submitted by agents: by default those that wait for this operator, or with the ones they decided. */
export function RequestsView({ all, setAll }: { all: boolean; setAll: (all: boolean) => void }) {
  const switchId = useId();
  const requests = useQuery(requestsQuery(all ? "all" : "pending"));
  const me = useMe();

  return (
    <>
      <PageHeading title="Requests">
        <Button asChild variant="outline">
          <Link to="/tokens/new">
            <PlusIcon aria-hidden />
            New token
          </Link>
        </Button>
      </PageHeading>
      <div className="mb-4 flex items-center gap-3">
        <Switch id={switchId} checked={all} onCheckedChange={setAll} />
        <Label htmlFor={switchId} className="text-base font-normal">
          Show decided requests
        </Label>
      </div>
      {requests.isPending ? (
        <ListSkeleton />
      ) : requests.isError ? (
        <Alert variant="destructive">
          <AlertTitle>The requests could not be loaded</AlertTitle>
          <AlertDescription>
            <p>{describeError(requests.error)}</p>
            <Button variant="outline" size="sm" className="mt-2" onClick={() => requests.refetch()}>
              <RotateCwIcon aria-hidden />
              Try again
            </Button>
          </AlertDescription>
        </Alert>
      ) : requests.data.length === 0 ? (
        <EmptyList all={all} />
      ) : (
        <ul
          aria-label={all ? "All requests" : "Requests waiting for you"}
          className="bg-card divide-y rounded-lg border"
        >
          {requests.data.map((entry) => (
            <RequestItem key={entry.id} entry={entry} operator={me.data?.operator ?? ""} />
          ))}
        </ul>
      )}
    </>
  );
}

function EmptyList({ all }: { all: boolean }) {
  return (
    <div className="bg-card rounded-lg border px-6 py-10 text-center">
      <h2 className="text-lg font-semibold">{all ? "No requests" : "No pending requests"}</h2>
      <p className="text-muted-foreground mx-auto mt-1 mb-4 max-w-prose">
        {all
          ? "Requests agents submit appear here for you to review."
          : "Every request has been decided, or no agent has submitted one yet."}
      </p>
      <Button asChild variant="outline">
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
    <div role="status" aria-busy="true" aria-label="Loading requests" className="bg-card divide-y rounded-lg border">
      {[0, 1, 2].map((row) => (
        <div key={row} className="grid gap-3 p-4 md:grid-cols-[minmax(0,14rem)_minmax(0,1fr)_12rem_auto]">
          <div className="bg-muted h-5 w-40 animate-pulse rounded" />
          <div className="bg-muted h-5 w-64 max-w-full animate-pulse rounded" />
          <div className="bg-muted h-5 w-32 animate-pulse rounded" />
          <div className="bg-muted h-8 w-24 animate-pulse rounded" />
        </div>
      ))}
    </div>
  );
}

function RequestItem({ entry, operator }: { entry: RequestEntry; operator: string }) {
  const headingId = useId();
  const shown = entry.approved ?? entry.requested;
  const proposal = entry.kind === "template" ? entry.requested : null;
  const who = entry.kind === "token" ? (entry.approved ?? entry.requested).subject : entry.requested["requested-by"];
  const limits = entry.kind === "voucher" ? (entry.approved ?? entry.requested).limits : null;
  return (
    <li
      aria-labelledby={headingId}
      className="grid gap-x-6 gap-y-3 p-4 md:grid-cols-[minmax(0,14rem)_minmax(0,1fr)_12rem_auto]"
    >
      <div className="min-w-0">
        <h2 id={headingId} className="font-semibold break-words">
          <VisibleText text={shown.label} />
        </h2>
        {proposal && (
          <p className="mt-0.5 text-sm wrap-anywhere">
            {"revises" in proposal ? "Revision of " : "New template "}
            <code>{"revises" in proposal ? proposal["source-name"] : proposal.name}</code>
          </p>
        )}
        <p className="text-muted-foreground mt-0.5 text-sm break-words">
          {entry.kind === "voucher" ? "Voucher · Requested by " : ""}
          {subjectKindLabel(who.kind)}:{" "}
          <VisibleText text={who.id} className="inline-block max-w-full font-mono wrap-anywhere" />
        </p>
        <p className="text-muted-foreground mt-0.5 text-sm">
          <RequestClient client={entry.client} />
        </p>
      </div>
      <div className="flex min-w-0 flex-col gap-2 break-words">
        <GrantList
          operator={entry.kind === "template" ? WHOEVER_SIGNS : (entry["decided-by"] ?? operator)}
          choice={shown["operator-choice"] ?? null}
          grants={shown.grants ?? []}
        />
        <DirectiveList directives={shown.directives ?? []} />
        {entry.kind === "voucher" && (
          <p className="text-sm">
            {limits?.["max-tokens"] != null && `At most ${limits["max-tokens"]} tokens. `}
            {limits?.["valid-for-seconds"] != null && `Usable for ${formatDuration(limits["valid-for-seconds"])}. `}
            {limits?.["expires-at"] &&
              !limits["valid-for-seconds"] &&
              `Usable until ${formatDateTime(limits["expires-at"])}. `}
            {!limits?.["max-tokens"] && !limits?.["valid-for-seconds"] && !limits?.["expires-at"] && "Needs a limit."}
          </p>
        )}
      </div>
      <div className="text-sm">
        <RequestStatusBadge status={entry.status} className="mb-1" />
        <p className="text-muted-foreground">Submitted {formatDateTime(entry["created-at"])}</p>
        {entry["decided-at"] && (
          <p className="text-muted-foreground">
            {entry["presented-voucher-id"] && entry.status === "denied"
              ? "Denied when voucher was cancelled"
              : entry["presented-voucher-id"] && entry.status === "approved"
                ? "Approved by voucher"
                : decisionWord(entry.status)}{" "}
            {formatDateTime(entry["decided-at"])}
          </p>
        )}
      </div>
      <div className="flex flex-wrap items-start gap-2 md:justify-end">
        <Button
          asChild
          variant={entry.status === "pending" || entry.status === "issuing" ? "default" : "outline"}
          size="sm"
        >
          <Link to="/requests/$id" params={{ id: entry.id }}>
            {entry.status === "pending" ? "Review" : entry.status === "issuing" ? "Finish" : "View"}
          </Link>
        </Button>
      </div>
    </li>
  );
}
