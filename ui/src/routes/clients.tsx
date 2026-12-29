import { type UseQueryResult, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { BanIcon, CheckIcon, CircleAlertIcon, PlusIcon, RotateCwIcon, Trash2Icon } from "lucide-react";
import { type ReactNode, useId, useState } from "react";
import { toast } from "sonner";
import { CopyButton } from "@/components/copy-button";
import { Field } from "@/components/field";
import { PageHeading, Section } from "@/components/page";
import { SetApart } from "@/components/set-apart";
import { SteadyLabel } from "@/components/steady-label";
import { SummaryRow } from "@/components/summary-row";
import { useFieldErrors } from "@/components/terms-fields";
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
import { Input } from "@/components/ui/input";
import { VisibleText } from "@/components/visible-text";
import { ApiError, api, type ClientCa, type ClientKey, describeError } from "@/lib/api";
import { clientNameError } from "@/lib/client-form";
import { clientCasQuery, clientKeysQuery } from "@/lib/queries";
import { formatDateTime } from "@/lib/time";
import { sentence } from "@/lib/token-form";

/** The clients that every operator trusts: by the CA that signs their certificates, or by a key of their own. */
export function ClientsView() {
  const cas = useQuery(clientCasQuery);
  const keys = useQuery(clientKeysQuery);
  return (
    <>
      <PageHeading title="Clients">
        <Button asChild>
          <Link to="/clients/add-ca">
            <PlusIcon aria-hidden />
            Add CA
          </Link>
        </Button>
      </PageHeading>
      <p className="text-muted-foreground -mt-2 mb-6 max-w-prose">
        A client is a place where agents run. It can submit requests once an operator trusts the CA that signs its SSH
        certificate, or approves its key. Every operator shares this list.
      </p>
      <div className="flex flex-col gap-6">
        <Section title="Trusted CAs">
          <Loaded query={cas} what="CAs">
            {(entries) =>
              entries.length === 0 ? (
                <p className="text-muted-foreground">
                  No CA is trusted. Clients with a certificate cannot submit requests until you add the CA that signed
                  it.
                </p>
              ) : (
                <ul aria-label="Trusted CAs" className="divide-y">
                  {entries.map((ca) => (
                    <CaItem key={ca.id} ca={ca} />
                  ))}
                </ul>
              )
            }
          </Loaded>
        </Section>
        <Section title="Individual keys">
          <Loaded query={keys} what="keys">
            {(entries) => <KeyGroups entries={entries} />}
          </Loaded>
        </Section>
      </div>
    </>
  );
}

/** What the query found, or that it is loading or failed. */
function Loaded<Data>({
  query,
  what,
  children,
}: {
  query: UseQueryResult<Data>;
  what: string;
  children: (data: Data) => ReactNode;
}) {
  if (query.isPending)
    return (
      <div role="status" aria-busy="true" aria-label={`Loading ${what}`}>
        <div className="bg-muted mb-3 h-6 w-64 max-w-full animate-pulse rounded" />
        <div className="bg-muted h-4 w-96 max-w-full animate-pulse rounded" />
      </div>
    );
  if (query.isError)
    return (
      <Alert variant="destructive">
        <AlertTitle>The {what} could not be loaded</AlertTitle>
        <AlertDescription>
          <p>{describeError(query.error)}</p>
          <Button variant="outline" size="sm" className="mt-2" onClick={() => query.refetch()}>
            <RotateCwIcon aria-hidden />
            Try again
          </Button>
        </AlertDescription>
      </Alert>
    );
  return children(query.data);
}

const isGone = (error: unknown) => error instanceof ApiError && error.status === 404;

/** Reports a change that was not made. The error stays until it is dismissed. */
const notDone = (what: string, error: unknown, gone: string) =>
  toast.error(`${what} ${isGone(error) ? gone : describeError(error)}`, { duration: Infinity });

function CaItem({ ca }: { ca: ClientCa }) {
  const headingId = useId();
  const queryClient = useQueryClient();
  const reload = () => queryClient.invalidateQueries({ queryKey: clientCasQuery.queryKey });
  const removed = async () => {
    await reload();
    toast.success(
      <span>
        Removed <VisibleText text={ca.label} />. Certificates it signed no longer work.
      </span>,
    );
  };

  const refresh = useMutation({
    mutationFn: () => api.refreshClientCa(ca.id),
    onSuccess: (now) => {
      toast.success(
        <span>
          Fetched the key of <VisibleText text={ca.label} />.{" "}
          {now.fingerprint === ca.fingerprint
            ? "It is the same key."
            : "It is a new key, and the old one stopped working."}
        </span>,
      );
      return reload();
    },
    onError: (error) => {
      // Any other failure shows beside the key that is kept.
      if (isGone(error)) notDone("The key was not fetched.", error, "Another operator removed this CA.");
      return reload();
    },
  });
  const remove = useMutation({
    mutationFn: () => api.removeClientCa(ca.id),
    onSuccess: removed,
    onError: (error) => {
      if (isGone(error)) return removed();
      notDone("The CA was not removed.", error, "");
      return reload();
    },
  });

  return (
    <li aria-labelledby={headingId} className="py-5 first:pt-0 last:pb-0">
      <h3 id={headingId} className="mb-3 font-semibold wrap-anywhere">
        <VisibleText text={ca.label} />
      </h3>
      <Facts>
        <SummaryRow term="Source">
          {ca.url === null ? "Pasted public key" : <span className="font-mono text-sm break-all">{ca.url}</span>}
        </SummaryRow>
        <KeyRows entry={ca} />
        <SummaryRow term="Allowed principals">
          {ca["allowed-principals"] === null ? (
            "Any"
          ) : (
            <span className="font-mono text-sm">{ca["allowed-principals"].join(", ")}</span>
          )}
        </SummaryRow>
        {ca["last-fetched-at"] && <SummaryRow term="Last fetched">{formatDateTime(ca["last-fetched-at"])}</SummaryRow>}
        <Decided term="Added" at={ca["created-at"]} by={ca["created-by"]} />
      </Facts>
      {refresh.isError && !isGone(refresh.error) && (
        <Alert variant="destructive" className="mt-4 max-w-3xl">
          <CircleAlertIcon aria-hidden />
          <AlertTitle className="line-clamp-none">The key was not fetched, so the one above stays trusted</AlertTitle>
          <AlertDescription>
            <p>
              {refresh.error instanceof ApiError && refresh.error.code === "client-ca-exists"
                ? "The URL now serves the key of another CA on this list."
                : describeError(refresh.error)}
            </p>
          </AlertDescription>
        </Alert>
      )}
      <div className="mt-4 flex flex-wrap items-start gap-y-2">
        {ca.source === "url" && (
          <Button
            variant="outline"
            size="sm"
            disabled={refresh.isPending || remove.isPending}
            onClick={() => refresh.mutate()}
          >
            <SteadyLabel
              icon={<RotateCwIcon aria-hidden />}
              labels={["Refresh", "Refreshing…"]}
              shown={refresh.isPending ? "Refreshing…" : "Refresh"}
            />
          </Button>
        )}
        <Apart when={ca.source === "url"}>
          <ConfirmButton
            icon={<Trash2Icon aria-hidden />}
            label="Remove"
            pendingLabel="Removing…"
            isPending={remove.isPending}
            disabled={refresh.isPending}
            title={
              <>
                Remove <VisibleText text={ca.label} />?
              </>
            }
            fingerprint={ca.fingerprint}
            confirmLabel="Remove CA"
            onConfirm={() => remove.mutate()}
          >
            Clients with a certificate from this CA can no longer submit or collect requests, unless an operator adds it
            again. Tokens they already hold stay valid.
          </ConfirmButton>
        </Apart>
      </div>
    </li>
  );
}

/** Sets a destructive action apart from the others, when there are any. */
const Apart = ({ when, children }: { when: boolean; children: ReactNode }) =>
  when ? <SetApart>{children}</SetApart> : children;

function KeyGroups({ entries }: { entries: ClientKey[] }) {
  const of = (status: ClientKey["status"]) => entries.filter((entry) => entry.status === status);
  return (
    <div className="flex flex-col gap-8">
      <KeyGroup
        title="Pending"
        entries={of("pending")}
        empty="No key is waiting. An agent asks for approval of its key with kynes enroll."
        description="Anyone who reaches Kynes can enroll a key and propose any name. Before you approve one, compare its fingerprint with the one on the host that enrolled it, through a separate channel you trust."
      >
        {(entry) => <PendingKey key={entry.id} entry={entry} />}
      </KeyGroup>
      <KeyGroup title="Approved" entries={of("approved")} empty="No key is approved.">
        {(entry) => (
          <KeyItem key={entry.id} entry={entry}>
            <RevokeButton entry={entry} />
          </KeyItem>
        )}
      </KeyGroup>
      <KeyGroup title="Revoked" entries={of("revoked")} empty="No key was revoked.">
        {(entry) => <KeyItem key={entry.id} entry={entry} />}
      </KeyGroup>
    </div>
  );
}

function KeyGroup({
  title,
  description,
  entries,
  empty,
  children,
}: {
  title: string;
  description?: string;
  entries: ClientKey[];
  empty: string;
  children: (entry: ClientKey) => ReactNode;
}) {
  return (
    <div>
      <h3 className="mb-1 font-semibold">{title}</h3>
      {entries.length === 0 ? (
        <p className="text-muted-foreground">{empty}</p>
      ) : (
        <>
          {description && <p className="text-muted-foreground max-w-prose">{description}</p>}
          <ul aria-label={`${title} keys`} className="mt-3 divide-y border-t">
            {entries.map(children)}
          </ul>
        </>
      )}
    </div>
  );
}

function KeyItem({ entry, children }: { entry: ClientKey; children?: ReactNode }) {
  const headingId = useId();
  const pending = entry.status === "pending";
  return (
    <li aria-labelledby={headingId} className="py-5 last:pb-0">
      <h4 id={headingId} className="mb-3 flex flex-wrap items-center gap-x-3 gap-y-1 font-semibold wrap-anywhere">
        {entry.label ?? "No name proposed"}
        {pending && entry.label !== null && <Badge variant="warning">Proposed name, not verified</Badge>}
      </h4>
      <Facts>
        <KeyRows entry={entry} />
        <Decided term="Enrolled" at={entry["created-at"]} />
        <Decided term="Approved" at={entry["approved-at"]} by={entry["approved-by"]} />
        <Decided term="Revoked" at={entry["revoked-at"]} by={entry["revoked-by"]} />
      </Facts>
      {children && <div className="mt-4">{children}</div>}
    </li>
  );
}

function PendingKey({ entry }: { entry: ClientKey }) {
  const queryClient = useQueryClient();
  const [label, setLabel] = useState(entry.label ?? "");
  const { errors, register, show, left, changing } = useFieldErrors();
  const reload = () => queryClient.invalidateQueries({ queryKey: clientKeysQuery.queryKey });
  const check = (text: string) => {
    const error = clientNameError(text);
    return error ? { label: error } : ({} as Record<string, string>);
  };

  const approve = useMutation({
    mutationFn: (sent: string) => api.approveClientKey(entry.id, sent),
    onSuccess: async (approved) => {
      await reload();
      toast.success(`Approved ${approved.label}. It can now submit requests.`);
    },
    onError: (error) => {
      if (error instanceof ApiError && error.code === "invalid-request" && error.field === "label")
        return void show({ label: sentence(error.message) }, ["label"]);
      notDone("The key was not approved.", error, "Another operator rejected it.");
      return reload();
    },
  });
  const rejected = async () => {
    await reload();
    toast.success("Rejected the key. It can enroll again.");
  };
  const reject = useMutation({
    mutationFn: () => api.rejectClientKey(entry.id),
    onSuccess: rejected,
    onError: (error) => {
      if (isGone(error)) return rejected();
      notDone("The key was not rejected.", error, "");
      return reload();
    },
  });

  function onApprove(event: React.FormEvent) {
    event.preventDefault();
    if (approve.isPending || reject.isPending || show(check(label), ["label"])) return;
    approve.mutate(label);
  }

  return (
    <KeyItem entry={entry}>
      <form noValidate onSubmit={onApprove}>
        <fieldset
          disabled={approve.isPending || reject.isPending}
          className="flex min-w-0 flex-wrap items-start gap-y-3"
        >
          <Field label="Label" hint="The name its requests show." error={errors.label} className="mr-3 w-full sm:w-80">
            {(control) => (
              <Input
                {...control}
                ref={register("label")}
                value={label}
                autoComplete="off"
                autoCapitalize="none"
                spellCheck={false}
                className="font-mono"
                placeholder="build-box"
                onChange={(event) => {
                  setLabel(event.target.value);
                  changing("label");
                }}
                onBlur={(event) => left("label", event, check(label))}
              />
            )}
          </Field>
          <Button type="submit" className="sm:mt-5.5">
            <SteadyLabel
              icon={<CheckIcon aria-hidden />}
              labels={["Approve", "Approving…"]}
              shown={approve.isPending ? "Approving…" : "Approve"}
            />
          </Button>
          <div className="max-sm:basis-full sm:mt-5.5">
            <SetApart>
              <ConfirmButton
                icon={<BanIcon aria-hidden />}
                label="Reject"
                pendingLabel="Rejecting…"
                size="default"
                isPending={reject.isPending}
                title="Reject this key?"
                fingerprint={entry.fingerprint}
                confirmLabel="Reject key"
                onConfirm={() => reject.mutate()}
              >
                This takes the key off the list. Whoever holds it can enroll it again.
              </ConfirmButton>
            </SetApart>
          </div>
        </fieldset>
      </form>
    </KeyItem>
  );
}

function RevokeButton({ entry }: { entry: ClientKey }) {
  const queryClient = useQueryClient();
  const reload = () => queryClient.invalidateQueries({ queryKey: clientKeysQuery.queryKey });
  const revoke = useMutation({
    mutationFn: () => api.revokeClientKey(entry.id),
    onSuccess: async () => {
      await reload();
      toast.success(`Revoked the key of ${entry.label}.`);
    },
    onError: (error) => {
      notDone("The key was not revoked.", error, "It is not on the list any more.");
      return reload();
    },
  });
  return (
    <ConfirmButton
      icon={<BanIcon aria-hidden />}
      label="Revoke"
      pendingLabel="Revoking…"
      isPending={revoke.isPending}
      title={`Revoke the key of ${entry.label}?`}
      fingerprint={entry.fingerprint}
      confirmLabel="Revoke key"
      onConfirm={() => revoke.mutate()}
    >
      Revoking is permanent. Nobody can submit or collect requests with this key again, and it cannot be enrolled again.
      Tokens that were already issued stay valid.
    </ConfirmButton>
  );
}

const Facts = ({ children }: { children: ReactNode }) => (
  <dl className="grid gap-x-6 gap-y-2 sm:grid-cols-[9rem_minmax(0,1fr)]">{children}</dl>
);

function KeyRows({ entry }: { entry: Pick<ClientKey, "fingerprint" | "public-key"> }) {
  return (
    <>
      <SummaryRow term="Fingerprint">
        <span className="flex flex-wrap items-center gap-x-3 gap-y-2">
          <code className="font-mono text-sm break-all">{entry.fingerprint}</code>
          <CopyButton value={entry.fingerprint} label="fingerprint" className="sm:-my-1.5" />
        </span>
      </SummaryRow>
      <SummaryRow term="Public key">
        <code className="font-mono text-sm break-all">{entry["public-key"]}</code>
      </SummaryRow>
    </>
  );
}

/** When something was done and by whom, once it was. */
function Decided({ term, at, by }: { term: string; at: string | null; by?: string | null }) {
  if (at === null) return null;
  return (
    <SummaryRow term={term}>
      {formatDateTime(at)}
      {by && ` by ${by}`}
    </SummaryRow>
  );
}

/** A button that takes trust away, once the operator confirms it with the fingerprint in view. */
function ConfirmButton({
  icon,
  label,
  pendingLabel,
  size = "sm",
  isPending,
  disabled = false,
  title,
  fingerprint,
  confirmLabel,
  onConfirm,
  children,
}: {
  icon: ReactNode;
  label: string;
  pendingLabel: string;
  size?: "sm" | "default";
  isPending: boolean;
  disabled?: boolean;
  title: ReactNode;
  fingerprint: string;
  confirmLabel: string;
  onConfirm: () => void;
  children: ReactNode;
}) {
  return (
    <AlertDialog>
      <AlertDialogTrigger asChild>
        <Button
          type="button"
          variant="outline"
          size={size}
          className="text-destructive"
          disabled={isPending || disabled}
        >
          <SteadyLabel icon={icon} labels={[label, pendingLabel]} shown={isPending ? pendingLabel : label} />
        </Button>
      </AlertDialogTrigger>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{title}</AlertDialogTitle>
          <AlertDialogDescription>
            {children}
            <span className="text-foreground mt-3 block">
              Fingerprint: <code className="font-mono break-all">{fingerprint}</code>
            </span>
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>Cancel</AlertDialogCancel>
          <AlertDialogAction onClick={onConfirm}>{confirmLabel}</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
