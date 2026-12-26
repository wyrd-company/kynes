import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { BanIcon, BookmarkPlusIcon } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { BackLink } from "@/components/back-link";
import { PageHeading, Section } from "@/components/page";
import { SetApart } from "@/components/set-apart";
import { SteadyLabel } from "@/components/steady-label";
import { SummaryRow } from "@/components/summary-row";
import { DirectiveList, GrantList } from "@/components/token-contents";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import {
  AlertDialog,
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
import { VoucherLimitsSummary, VoucherStateBadge, voucherUses } from "@/components/voucher-contents";
import { ApiError, api, describeError, UNREACHABLE, type VoucherEntry } from "@/lib/api";
import { useMe, voucherQuery } from "@/lib/queries";
import { sessionEnded } from "@/lib/session";
import { lifetimeText } from "@/lib/template-form";
import { subjectKindLabel } from "@/lib/terms";
import { formatDateTime } from "@/lib/time";

const TOKEN_BADGE = {
  live: { label: "Live", variant: "success" },
  revoked: { label: "Revoked", variant: "destructive" },
  expired: { label: "Expired", variant: "secondary" },
} as const;

function TokenSubjects({ tokens, showIds = false }: { tokens: VoucherEntry["tokens"]; showIds?: boolean }) {
  if (!tokens.length) return <p>This voucher has produced no stored tokens.</p>;
  return (
    <ul className="divide-y">
      {tokens.map(({ id, subject, state }) => {
        const badge = TOKEN_BADGE[state];
        return (
          <li key={id} className="flex flex-wrap items-start justify-between gap-2 py-2 wrap-anywhere">
            <div className="min-w-0">
              <p>
                {subjectKindLabel(subject.kind)} <VisibleText text={subject.id} className="font-mono" />
              </p>
              {showIds && (
                <p className="mt-1 text-sm">
                  Token ID <code>{id}</code>
                </p>
              )}
            </div>
            <Badge variant={badge.variant}>{badge.label}</Badge>
          </li>
        );
      })}
    </ul>
  );
}

interface Result {
  reconciled: boolean;
  revokeOnly: boolean;
  voucher: VoucherEntry;
}

export function VoucherDetailView({ id }: { id: string }) {
  const [asking, setAsking] = useState(false);
  const [readingBeforeClose, setReadingBeforeClose] = useState<number>();
  const [result, setResult] = useState<Result | null>(null);
  const resultNotice = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (result && resultNotice.current) {
      resultNotice.current.focus({ preventScroll: true });
      resultNotice.current.scrollIntoView({ block: "start" });
    }
  }, [result]);
  const query = useQuery({
    ...voucherQuery(id),
    refetchInterval: asking ? 2_000 : 15_000,
  });
  const me = useMe();
  const entry = query.data;
  const hasUnstored = entry && entry["tokens-used"] > entry.tokens.length;
  const hasAction =
    entry?.state === "live" ||
    entry?.tokens.some((token) => token.state === "live") ||
    (hasUnstored && entry?.state !== "cancelled");
  const missing = query.error instanceof ApiError && query.error.status === 404;
  const revoked = result?.voucher.tokens.filter((token) => token.state === "revoked") ?? [];

  return (
    <>
      <BackLink to="/vouchers">Back to vouchers</BackLink>
      {entry && !missing ? (
        <>
          <PageHeading title={entry.label} label={<VisibleText text={entry.label} />}>
            <VoucherStateBadge state={entry.state} />
          </PageHeading>
          <div className="grid min-w-0 gap-6">
            {(query.isRefetchError || readingBeforeClose === query.dataUpdatedAt) && (
              <Alert variant="warning" role="status">
                <AlertTitle className="line-clamp-none">
                  {query.isPaused
                    ? "The browser is offline"
                    : query.isFetching
                      ? "Checking the voucher again"
                      : "Usage could not be refreshed"}
                </AlertTitle>
                <AlertDescription>
                  <p>
                    {query.isRefetchError && !query.isFetching && describeError(query.error)} Showing the last reading.
                  </p>
                  {query.isRefetchError && !query.isFetching && (
                    <Button variant="outline" size="sm" className="mt-2" onClick={() => void query.refetch()}>
                      Try again
                    </Button>
                  )}
                </AlertDescription>
              </Alert>
            )}
            {result && (
              <Alert
                ref={resultNotice}
                tabIndex={-1}
                role="status"
                className="border-success bg-success-muted text-success"
              >
                <AlertTitle>
                  {result.revokeOnly && revoked.length > 0
                    ? "Voucher tokens revoked"
                    : result.reconciled
                      ? "Kynes found the voucher cancelled"
                      : "Voucher cancelled"}
                </AlertTitle>
                <AlertDescription>
                  <p>
                    {result.revokeOnly && revoked.length === 0
                      ? "There were no stored tokens to revoke."
                      : `${revoked.length} ${revoked.length === 1 ? "token is" : "tokens are"} revoked.`}
                  </p>
                  {revoked.length > 0 && <TokenSubjects tokens={revoked} />}
                  <p>Other token states appear in Tokens produced.</p>
                </AlertDescription>
              </Alert>
            )}
            <Section title="Voucher terms">
              <dl className="grid gap-x-6 gap-y-3 sm:grid-cols-[8rem_minmax(0,1fr)]">
                <SummaryRow term="Grants">
                  <GrantList
                    operator={me.data?.operator ?? ""}
                    choice={entry["operator-choice"]}
                    grants={entry.grants}
                  />
                </SummaryRow>
                {entry.directives.length > 0 && (
                  <SummaryRow term="Directives">
                    <DirectiveList directives={entry.directives} />
                  </SummaryRow>
                )}
                <SummaryRow term="Time to live">{lifetimeText(entry)}</SummaryRow>
                <SummaryRow term="Voucher limits">
                  <VoucherLimitsSummary limits={entry.limits} from={entry["request-id"] ? "approval" : "creation"} />
                </SummaryRow>
                {entry["request-id"] && (
                  <SummaryRow term="Request">
                    <Link
                      to="/requests/$id"
                      params={{ id: entry["request-id"] }}
                      className="underline underline-offset-4"
                    >
                      View voucher request
                    </Link>
                    {entry["requested-by"] && (
                      <p className="wrap-anywhere">
                        Requested by {subjectKindLabel(entry["requested-by"].kind)}{" "}
                        <VisibleText text={entry["requested-by"].id} className="font-mono" /> (as stated)
                      </p>
                    )}
                  </SummaryRow>
                )}
                <SummaryRow term="Created">{formatDateTime(entry["created-at"])}</SummaryRow>
                {entry["cancelled-at"] && (
                  <SummaryRow term="Cancelled">{formatDateTime(entry["cancelled-at"])}</SummaryRow>
                )}
              </dl>
              <div className="mt-5 flex flex-wrap items-center gap-2">
                <Button asChild variant="outline">
                  <Link to="/templates/new" search={{ voucher: id }}>
                    <BookmarkPlusIcon aria-hidden />
                    Save as template
                  </Link>
                </Button>
                {(asking || hasAction) && (
                  <SetApart>
                    <CancelVoucher
                      entry={entry}
                      updatedAt={query.dataUpdatedAt}
                      asking={asking}
                      setAsking={(open, refresh) => {
                        setAsking(open);
                        if (refresh) setReadingBeforeClose(query.dataUpdatedAt);
                        if (open || refresh) void query.refetch();
                      }}
                      onDone={setResult}
                    />
                  </SetApart>
                )}
              </div>
            </Section>
            <Section title="Tokens produced">
              <p className="mb-2 font-medium tabular-nums">{voucherUses(entry)}</p>
              {hasUnstored && (
                <p className="mb-2 max-w-prose">
                  The count includes uses whose tokens are still being issued, could not be stored, or were interrupted.
                </p>
              )}
              <TokenSubjects tokens={entry.tokens} showIds />
            </Section>
          </div>
        </>
      ) : (
        <>
          <PageHeading title="Voucher" />
          {query.isPending ? (
            <div aria-label="Loading voucher" aria-busy="true" role="status" className="bg-card rounded-lg border p-6">
              <div className="bg-muted h-6 w-40 animate-pulse rounded" />
            </div>
          ) : (
            <Alert variant="destructive">
              <AlertTitle>{missing ? "Voucher not found" : "Voucher could not be loaded"}</AlertTitle>
              <AlertDescription>
                <p>{missing ? "You have no voucher with that id." : describeError(query.error)}</p>
                {!missing && (
                  <Button variant="outline" size="sm" className="mt-2" onClick={() => void query.refetch()}>
                    Try again
                  </Button>
                )}
              </AlertDescription>
            </Alert>
          )}
        </>
      )}
    </>
  );
}

