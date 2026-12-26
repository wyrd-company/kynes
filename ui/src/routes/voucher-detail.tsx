import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { BanIcon, BookmarkPlusIcon } from "lucide-react";
import { useRef, useState } from "react";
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
import { ApiError, api, describeError, type VoucherEntry } from "@/lib/api";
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
  voucher: VoucherEntry;
}

export function VoucherDetailView({ id }: { id: string }) {
  const [asking, setAsking] = useState(false);
  const [result, setResult] = useState<Result | null>(null);
  const query = useQuery({ ...voucherQuery(id), refetchInterval: asking ? 2_000 : 15_000 });
  const me = useMe();
  const entry = query.data;
  const missing = query.error instanceof ApiError && query.error.status === 404;
  const revoked = result?.voucher.tokens.filter((token) => token.state === "revoked") ?? [];

  return (
    <>
      <BackLink to="/vouchers">Back to vouchers</BackLink>
      {entry && !missing ? (
        <>
          <PageHeading title="Voucher">
            <VoucherStateBadge state={entry.state} />
          </PageHeading>
          <div className="grid min-w-0 gap-6">
            {query.isRefetchError && (
              <Alert variant="warning">
                <AlertTitle>Usage could not be refreshed</AlertTitle>
                <AlertDescription>
                  <p>{describeError(query.error)} Showing the last reading.</p>
                  <Button variant="outline" size="sm" className="mt-2" onClick={() => void query.refetch()}>
                    Try again
                  </Button>
                </AlertDescription>
              </Alert>
            )}
            {result && (
              <Alert role="status" className="border-success bg-success-muted text-success">
                <AlertTitle>{result.reconciled ? "Kynes found the voucher cancelled" : "Voucher cancelled"}</AlertTitle>
                <AlertDescription>
                  <p>
                    {result.reconciled &&
                      "Kynes did not receive the cancellation reply and checked the voucher again. "}
                    {revoked.length} {revoked.length === 1 ? "token is" : "tokens are"} revoked.
                  </p>
                  {revoked.length > 0 && <TokenSubjects tokens={revoked} />}
                  <p>Other token states appear in Tokens produced.</p>
                </AlertDescription>
              </Alert>
            )}
            <Section title="Voucher terms">
              <dl className="grid gap-x-6 gap-y-3 sm:grid-cols-[8rem_minmax(0,1fr)]">
                <SummaryRow term="Label">
                  <VisibleText text={entry.label} />
                </SummaryRow>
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
                  <VoucherLimitsSummary limits={entry.limits} />
                </SummaryRow>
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
                <SetApart>
                  <CancelVoucher
                    entry={entry}
                    updatedAt={query.dataUpdatedAt}
                    asking={asking}
                    setAsking={(open) => {
                      setAsking(open);
                      if (open) void query.refetch();
                    }}
                    onStart={() => setResult(null)}
                    onDone={setResult}
                  />
                </SetApart>
              </div>
            </Section>
            <Section title="Tokens produced">
              <p className="mb-2 font-medium tabular-nums">{voucherUses(entry)}</p>
              {entry["tokens-used"] > entry.tokens.length && (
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
  onStart,
  onDone,
}: {
  entry: VoucherEntry;
  updatedAt: number;
  asking: boolean;
  setAsking: (open: boolean) => void;
  onStart: () => void;
  onDone: (result: Result) => void;
}) {
  const queries = useQueryClient();
  const [pending, setPending] = useState<"stop" | "revoke" | null>(null);
  const busy = useRef(false);
  const [failure, setFailure] = useState<{ revoke: boolean; message: string } | null>(null);
  const key = voucherQuery(entry.id).queryKey;

  async function cancel(revoke: boolean) {
    if (busy.current || failure) return;
    busy.current = true;
    onStart();
    setPending(revoke ? "revoke" : "stop");
    let reconciled = false;
    try {
      let voucher: VoucherEntry;
      try {
        voucher = await api.cancelVoucher(entry.id, revoke);
        if (voucher?.id !== entry.id || voucher.state !== "cancelled") throw new Error("No cancellation result");
      } catch (error) {
        if (error instanceof ApiError && error.signedOut) return sessionEnded();
        if (error instanceof ApiError && error.status >= 400 && error.status < 500) {
          setFailure({ revoke, message: `Kynes refused cancellation. ${describeError(error)}` });
          return;
        }
        reconciled = true;
        try {
          voucher = await api.voucher(entry.id);
        } catch (readError) {
          if (readError instanceof ApiError && readError.signedOut) return sessionEnded();
          setFailure({
            revoke,
            message:
              "Kynes did not receive the cancellation reply and could not check the voucher. Close this confirmation, then check the voucher before trying again.",
          });
          return;
        }
        if (!voucher) {
          setFailure({
            revoke,
            message:
              "The voucher could not be read. Close this confirmation and check the voucher before trying again.",
          });
          return;
        }
      }
      // An older poll must not overwrite the result the service just returned.
      await queries.cancelQueries({ queryKey: key });
      queries.setQueryData(key, voucher);
      void queries.invalidateQueries({ queryKey: ["vouchers"], refetchType: "inactive" });
      void queries.invalidateQueries({ queryKey: ["tokens"] });
      void queries.invalidateQueries({ queryKey: ["requests"] });
      if (voucher.state !== "cancelled" || (revoke && voucher.tokens.some((token) => token.state !== "revoked"))) {
        const found =
          voucher.state === "cancelled"
            ? "The voucher is cancelled, and some tokens are still unrevoked."
            : "The voucher is not cancelled.";
        setFailure({
          revoke,
          message: `Kynes did not receive the cancellation reply. ${found} Close this confirmation and review the voucher before trying again.`,
        });
        return;
      }
      onDone({ voucher, reconciled });
      setAsking(false);
    } finally {
      busy.current = false;
      setPending(null);
    }
  }

  function changeOpen(open: boolean) {
    if (busy.current) return;
    setFailure(null);
    setAsking(open);
  }

  return (
    <AlertDialog open={asking} onOpenChange={changeOpen}>
      <AlertDialogTrigger asChild>
        <Button variant="outline" className="text-destructive">
          <BanIcon aria-hidden />
          Cancel voucher
        </Button>
      </AlertDialogTrigger>
      <AlertDialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto">
        <AlertDialogHeader>
          <AlertDialogTitle>Cancel voucher?</AlertDialogTitle>
          <AlertDialogDescription className="text-foreground">
            Cancel voucher only stops this voucher at once and leaves issued tokens as they are. Cancel and revoke also
            revokes every token it produced, including any produced while this is open. Both actions are permanent.
          </AlertDialogDescription>
        </AlertDialogHeader>
        <div className="min-w-0 rounded-md border p-3">
          <p className="font-semibold">
            <VisibleText text={entry.label} />
          </p>
          <p className="mt-1 text-sm tabular-nums">
            Usage as of{" "}
            <time dateTime={new Date(updatedAt).toISOString()}>{new Date(updatedAt).toLocaleTimeString()}</time> ·{" "}
            {voucherUses(entry)}
          </p>
          <div className="mt-2 h-24 overflow-y-auto">
            <TokenSubjects tokens={entry.tokens} />
          </div>
        </div>
        <div className="grid gap-2">
          <Button variant="outline" disabled={pending !== null || failure !== null} onClick={() => void cancel(false)}>
            <SteadyLabel
              labels={["Cancel voucher only", "Cancelling…"]}
              shown={pending === "stop" ? "Cancelling…" : "Cancel voucher only"}
            />
          </Button>
          <Button
            variant="destructive"
            disabled={pending !== null || failure !== null}
            onClick={() => void cancel(true)}
          >
            <SteadyLabel
              labels={["Cancel and revoke", "Revoking…"]}
              shown={pending === "revoke" ? "Revoking…" : "Cancel and revoke"}
            />
          </Button>
          <p className="min-h-16 text-sm" aria-live="polite">
            {failure ? (
              <span className="text-destructive" role="alert">
                {failure.revoke ? "Cancel and revoke. " : "Cancel voucher only. "}
                {failure.message}
              </span>
            ) : (
              "The result shows which tokens are revoked and the subjects they went to."
            )}
          </p>
        </div>
        <AlertDialogFooter>
          <AlertDialogCancel disabled={pending !== null}>Back to voucher</AlertDialogCancel>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
