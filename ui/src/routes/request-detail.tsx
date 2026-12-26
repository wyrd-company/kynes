import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { BanIcon, CircleAlertIcon, DatabaseIcon, RotateCwIcon } from "lucide-react";
import { useMemo, useState } from "react";
import { toast } from "sonner";
import { BackLink } from "@/components/back-link";
import { CopyButton } from "@/components/copy-button";
import { PageHeading, Section } from "@/components/page";
import { RequestClient } from "@/components/request-client";
import { decisionWord, RequestStatusBadge } from "@/components/request-status";
import { useSaveAsTemplate } from "@/components/save-as-template";
import { SteadyLabel } from "@/components/steady-label";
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
import { Button } from "@/components/ui/button";
import { VisibleText } from "@/components/visible-text";
import { ApiError, api, describeError, type TokenEntry, type TokenRequest, type TokenRequestEntry } from "@/lib/api";
import { requestQuery, tokenQuery, tokensQuery, useMe } from "@/lib/queries";
import { useStillHere } from "@/lib/still-here";
import { formatDateTime } from "@/lib/time";
import { formFromRequest } from "@/lib/token-form";
import { TemplateRequestDetail } from "@/routes/template-request";

/** Review, edit, preview and sign, or deny one agent-submitted token request. */
export function RequestDetailView({ id }: { id: string }) {
  const here = useStillHere();
  const me = useMe();
  const queryClient = useQueryClient();
  const query = useQuery(requestQuery(id));
  const [signed, setSigned] = useState<TokenEntry | null>(null);
  const [conflictMessage, setConflictMessage] = useState<string | null>(null);
  const [justDenied, setJustDenied] = useState(false);
  const asTemplate = useSaveAsTemplate("Back to the request");

  const deny = useMutation({
    mutationFn: () => api.denyRequest(id),
    onSuccess: async (updated) => {
      setJustDenied(true);
      queryClient.setQueryData(requestQuery(id).queryKey, updated);
      await queryClient.invalidateQueries({ queryKey: ["requests"] });
    },
    onError: async (error) => {
      if (error instanceof ApiError && error.code === "request-already-decided") return onDecided(error);
      toast.error(`The request was not denied. ${describeError(error)}`, { duration: Infinity });
    },
  });

  const initialForm = useMemo(
    () => (query.data?.kind === "token" ? formFromRequest(query.data.requested) : null),
    [query.data],
  );

  /** Approves the request. The same approval sent again stores a token that was signed and could not be stored. */
  async function approve(content: TokenRequest): Promise<TokenEntry> {
    const result = await api.approveRequest(id, content);
    queryClient.setQueryData(requestQuery(id).queryKey, result.request);
    return result.token;
  }

  function onSigned(entry: TokenEntry) {
    setSigned(entry);
    void queryClient.invalidateQueries({ queryKey: ["requests"] });
    void queryClient.invalidateQueries({ queryKey: ["tokens"] });
    queryClient.setQueryData(tokensQuery("live").queryKey, (old: TokenEntry[] | undefined) =>
      old ? [entry, ...old] : old,
    );
  }

  /** Shows the request as it is now, and says so when someone else decided it. */
  async function onDecided(error: ApiError) {
    if (error.code === "request-already-decided") setConflictMessage(error.message);
    await queryClient.invalidateQueries({ queryKey: ["requests"] });
    await query.refetch();
    return here.current;
  }

  if (asTemplate.editor) return asTemplate.editor;

  if (signed) {
    const collected = query.data?.client != null;
    return (
      <Signed
        entry={signed}
        collected={collected}
        operator={me.data?.operator ?? ""}
        secondaryAction={
          <Button asChild variant={collected ? "default" : "ghost"} size="sm">
            <Link to="/requests">Back to requests</Link>
          </Button>
        }
      />
    );
  }

  return (
    <>
      <BackLink to="/requests">Back to requests</BackLink>

      {query.isPending ? (
        <div role="status" aria-busy="true" aria-label="Loading request" className="bg-card rounded-lg border p-6">
          <div className="bg-muted mb-3 h-6 w-64 animate-pulse rounded" />
          <div className="bg-muted h-4 w-96 animate-pulse rounded" />
        </div>
      ) : query.isError ? (
        conflictMessage && query.error instanceof ApiError && query.error.status === 404 ? (
          <>
            <PageHeading title="Request" />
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
                ? "Request not found"
                : "The request could not be loaded"}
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
      ) : query.data.kind === "template" ? (
        <TemplateRequestDetail
          key={query.data.id}
          entry={query.data}
          conflictMessage={conflictMessage}
          onDecided={onDecided}
          denyPending={deny.isPending}
          denyButton={
            <DenyButton
              label={
                "revises" in query.data.requested ? query.data.requested["source-name"] : query.data.requested.name
              }
              kind="template"
              isPending={deny.isPending}
              onConfirm={() => deny.mutate()}
            />
          }
        />
      ) : query.data.status === "pending" && initialForm ? (
        <>
          <PageHeading title="Review token request">
            <RequestStatusBadge status="pending" />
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
            draft={asTemplate.draft}
            onSaveAsTemplate={asTemplate.onSaveAsTemplate}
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
                <RequestSource entry={query.data} />
                {query.data.requested.template?.owner && (
                  <p className="mt-2">
                    If you approve, the agent can collect the token and read the terms you signed, including any kept
                    from your personal template.
                  </p>
                )}
              </>
            }
            signLabel="Approve and sign token"
            signFn={approve}
            onSigned={onSigned}
            onDecided={onDecided}
            locked={deny.isPending}
            secondaryActions={
              <DenyButton
                label={query.data.requested.label}
                isPending={deny.isPending}
                onConfirm={() => deny.mutate()}
              />
            }
          />
        </>
      ) : query.data.status === "issuing" && query.data.approved ? (
        <UnstoredRequest
          entry={query.data}
          approved={query.data.approved}
          operator={me.data?.operator ?? ""}
          store={approve}
          onStored={onSigned}
          onDecided={onDecided}
        />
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

function DenyButton({
  label,
  kind = "token",
  isPending,
  onConfirm,
}: {
  label: string;
  kind?: "token" | "template";
  isPending: boolean;
  onConfirm: () => void;
}) {
  return (
    <AlertDialog>
      <AlertDialogTrigger asChild>
        <Button type="button" variant="outline" className="text-destructive" disabled={isPending}>
          <SteadyLabel
            icon={<BanIcon aria-hidden />}
            labels={["Deny request", "Denying…"]}
            shown={isPending ? "Denying…" : "Deny request"}
          />
        </Button>
      </AlertDialogTrigger>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>
            {kind === "template" ? "Deny the proposal for " : "Deny "}
            <VisibleText text={label} />?
          </AlertDialogTitle>
          <AlertDialogDescription>
            {kind === "template"
              ? "Denying cannot be undone. Nothing will be saved."
              : "Denying cannot be undone. No token will be signed for this request, and the agent will need to submit a new request if it still needs authority."}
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

/** An approved request whose signed token could not be stored, with the way to finish it. */
function UnstoredRequest({
  entry,
  approved,
  operator,
  store,
  onStored,
  onDecided,
}: {
  entry: TokenRequestEntry;
  approved: TokenRequest;
  operator: string;
  store: (approved: TokenRequest) => Promise<TokenEntry>;
  onStored: (token: TokenEntry) => void;
  onDecided: (error: ApiError) => void;
}) {
  const storing = useMutation({
    mutationFn: () => store(approved),
    onSuccess: onStored,
    onError: (error) => {
      if (error instanceof ApiError && error.code === "request-already-decided") onDecided(error);
    },
  });
  return (
    <>
      <PageHeading title="Token request">
        <RequestStatusBadge status={entry.status} />
      </PageHeading>
      <Alert variant="warning" className="mb-6">
        <CircleAlertIcon aria-hidden />
        <AlertTitle>The token is signed but not stored</AlertTitle>
        <AlertDescription>
          <p className="max-w-prose">
            {entry["presented-voucher-id"] ? (
              <>
                Your{" "}
                <Link
                  to="/vouchers/$id"
                  params={{ id: entry["presented-voucher-id"] }}
                  className="underline underline-offset-4"
                >
                  voucher
                </Link>{" "}
                approved this request
              </>
            ) : (
              "You approved this request"
            )}
            {entry["decided-at"] ? ` on ${formatDateTime(entry["decided-at"])}` : ""}, and Kynes could not store the
            token it signed. Nobody can use the token until it is stored. Storing it signs nothing again. If Kynes
            restarts first, the token is lost and the agent has to submit a new request.
          </p>
          <Button className="mt-2" onClick={() => storing.mutate()} disabled={storing.isPending}>
            <SteadyLabel
              icon={<DatabaseIcon aria-hidden />}
              labels={["Store the token", "Storing…"]}
              shown={storing.isPending ? "Storing…" : "Store the token"}
            />
          </Button>
        </AlertDescription>
      </Alert>
      {storing.isError && (
        <Alert variant="destructive" className="mb-6">
          <CircleAlertIcon aria-hidden />
          <AlertTitle>The token was not stored</AlertTitle>
          <AlertDescription>
            <p className="max-w-prose">{describeError(storing.error)}</p>
          </AlertDescription>
        </Alert>
      )}
      <div className="flex flex-col gap-6">
        <Section title="Approved token" description={<RequestClient client={entry.client} />}>
          <PreviewSummary request={approved} operator={operator} />
        </Section>
        <Section title="Original request">
          <RequestSource entry={entry} />
          <PreviewSummary request={entry.requested} operator={operator} />
        </Section>
      </div>
    </>
  );
}

function DecidedRequest({
  entry,
  operator,
  conflictMessage,
  justDenied,
}: {
  entry: TokenRequestEntry;
  operator: string;
  conflictMessage: string | null;
  justDenied: boolean;
}) {
  const tokenId = entry["token-id"];
  const token = useQuery({
    ...tokenQuery(tokenId ?? ""),
    enabled: entry.status === "approved" && Boolean(tokenId),
  });
  const decidedBy = entry["decided-by"] ?? operator;
  const voucherId = entry["presented-voucher-id"];

  return (
    <>
      <PageHeading title="Token request">
        <RequestStatusBadge status={entry.status} />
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
                Submitted {formatDateTime(entry["created-at"])}.{" "}
                {voucherId ? (
                  <>
                    {entry.status === "denied" ? "Cancelling your " : "Your "}
                    <Link
                      to="/vouchers/$id"
                      params={{ id: voucherId }}
                      className="text-primary underline underline-offset-4"
                    >
                      voucher
                    </Link>
                    {entry.status === "denied" ? " denied this request" : " approved this request"}
                  </>
                ) : (
                  <>
                    {decisionWord(entry.status)}
                    {entry["decided-by"] ? ` by ${entry["decided-by"]}` : ""}
                  </>
                )}
                {entry["decided-at"] ? ` on ${formatDateTime(entry["decided-at"])}` : ""}.
              </p>
            </>
          }
        >
          {entry.status === "approved" && token.data && (
            <div className="flex flex-wrap items-center gap-3">
              <CopyButton
                value={token.data.token}
                label="token"
                variant={entry.client === null ? "default" : "outline"}
              />
              <Button asChild variant="outline" size="sm">
                <Link to="/tokens">See your tokens</Link>
              </Button>
            </div>
          )}
          {entry.status === "denied" && (
            <p role={justDenied ? "status" : undefined} className="text-muted-foreground text-sm">
              {justDenied
                ? "Denied the token request. No token was signed for this request."
                : voucherId
                  ? "Kynes signed the token and discarded it. This request has no token."
                  : "No token was signed for this request."}
            </p>
          )}
          {entry.status === "interrupted" && (
            <p className="text-muted-foreground text-sm">
              Kynes stopped while it was signing the token, so this request yields none. The agent has to submit a new
              request.
            </p>
          )}
        </Section>

        {entry.approved && (
          <Section title={entry.status === "interrupted" ? "What was being signed" : "Approved token"}>
            <PreviewSummary request={entry.approved} operator={decidedBy} />
          </Section>
        )}

        <Section title="Original request">
          <RequestSource entry={entry} />
          <PreviewSummary request={entry.requested} operator={decidedBy} />
        </Section>
      </div>
    </>
  );
}

/** Where the content of a request comes from. When it presented a voucher, that is the voucher's operator, and what the agent chose of it is not told apart. */
function RequestSource({ entry }: { entry: TokenRequestEntry }) {
  if (entry["presented-voucher-id"] !== null) return null;
  const { template } = entry.requested;
  if (!template) {
    return <p className="text-foreground my-3 font-semibold">The agent supplied every field in this request.</p>;
  }
  return (
    <p className="my-2 wrap-anywhere">
      Started from <VisibleText text={template.name} className="font-mono" />, revision {template.revision}.
    </p>
  );
}
