import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { CircleAlertIcon, DatabaseIcon, RotateCwIcon } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { toast } from "sonner";
import { BackLink } from "@/components/back-link";
import { CopyButton } from "@/components/copy-button";
import { DenyButton } from "@/components/deny-button";
import { PageHeading, Section } from "@/components/page";
import { RequestClient } from "@/components/request-client";
import { RequestDraftHeading } from "@/components/request-draft-heading";
import { type RequestFailure, RequestFailureNotice } from "@/components/request-failure";
import { decisionWord, RequestStatusBadge } from "@/components/request-status";
import { useSaveAsTemplate } from "@/components/save-as-template";
import { SteadyLabel } from "@/components/steady-label";
import { PreviewSummary, Signed, TokenEditor } from "@/components/token-editor";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { VisibleText } from "@/components/visible-text";
import {
  ApiError,
  api,
  describeError,
  type RequestEntry,
  type TokenEntry,
  type TokenRequest,
  type TokenRequestEntry,
  UNREACHABLE,
} from "@/lib/api";
import { requestQuery, tokenQuery, tokensQuery, useMe } from "@/lib/queries";
import { matchesToken, useRequestDraft } from "@/lib/request-draft";
import { useStillHere } from "@/lib/still-here";
import { formFromTokenForm } from "@/lib/template-form";
import { formatDateTime } from "@/lib/time";
import { formFromRequest, type TokenForm } from "@/lib/token-form";
import { TemplateRequestDetail } from "@/routes/template-request";
import { VoucherRequestDetail } from "@/routes/voucher-request";

