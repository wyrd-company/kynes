import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { ArrowLeftIcon, BanIcon, CircleAlertIcon, RotateCwIcon } from "lucide-react";
import { useMemo, useState } from "react";
import { toast } from "sonner";
import { CopyButton } from "@/components/copy-button";
import { PageHeading, Section } from "@/components/page";
import { RequestClient } from "@/components/request-client";
import { PreviewSummary, Signed, TokenEditor } from "@/components/token-editor";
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
import { VisibleText } from "@/components/visible-text";
import { ApiError, api, describeError, type RequestEntry, type TokenEntry } from "@/lib/api";
import { requestQuery, tokenQuery, tokensQuery, useMe } from "@/lib/queries";
import { formatDateTime } from "@/lib/time";
import { formFromRequest } from "@/lib/token-form";

const STATUS_BADGE = {
  pending: { variant: "info", text: "Pending" },
  approved: { variant: "success", text: "Approved" },
  denied: { variant: "destructive", text: "Denied" },
} as const;

/** Review, edit, preview and sign, or deny one agent-submitted token request. */
export function RequestDetailView({ id }: { id: string }) {
  const me = useMe();
  const queryClient = useQueryClient();
  const query = useQuery(requestQuery(id));
  const [signed, setSigned] = useState<TokenEntry | null>(null);
  const [conflictMessage, setConflictMessage] = useState<string | null>(null);
  const [justDenied, setJustDenied] = useState(false);

  const deny = useMutation({
    mutationFn: () => api.denyRequest(id),
    onSuccess: async (updated) => {
      setJustDenied(true);
      queryClient.setQueryData(requestQuery(id).queryKey, updated);
      await queryClient.invalidateQueries({ queryKey: ["requests"] });
    },
    onError: async (error) => {
      if (error instanceof ApiError && error.code === "request-already-decided") {
        setConflictMessage(error.message);
        await queryClient.invalidateQueries({ queryKey: ["requests"] });
        await query.refetch();
        return;
      }
      toast.error(`The token request was not denied. ${describeError(error)}`, { duration: Infinity });
    },
  });

  const initialForm = useMemo(() => (query.data ? formFromRequest(query.data.requested) : null), [query.data]);

  if (signed) {
    return (
      <Signed
        entry={signed}
        operator={me.data?.operator ?? ""}
        secondaryAction={
          <Button asChild variant="ghost" size="sm">
            <Link to="/requests">Back to requests</Link>
          </Button>
        }
      />
    );
  }

  return (
    <>
      <p className="mb-4">
        <Link
          to="/requests"
          className="text-muted-foreground hover:text-foreground focus-visible:outline-ring inline-flex min-h-11 items-center gap-1.5 rounded-sm text-sm underline-offset-4 hover:underline focus-visible:outline-2 focus-visible:outline-offset-2"
        >
          <ArrowLeftIcon aria-hidden className="size-4" />
          Back to requests
        </Link>
      </p>

      {query.isPending ? (
        <div
          role="status"
          aria-busy="true"
          aria-label="Loading token request"
          className="bg-card rounded-lg border p-6"
        >
          <div className="bg-muted mb-3 h-6 w-64 animate-pulse rounded" />
          <div className="bg-muted h-4 w-96 animate-pulse rounded" />
        </div>
      ) : query.isError ? (
        conflictMessage && query.error instanceof ApiError && query.error.status === 404 ? (
          <>
            <PageHeading title="Token request" />
            <Alert variant="warning">
              <CircleAlertIcon aria-hidden />
              <AlertTitle>This request was already decided</AlertTitle>
              <AlertDescription>
                <p>{conflictMessage}</p>
              </AlertDescription>
            </Alert>
          </>
        ) : (
          <Alert variant="destructive">
            <CircleAlertIcon aria-hidden />
            <AlertTitle>
              {query.error instanceof ApiError && query.error.status === 404
                ? "Token request not found"
                : "The token request could not be loaded"}
            </AlertTitle>
            <AlertDescription>
              <p>{describeError(query.error)}</p>
              {!(query.error instanceof ApiError && query.error.status === 404) && (
                <Button variant="outline" size="sm" className="mt-2" onClick={() => query.refetch()}>
                  <RotateCwIcon aria-hidden />
                  Try again
                </Button>
              )}
            </AlertDescription>
          </Alert>
        )
      ) : query.data.status === "pending" && initialForm ? (
        <>
          <PageHeading title="Review token request">
            <Badge variant="info">Pending</Badge>
          </PageHeading>
          {conflictMessage && (
            <Alert variant="warning" className="mb-6">
              <CircleAlertIcon aria-hidden />
              <AlertTitle>This request was already decided</AlertTitle>
              <AlertDescription>
                <p>{conflictMessage}</p>
              </AlertDescription>
            </Alert>
          )}
          <TokenEditor
            key={query.data.id}
            initialForm={initialForm}
            intro={
              <>
                <p className="mb-2">
                  <RequestClient client={query.data.client} />
                </p>
                <p>
                  Submitted {formatDateTime(query.data["created-at"])}.{" "}
                  {query.data.client === null &&
                    "It was sent before clients had credentials, so anyone who could reach Kynes may have sent it. "}
                  Review every field below—agent-submitted text is untrusted. You can edit any field before previewing
                  and signing, or deny the request.
                </p>
              </>
            }
            signLabel="Approve and sign token"
            signFn={async (request) => {
              const result = await api.approveRequest(query.data.id, request);
              queryClient.setQueryData(requestQuery(query.data.id).queryKey, result.request);
              return result.token;
            }}
            onSigned={(tokenEntry) => {
              setSigned(tokenEntry);
              void queryClient.invalidateQueries({ queryKey: ["requests"] });
              void queryClient.invalidateQueries({ queryKey: ["tokens"] });
              queryClient.setQueryData(tokensQuery("live").queryKey, (old: TokenEntry[] | undefined) =>
                old ? [tokenEntry, ...old] : old,
              );
            }}
            onConflict={async (error) => {
              setConflictMessage(error.message);
              await queryClient.invalidateQueries({ queryKey: ["requests"] });
              await query.refetch();
            }}
            secondaryActions={
              <DenyButton
                label={query.data.requested.label}
                isPending={deny.isPending}
                onConfirm={() => deny.mutate()}
              />
            }
          />
        </>
      ) : (
        <DecidedRequest
          entry={query.data}
          operator={me.data?.operator ?? ""}
          conflictMessage={conflictMessage}
          justDenied={justDenied}
        />
      )}
    </>
  );
}