function CancelVoucher({
  entry,
  updatedAt,
  asking,
  setAsking,
  onDone,
}: {
  entry: VoucherEntry;
  updatedAt: number;
  asking: boolean;
  setAsking: (open: boolean, refresh?: boolean) => void;
  onDone: (result: Result) => void;
}) {
  const queries = useQueryClient();
  const [pending, setPending] = useState<"stop" | "revoke" | null>(null);
  const [revokeOnly, setRevokeOnly] = useState(false);
  const [failure, setFailure] = useState<string>();
  const failureNotice = useRef<HTMLDivElement>(null);
  const completed = useRef(false);
  const busy = useRef(false);
  const key = voucherQuery(entry.id).queryKey;
  const title = asking
    ? revokeOnly
      ? "Revoke tokens"
      : "Cancel voucher"
    : entry.state === "live"
      ? "Cancel voucher"
      : "Revoke tokens";

  useEffect(() => {
    if (failure) failureNotice.current?.focus();
  }, [failure]);

  async function acceptReading(voucher: VoucherEntry) {
    // The poll may still be waiting on a reading taken before the change.
    await queries.cancelQueries({ queryKey: key });
    queries.setQueryData(key, voucher);
    void queries.invalidateQueries({
      queryKey: ["vouchers"],
      refetchType: "inactive",
    });
    void queries.invalidateQueries({ queryKey: ["tokens"] });
    void queries.invalidateQueries({ queryKey: ["requests"] });
  }

  async function cancel(revoke: boolean) {
    if (busy.current || failure) return;
    busy.current = true;
    setPending(revoke ? "revoke" : "stop");
    let sent = false;
    let uncertainty: string | undefined;
    try {
      let voucher: VoucherEntry;
      try {
        voucher = await api.cancelVoucher(entry.id, revoke, {
          signal: AbortSignal.timeout(8_000),
          onSend: () => {
            sent = true;
          },
        });
        if (voucher?.id !== entry.id || voucher.state !== "cancelled") throw new Error("No cancellation result");
      } catch (error) {
        if (error instanceof ApiError && error.signedOut) return sessionEnded();
        if (!sent) {
          setFailure(
            "Kynes could not check your session. The request was never sent. Check your connection, then reopen this confirmation.",
          );
          return;
        }
        const answered = error instanceof ApiError && error.status !== UNREACHABLE;
        const explanation = answered
          ? `The ${revokeOnly ? "revocation" : "cancellation"} request failed. ${describeError(error)}`
          : error instanceof ApiError
            ? "No answer came from Kynes."
            : "Kynes did not confirm the change.";
        try {
          voucher = await api.voucher(entry.id, AbortSignal.timeout(3_000));
          if (!voucher || voucher.id !== entry.id) throw new Error("No voucher found");
        } catch (readError) {
          if (readError instanceof ApiError && readError.signedOut) return sessionEnded();
          setFailure(`${explanation} The voucher's current state could not be checked. Go back to check again.`);
          return;
        }
        uncertainty = explanation;
      }
      await acceptReading(voucher);
      if (voucher.state !== "cancelled" || (revoke && voucher.tokens.some((token) => token.state !== "revoked"))) {
        const found =
          voucher.state === "cancelled"
            ? "The voucher is cancelled. Some tokens remain unrevoked."
            : `The latest reading shows the voucher is ${voucher.state.replace("-", " ")}.`;
        setFailure([uncertainty, found, "Go back to review the voucher."].filter(Boolean).join(" "));
        return;
      }
      completed.current = true;
      onDone({ voucher, reconciled: Boolean(uncertainty), revokeOnly });
      setAsking(false);
    } finally {
      busy.current = false;
      setPending(null);
    }
  }

  function changeOpen(open: boolean) {
    if (busy.current) return;
    if (open) {
      completed.current = false;
      setRevokeOnly(entry.state !== "live");
    }
    setFailure(undefined);
    setAsking(open, !open && Boolean(failure));
  }

  return (
    <AlertDialog open={asking} onOpenChange={changeOpen}>
      <AlertDialogTrigger asChild>
        <Button variant="outline" className="text-destructive">
          <BanIcon aria-hidden />
          {title}
        </Button>
      </AlertDialogTrigger>
      <AlertDialogContent
        className="flex h-[min(40rem,calc(100dvh-2rem))] flex-col gap-0 overflow-hidden p-0"
        onCloseAutoFocus={(event) => {
          if (completed.current) event.preventDefault();
        }}
      >
        <section
          aria-label="Voucher confirmation"
          // biome-ignore lint/a11y/noNoninteractiveTabindex: Keyboard users must be able to scroll long confirmations.
          tabIndex={0}
          className="grid min-h-0 flex-1 content-start gap-4 overflow-y-auto overscroll-contain p-4 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring sm:p-6"
        >
          <AlertDialogHeader>
            <AlertDialogTitle>{title}?</AlertDialogTitle>
            <AlertDialogDescription className="text-foreground">
              {revokeOnly
                ? "This voucher has already ended. Kynes records it as cancelled, discards any token still being issued and revokes every token it produced. Revocation is permanent."
                : "Cancel voucher only stops new tokens. Cancel and revoke also revokes issued tokens, including any produced while this is open. Both actions are permanent."}
            </AlertDialogDescription>
          </AlertDialogHeader>
          {failure && (
            <Alert variant="destructive" ref={failureNotice} tabIndex={-1}>
              <AlertTitle className="line-clamp-none">
                {revokeOnly ? "Revocation needs review" : "Cancellation needs review"}
              </AlertTitle>
              <AlertDescription>
                <p>{failure}</p>
              </AlertDescription>
            </Alert>
          )}
          <div className="min-w-0 rounded-md border p-3">
            <p className="font-semibold">
              <VisibleText text={entry.label} />
            </p>
            <p className="mt-1 text-sm tabular-nums">
              Usage as of{" "}
              <time dateTime={new Date(updatedAt).toISOString()}>{new Date(updatedAt).toLocaleTimeString()}</time> ·{" "}
              {voucherUses(entry)}
            </p>
            <section aria-label="Threads and their tokens" className="mt-2 text-sm">
              <TokenSubjects tokens={entry.tokens} />
            </section>
          </div>
        </section>
        <AlertDialogFooter
          className={`grid shrink-0 grid-cols-2 border-t p-3 sm:px-6 ${revokeOnly ? "" : "sm:grid-cols-[auto_auto_1fr]"}`}
        >
          <AlertDialogCancel className="h-auto min-h-10 px-2 py-1 whitespace-normal" disabled={pending !== null}>
            Back to voucher
          </AlertDialogCancel>
          {!revokeOnly && (
            <Button
              variant="outline"
              className="h-auto min-h-10 px-2 py-1 whitespace-normal [&>span]:min-w-0"
              disabled={pending !== null || Boolean(failure)}
              onClick={() => void cancel(false)}
            >
              <SteadyLabel
                labels={["Cancel voucher only", "Cancelling…"]}
                shown={pending === "stop" ? "Cancelling…" : "Cancel voucher only"}
              />
            </Button>
          )}
          <Button
            variant="destructive"
            className={`h-auto min-h-10 px-2 py-1 whitespace-normal ${revokeOnly ? "" : "col-span-2 sm:col-span-1"}`}
            disabled={pending !== null || Boolean(failure)}
            onClick={() => void cancel(true)}
          >
            <SteadyLabel
              labels={[revokeOnly ? "Revoke tokens" : "Cancel and revoke", "Revoking…"]}
              shown={pending === "revoke" ? "Revoking…" : revokeOnly ? "Revoke tokens" : "Cancel and revoke"}
            />
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