/** Review, edit, preview and sign, or deny one agent-submitted token request. */
export function RequestDetailView({ id }: { id: string }) {
  const here = useStillHere();
  const me = useMe();
  const queryClient = useQueryClient();
  const query = useQuery(requestQuery(id));
  const entry = query.data;
  const draft = useRequestDraft(entry, me.data?.operator, query.dataUpdatedAt);
  const [failure, setFailure] = useState<RequestFailure>();
  const [signed, setSigned] = useState<TokenEntry | null>(null);
  const [signedHereButUnstored, setSignedHereButUnstored] = useState(false);
  const [conflictMessage, setConflictMessage] = useState<string | null>(null);
  const [justDenied, setJustDenied] = useState(false);
  const asTemplate = useSaveAsTemplate("Back to the request", draft.saved);
  const latestForm = useRef<TokenForm | null>(null);
  const observeDraft = draft.observe;
  const onDraftChange = useCallback(
    (initial: TokenForm, form: TokenForm) => {
      latestForm.current = form;
      observeDraft(initial, form);
    },
    [observeDraft],
  );
  function saveAsTemplate() {
    if (latestForm.current) asTemplate.start(formFromTokenForm(latestForm.current));
  }
  const notFound = query.error instanceof ApiError && query.error.status === 404;
  const reviewing = entry?.status === "pending";
  const checkingStorage = signedHereButUnstored && reviewing;
  const decisionNotice =
    entry && ((notFound && reviewing) || (conflictMessage && (query.isError || reviewing))) ? (
      <RequestDecisionNotice
        label={entry.requested.label}
        decision={notFound && conflictMessage === "This request has already been decided." ? null : conflictMessage}
        retry={query.isError && !notFound ? () => query.refetch() : undefined}
      />
    ) : null;

  const readNotice =
    !decisionNotice && !checkingStorage && reviewing && query.isError ? (
      failure?.unconfirmed ? (
        <RequestFailureNotice
          failure={{
            ...failure,
            title: failure.action === "deny" ? "Denial could not be confirmed" : "Approval could not be confirmed",
            message: "Kynes could not confirm the decision. Check the request again before acting.",
          }}
        >
          <Button variant="outline" onClick={() => query.refetch()}>
            Check request again
          </Button>
        </RequestFailureNotice>
      ) : (
        <RequestReadFailure message={describeError(query.error)} retry={() => query.refetch()} />
      )
    ) : null;
  const showTokenDraft = (reviewing && !checkingStorage && !decisionNotice) || draft.hasDraft;
  const approvalFailure =
    !decisionNotice && !readNotice && reviewing && failure?.action === "approve" ? (
      <RequestFailureNotice failure={failure} />
    ) : null;
  const denialFailure =
    !decisionNotice && !readNotice && reviewing && failure?.action === "deny" ? (
      <RequestFailureNotice failure={failure} />
    ) : null;
  const clearFailure = () => setFailure(undefined);

  useEffect(() => {
    if (query.isSuccess && query.dataUpdatedAt > 0 && reviewing) {
      setConflictMessage(null);
      setFailure((previous) => (previous?.unconfirmed ? { ...previous, unconfirmed: false } : previous));
    }
    if (query.isSuccess && entry && !["pending", "issuing"].includes(entry.status)) {
      setSignedHereButUnstored(false);
    }
  }, [query.isSuccess, query.dataUpdatedAt, reviewing, entry]);

  const deny = useMutation({
    mutationFn: () => {
      clearFailure();
      return api.denyRequest(id);
    },
    onSuccess: async (updated) => {
      draft.decided();
      setJustDenied(true);
      queryClient.setQueryData(requestQuery(id).queryKey, updated);
      await queryClient.invalidateQueries({ queryKey: ["requests"] });
    },
    onError: (error) => reportFailure(error, "deny", (found) => found.status === "denied"),
  });

  const initialForm = useMemo(
    () => (query.data?.kind === "token" ? formFromRequest(query.data.requested) : null),
    [query.data],
  );

  /** Approves the request. The same approval sent again stores a token that was signed and could not be stored. */
  async function approve(content: TokenRequest): Promise<TokenEntry> {
    clearFailure();
    const result = await api.approveRequest(id, content);
    draft.decided();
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

  async function reportFailure(
    error: unknown,
    action: RequestFailure["action"],
    matches?: (found: RequestEntry) => boolean,
  ) {
    const title =
      action === "deny"
        ? "The request was not denied"
        : entry?.kind === "token"
          ? "The token was not signed"
          : entry?.kind === "template"
            ? "The template was not saved"
            : "The voucher was not approved";
    const message = describeError(error);
    if (!here.current) {
      toast.error(
        error instanceof ApiError && error.code === "request-already-decided" ? message : `${title}. ${message}`,
        {
          duration: Infinity,
        },
      );
      return;
    }
    if (error instanceof ApiError && error.code === "token-not-stored") {
      draft.decided();
      setSignedHereButUnstored(true);
      void queryClient.invalidateQueries({ queryKey: ["requests", "pending"] });
      await query.refetch();
      return;
    }
    if (error instanceof ApiError && error.code === "request-already-decided") {
      setConflictMessage(error.message);
      setFailure({ action, title, message: "The decision was not accepted. The request is still pending." });
      void queryClient.invalidateQueries({ queryKey: ["requests", "pending"] });
      const refreshed = await query.refetch();
      if (refreshed.isSuccess && refreshed.data.status === "pending") {
        setConflictMessage(null);
      }
      return;
    }
    const uncertain =
      !(error instanceof ApiError) ||
      error.status === UNREACHABLE ||
      error.status >= 500 ||
      (entry?.kind === "voucher" && [404, 409].includes(error.status));
    if (uncertain) {
      if (matches) draft.expect(matches);
      const refreshed = await query.refetch();
      if (refreshed.isSuccess && refreshed.data.status !== "pending") {
        void queryClient.invalidateQueries({ queryKey: ["requests", "pending"] });
        void queryClient.invalidateQueries({ queryKey: ["requests", "all"] });
        void queryClient.invalidateQueries({ queryKey: ["vouchers"] });
        void queryClient.invalidateQueries({ queryKey: ["templates"] });
        return;
      }
      if (refreshed.error instanceof ApiError && refreshed.error.status === 404) return;
      setFailure({
        action,
        title,
        message: `${message} The request is still pending.`,
        unconfirmed: refreshed.isError,
      });
      return;
    }
    setFailure({ action, title, message: `${message} The request is still pending.` });
  }

  function tokenFailure(error: unknown, sent: TokenRequest) {
    return reportFailure(
      error,
      "approve",
      (found) =>
        found.kind === "token" &&
        found.approved !== null &&
        ["approved", "issuing", "interrupted"].includes(found.status) &&
        matchesToken(found.approved, sent),
    );
  }

  if (asTemplate.editor) return asTemplate.editor;
  if (entry?.kind === "voucher")
    return (
      <VoucherRequestDetail
        key={id}
        entry={entry}
        conflictMessage={conflictMessage}
        decisionNotice={decisionNotice}
        readNotice={readNotice}
        draft={draft}
        approvalFailure={approvalFailure}
        denialFailure={denialFailure}
        onFailure={reportFailure}
        clearFailure={clearFailure}
      />
    );

  if (signed) {
    const collected = query.data?.client != null;
    return (
      <Signed
        entry={signed}
        collected={collected}
        operator={me.data?.operator ?? ""}
        secondaryAction={
          <div className="flex flex-wrap items-center gap-3">
            <Button asChild variant={collected ? "default" : "ghost"} size="sm">
              <Link to="/requests">Back to requests</Link>
            </Button>
            {asTemplate.hasWritten && (
              <Button variant="outline" size="sm" onClick={saveAsTemplate}>
                Save as template
              </Button>
            )}
          </div>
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
          <div className="bg-muted h-4 w-96 max-w-full animate-pulse rounded" />
        </div>
      ) : !entry ? (
        <Alert variant="destructive">
          <CircleAlertIcon aria-hidden />
          <AlertTitle>{notFound ? "Request not found" : "The request could not be loaded"}</AlertTitle>
          <AlertDescription>
            <p>{describeError(query.error)}</p>
            {!notFound && (
              <Button variant="outline" size="sm" className="mt-2" onClick={() => query.refetch()}>
                <RotateCwIcon aria-hidden />
                Try again
              </Button>
            )}
          </AlertDescription>
        </Alert>
      ) : entry.kind === "template" ? (
        <TemplateRequestDetail
          key={entry.id}
          entry={entry}
          conflictMessage={conflictMessage}
          decisionNotice={decisionNotice}
          readNotice={readNotice}
          draft={draft}
          approvalFailure={approvalFailure}
          onFailure={reportFailure}
          clearFailure={clearFailure}
          denyPending={deny.isPending}
          denyButton={
            <DenyButton
              label={"revises" in entry.requested ? entry.requested["source-name"] : entry.requested.name}
              kind="template"
              isPending={deny.isPending}
              disabled={Boolean(readNotice)}
              failure={denialFailure}
              onConfirm={() => deny.mutate()}
            />
          }
        />
      ) : (
        <>
          {checkingStorage ? (
            <>
              <PageHeading title="Token request" />
              <Alert variant="warning">
                <CircleAlertIcon aria-hidden />
                <AlertTitle className="line-clamp-none">The token is signed but not stored</AlertTitle>
                <AlertDescription>
                  <p>Read the request again to find out whether the token is stored.</p>
                  <Button variant="outline" size="sm" className="mt-2" onClick={() => query.refetch()}>
                    <RotateCwIcon aria-hidden />
                    Try again
                  </Button>
                </AlertDescription>
              </Alert>
            </>
          ) : decisionNotice ? (
            decisionNotice
          ) : entry.status === "pending" ? (
            <PageHeading title="Review token request">
              <RequestStatusBadge status="pending" />
            </PageHeading>
          ) : entry.status === "issuing" && entry.approved ? (
            <UnstoredRequest
              entry={entry}
              approved={entry.approved}
              operator={me.data?.operator ?? ""}
              store={approve}
              onStored={onSigned}
              onDecided={(error) => void reportFailure(error, "approve")}
            />
          ) : (
            <DecidedRequest
              entry={entry}
              operator={me.data?.operator ?? ""}
              conflictMessage={conflictMessage}
              justDenied={justDenied}
            />
          )}
          {readNotice}
          {!showTokenDraft && asTemplate.hasWritten && (
            <Button variant="outline" onClick={saveAsTemplate}>
              Save as template
            </Button>
          )}
          {initialForm && showTokenDraft && !checkingStorage && (
            <TokenEditor
              key={entry.id}
              initialForm={initialForm}
              draft={asTemplate.draft}
              onSaveAsTemplate={asTemplate.onSaveAsTemplate}
              onDraftChange={onDraftChange}
              requestClosed={Boolean(decisionNotice) || !reviewing}
              approvalFailure={approvalFailure}
              onPreviewRequest={clearFailure}
              intro={
                decisionNotice || !reviewing ? (
                  <RequestDraftHeading />
                ) : (
                  <>
                    <p className="mb-2">
                      <RequestClient client={entry.client} />
                    </p>
                    <p>
                      Submitted {formatDateTime(entry["created-at"])}.{" "}
                      {entry.client === null &&
                        "It was sent before clients were authenticated, so anyone who could reach Kynes may have sent it. "}
                      Review every field below—agent-submitted text is untrusted. You can edit any field before
                      previewing and signing, or deny the request.
                    </p>
                    <RequestSource entry={entry} />
                    {entry.requested.template?.owner && (
                      <p className="mt-2">
                        If you approve, the agent can collect the token and read the terms you signed, including any
                        kept from your personal template.
                      </p>
                    )}
                  </>
                )
              }
              signLabel="Approve and sign token"
              signFn={approve}
              onSigned={onSigned}
              onDecisionFailure={tokenFailure}
              locked={deny.isPending || Boolean(readNotice)}
              secondaryActions={
                <DenyButton
                  label={entry.requested.label}
                  isPending={deny.isPending}
                  disabled={Boolean(readNotice)}
                  failure={denialFailure}
                  onConfirm={() => deny.mutate()}
                />
              }
            />
          )}
        </>
      )}
    </>
  );
}

function RequestReadFailure({ message, retry }: { message: string; retry: () => void }) {
  const notice = useRef<HTMLDivElement>(null);
  useEffect(() => notice.current?.focus(), []);
  return (
    <Alert ref={notice} tabIndex={-1} variant="destructive" className="mb-6">
      <CircleAlertIcon aria-hidden />
      <AlertTitle>The request could not be loaded</AlertTitle>
      <AlertDescription>
        <p>{message}</p>
        <Button variant="outline" onClick={retry}>
          Try again
        </Button>
      </AlertDescription>
    </Alert>
  );
}

function RequestDecisionNotice({
  label,
  decision,
  retry,
}: {
  label: string;
  decision: string | null;
  retry?: () => void;
}) {
  const notice = useRef<HTMLDivElement>(null);
  useEffect(() => {
    notice.current?.focus();
  }, []);
  return (
    <>
      <PageHeading title="Request" />
      <Alert ref={notice} tabIndex={-1} variant="warning" className="mb-6">
        <CircleAlertIcon aria-hidden />
        <AlertTitle className="line-clamp-none wrap-anywhere">
          {decision ?? "Another operator has decided this request."}
        </AlertTitle>
        <AlertDescription className="min-w-0 wrap-anywhere">
          <VisibleText text={label} />
          {retry && (
            <Button variant="outline" className="mt-2" onClick={retry}>
              Try again
            </Button>
          )}
        </AlertDescription>
      </Alert>
    </>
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