function DenyButton({ label, isPending, onConfirm }: { label: string; isPending: boolean; onConfirm: () => void }) {
  return (
    <AlertDialog>
      <AlertDialogTrigger asChild>
        <Button type="button" variant="outline" className="text-destructive" disabled={isPending}>
          <BanIcon aria-hidden />
          {isPending ? "Denying…" : "Deny request"}
        </Button>
      </AlertDialogTrigger>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>
            Deny <VisibleText text={label} />?
          </AlertDialogTitle>
          <AlertDialogDescription>
            Denying cannot be undone. No token will be signed for this request, and the agent will need to submit a new
            request if it still needs authority.
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>Cancel</AlertDialogCancel>
          <AlertDialogAction onClick={onConfirm}>Deny request</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

function DecidedRequest({
  entry,
  operator,
  conflictMessage,
  justDenied,
}: {
  entry: RequestEntry;
  operator: string;
  conflictMessage: string | null;
  justDenied: boolean;
}) {
  const badge = STATUS_BADGE[entry.status];
  const tokenId = entry["token-id"];
  const token = useQuery({
    ...tokenQuery(tokenId ?? ""),
    enabled: entry.status === "approved" && Boolean(tokenId),
  });
  const decidedBy = entry["decided-by"] ?? operator;

  return (
    <>
      <PageHeading title="Token request">
        <Badge variant={badge.variant}>{badge.text}</Badge>
      </PageHeading>
      {conflictMessage && (
        <Alert variant="warning" className="mb-6">
          <CircleAlertIcon aria-hidden />
          <AlertTitle>This request was already decided</AlertTitle>
          <AlertDescription>
            <p>{conflictMessage}</p>
          </AlertDescription>
        </Alert>
      )}
      <div className="flex flex-col gap-6">
        <Section
          title="Decision"
          description={
            <>
              <p className="mb-2">
                <RequestClient client={entry.client} />
              </p>
              <p>
                Submitted {formatDateTime(entry["created-at"])}. {entry.status === "approved" ? "Approved" : "Denied"}
                {entry["decided-by"] ? ` by ${entry["decided-by"]}` : ""}
                {entry["decided-at"] ? ` on ${formatDateTime(entry["decided-at"])}` : ""}.
              </p>
            </>
          }
        >
          {entry.status === "approved" && token.data && (
            <div className="flex flex-wrap items-center gap-3">
              <CopyButton value={token.data.token} label="token" variant="default" />
              <Button asChild variant="outline" size="sm">
                <Link to="/tokens">See your tokens</Link>
              </Button>
            </div>
          )}
          {entry.status === "denied" && (
            <p role={justDenied ? "status" : undefined} className="text-muted-foreground text-sm">
              {justDenied
                ? "Denied the token request. No token was signed for this request."
                : "No token was signed for this request."}
            </p>
          )}
        </Section>

        {entry.approved && (
          <Section title="Approved token">
            <PreviewSummary request={entry.approved} operator={decidedBy} />
          </Section>
        )}

        <Section title="Original request">
          <PreviewSummary request={entry.requested} operator={decidedBy} />
        </Section>
      </div>
    </>
  );
}
