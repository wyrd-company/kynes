import { useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { CircleAlertIcon, EyeIcon } from "lucide-react";
import { type FocusEvent, type FormEvent, useEffect, useRef, useState } from "react";
import { BackLink, FormBackButton } from "@/components/back-link";
import { DenyButton } from "@/components/deny-button";
import { Field } from "@/components/field";
import { PageHeading, Section } from "@/components/page";
import { RequestClient } from "@/components/request-client";
import { RequestStatusBadge } from "@/components/request-status";
import { NewTemplateEditor } from "@/components/save-as-template";
import { SetApart } from "@/components/set-apart";
import { SourceMark } from "@/components/source-mark";
import { SteadyLabel } from "@/components/steady-label";
import { DurationChoice, Hidden, OperatorChoice, rowOrder, TermsRows, useFieldErrors } from "@/components/terms-fields";
import { DirectiveList, GrantList } from "@/components/token-contents";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { VisibleText } from "@/components/visible-text";
import { VoucherLimitsSummary } from "@/components/voucher-contents";
import { ApiError, api, describeError, type VoucherRequestEntry, type VoucherTerms } from "@/lib/api";
import { requestQuery, useMe } from "@/lib/queries";
import { sessionEnded } from "@/lib/session";
import { lifetimeText } from "@/lib/template-form";
import { subjectKindLabel } from "@/lib/terms";
import { formatDateTime, formatDuration } from "@/lib/time";
import {
  toVoucher,
  type VoucherForm,
  voucherErrorKey,
  voucherErrors,
  voucherRequestForm,
  voucherTemplate,
} from "@/lib/voucher-form";

interface Preview {
  form: VoucherForm;
  terms: VoucherTerms;
  datalog: string;
}

export function VoucherRequestDetail({ entry }: { entry: VoucherRequestEntry }) {
  const { id, requested } = entry;
  const queryClient = useQueryClient();
  const me = useMe();
  const operator = me.data?.operator ?? "";
  const [initial] = useState(() => voucherRequestForm(requested));
  const [form, setForm] = useState(initial.form);
  const [preview, setPreview] = useState<Preview>();
  const [working, setWorking] = useState<"preview" | "approve" | "deny">();
  const [message, setMessage] = useState<string>();
  const [checkAgain, setCheckAgain] = useState(false);
  const [confirmed, setConfirmed] = useState(false);
  const [editingTemplate, setEditingTemplate] = useState(false);
  const templateDraft = useRef(voucherTemplate(form));
  const templateSource = useRef<VoucherForm | undefined>(undefined);
  const inFlight = useRef(false);
  const previewHeading = useRef<HTMLHeadingElement>(null);
  const notice = useRef<HTMLDivElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const { errors, register, show, left, changing } = useFieldErrors();
  const current = preview?.form === form ? preview : undefined;
  const locked = working !== undefined || checkAgain;
  const order = [
    "label",
    "operator-choice",
    ...rowOrder(form.rows),
    "lifetime",
    "validFor",
    "date",
    "maxTokens",
    "form",
  ];
  const requester = requested["requested-by"];
  const template = requested.template;
  const supplied = new Set(template?.supplied);
  const from = (field: string) => (template ? (supplied.has(field) ? "agent" : "template") : undefined);
  const missingLimit = form.validFor === "none" && !form.maxTokens.trim();

  useEffect(() => {
    if (preview) previewHeading.current?.focus();
  }, [preview]);
  useEffect(() => {
    if (message) notice.current?.focus();
    else if (confirmed || entry.status !== "pending") heading.current?.focus();
  }, [message, confirmed, entry.status]);

  function update(change: Partial<VoucherForm>, ...fields: string[]) {
    changing(...fields);
    setForm((old) => ({ ...old, ...change }));
  }

  function leftField(key: string, event: FocusEvent) {
    // Keep a refusal in view until its field changes, and keep action buttons still while they are pressed.
    if (!errors[key] && !(event.relatedTarget instanceof HTMLButtonElement)) {
      left(key, event, voucherErrors(form, new Date()));
    }
  }

  async function previewVoucher(event: FormEvent) {
    event.preventDefault();
    if (inFlight.current || checkAgain) return;
    if (show(voucherErrors(form, new Date()), order)) return;
    inFlight.current = true;
    setWorking("preview");
    setMessage(undefined);
    try {
      const terms = toVoucher(form);
      const { datalog } = await api.previewVoucher(terms);
      setPreview({ form, terms, datalog });
    } catch (error) {
      if (error instanceof ApiError && error.signedOut) return sessionEnded();
      setPreview(undefined);
      const field = error instanceof ApiError ? error.field : undefined;
      show({ [voucherErrorKey(field, form)]: describeError(error) }, order);
    } finally {
      inFlight.current = false;
      setWorking(undefined);
    }
  }

  async function remember(updated: VoucherRequestEntry) {
    await queryClient.cancelQueries({
      queryKey: requestQuery(id).queryKey,
      exact: true,
    });
    queryClient.setQueryData(requestQuery(id).queryKey, updated);
    void queryClient.invalidateQueries({ queryKey: ["requests", "pending"] });
    void queryClient.invalidateQueries({ queryKey: ["requests", "all"] });
    void queryClient.invalidateQueries({ queryKey: ["vouchers"] });
  }

  async function reloadDecision() {
    try {
      const found = await api.request(id);
      if (found.kind !== "voucher") throw new Error("The request kind changed");
      await remember(found);
      setCheckAgain(false);
      return found.status;
    } catch (error) {
      if (error instanceof ApiError && error.signedOut) return sessionEnded();
      setCheckAgain(true);
      return undefined;
    }
  }

  async function decide(action: "approve" | "deny") {
    if (inFlight.current || checkAgain || entry.status !== "pending") return;
    if (action === "approve" && (!current || !me.data?.["has-keypair"])) return;
    inFlight.current = true;
    setWorking(action);
    setMessage(undefined);
    try {
      const result =
        action === "approve" && current
          ? (await api.approveVoucherRequest(id, current.terms)).request
          : await api.denyRequest(id);
      if (result?.kind !== "voucher" || result.status !== (action === "approve" ? "approved" : "denied")) {
        throw new Error("The decision reply did not contain the decided request");
      }
      setConfirmed(true);
      await remember(result);
    } catch (error) {
      if (error instanceof ApiError && error.signedOut) return sessionEnded();
      setPreview(undefined);
      if (error instanceof ApiError && error.status === 422) {
        show({ [voucherErrorKey(error.field, form)]: describeError(error) }, order);
        return;
      }
      if (error instanceof ApiError && error.status < 500 && ![0, 404, 409].includes(error.status)) {
        setMessage(describeError(error));
        return;
      }
      const status = await reloadDecision();
      setMessage(
        status === undefined
          ? "Kynes could not confirm the decision. Check the request again before acting."
          : status === "pending"
            ? `${describeError(error)} The request is still pending.`
            : "Kynes checked the request again and found the decision shown here.",
      );
    } finally {
      inFlight.current = false;
      setWorking(undefined);
    }
  }

  if (editingTemplate && entry.status === "pending")
    return (
      <>
        <FormBackButton onClick={() => setEditingTemplate(false)}>Back to the request</FormBackButton>
        <PageHeading title="Save as template" />
        <NewTemplateEditor
          initialForm={templateDraft.current}
          keep={templateDraft}
          intro={<p>Save these terms and limits for reuse. Empty the grant values that vary.</p>}
          onSaved={() => {
            templateSource.current = undefined;
            setEditingTemplate(false);
          }}
        />
      </>
    );

  return (
    <>
      <BackLink to="/requests">Back to requests</BackLink>
      <PageHeading title={entry.status === "pending" ? "Review voucher request" : "Voucher request"}>
        <RequestStatusBadge status={entry.status} />
      </PageHeading>
      {message && (
        <Alert ref={notice} tabIndex={-1} variant="warning" className="mb-6">
          <CircleAlertIcon aria-hidden />
          <AlertTitle>Voucher request decision</AlertTitle>
          <AlertDescription className="text-base">
            <p>{message}</p>
            {checkAgain && (
              <Button
                variant="outline"
                onClick={async () => {
                  const status = await reloadDecision();
                  if (status)
                    setMessage(
                      status === "pending" ? "The request is still pending." : "Kynes found the decision shown here.",
                    );
                  else notice.current?.focus();
                }}
              >
                Check request again
              </Button>
            )}
          </AlertDescription>
        </Alert>
      )}
      <div className="grid min-w-0 gap-6">
        {entry.status === "pending" ? (
          <Section title="Proposal">
            <div className="grid min-w-0 gap-5 md:grid-cols-2">
              <div className="grid min-w-0 content-start gap-2">
                <h3 className="font-semibold">Requested by</h3>
                <p className="wrap-anywhere font-semibold">
                  {subjectKindLabel(requester.kind)} <VisibleText className="font-mono" text={requester.id} />
                  <span className="font-normal"> (as stated by the requester)</span>
                </p>
                <p className="wrap-anywhere">
                  <RequestClient client={entry.client} /> · Submitted {formatDateTime(entry["created-at"])}
                </p>
                <p>Whoever holds the voucher can use it from any configured client to get tokens on these terms.</p>
                {template ? (
                  <p>
                    Started from <VisibleText className="font-mono" text={template.name} /> revision {template.revision}
                    . Fields marked “From agent” were supplied by the requester.
                  </p>
                ) : (
                  <p>The agent wrote the whole proposal.</p>
                )}
                {template?.owner && (
                  <p>
                    If you approve, the agent can read the approved terms, including those you keep from your personal
                    template.
                  </p>
                )}
              </div>
              <div className="grid min-w-0 content-start gap-2 border-t pt-4 md:border-t-0 md:border-l md:pt-0 md:pl-5">
                <h3 className="font-semibold">
                  <VisibleText text={requested.label} />
                </h3>
                <TermsSummary terms={requested} operator={operator} fromApproval />
              </div>
            </div>
          </Section>
        ) : (
          <Section title={entry.status === "denied" ? "Request denied" : "Voucher approved"}>
            <div className="grid gap-3">
              <h3 ref={heading} tabIndex={-1} className="font-semibold wrap-anywhere">
                <VisibleText text={(entry.approved ?? requested).label} />
              </h3>
              <p className="wrap-anywhere">
                Requested by {subjectKindLabel(requester.kind)}{" "}
                <VisibleText className="font-mono" text={requester.id} /> (as stated)
              </p>
              <p>
                <RequestClient client={entry.client} />
              </p>
              {entry["decided-by"] && entry["decided-at"] && (
                <p>
                  {entry.status === "denied" ? "Denied" : "Approved"} by {entry["decided-by"]} ·{" "}
                  {formatDateTime(entry["decided-at"])}
                </p>
              )}
              {entry.status === "denied" ? (
                <p>The agent cannot use this voucher.</p>
              ) : (
                <p>The agent can collect the voucher with Kynes.</p>
              )}
              {entry["voucher-id"] && (
                <Button asChild className="justify-self-start">
                  <Link to="/vouchers/$id" params={{ id: entry["voucher-id"] }}>
                    View voucher
                  </Link>
                </Button>
              )}
            </div>
          </Section>
        )}
        {entry.status === "pending" ? (
          <form noValidate onSubmit={previewVoucher}>
            <fieldset disabled={locked} className="grid min-w-0 gap-6">
              <Section title="What each token grants">
                <div className="grid gap-3">
                  <Field
                    label={
                      <>
                        Label <SourceMark source={initial.source?.label} />
                      </>
                    }
                    error={errors.label}
                  >
                    {(control) => (
                      <Input
                        {...control}
                        ref={register("label")}
                        value={form.label}
                        autoComplete="off"
                        onChange={(event) => update({ label: event.target.value }, "label")}
                        onBlur={(event) => leftField("label", event)}
                      />
                    )}
                  </Field>
                  <Hidden text={form.label} />
                  <OperatorChoice
                    operator={operator}
                    form={form}
                    update={(change) => update(change, "operator-choice")}
                    error={errors["operator-choice"]}
                    register={register}
                    source={initial.source?.choice}
                  />
                  <TermsRows
                    rows={form.rows}
                    setRows={(change) => setForm((old) => ({ ...old, rows: change(old.rows) }))}
                    errors={errors}
                    register={register}
                    changing={changing}
                    left={leftField}
                    reserveSources={Boolean(template)}
                  />
                </div>
              </Section>
              <Section title="How long each token lasts">
                <DurationChoice
                  legend={
                    <>
                      Time to live <SourceMark source={initial.source?.lifetime} />
                    </>
                  }
                  value={form.lifetime}
                  other={form.otherLifetime}
                  others={[{ value: "none", label: "No expiry" }]}
                  onChange={(lifetime) => update({ lifetime }, "lifetime")}
                  error={errors.lifetime}
                  errorRef={register("lifetime")}
                  hint="Counted from when each token is signed."
                />
              </Section>
              <Section title="Voucher limits">
                <div className="grid gap-4">
                  {missingLimit && (
                    <p className="font-semibold">
                      Set at least one limit to approve. Either a time limit or a maximum number of tokens is enough.
                    </p>
                  )}
                  <DurationChoice
                    legend={
                      <>
                        The voucher can be used for{" "}
                        <SourceMark
                          source={
                            requested.limits?.["expires-at"]
                              ? from("limits.expires-at")
                              : requested.limits?.["valid-for-seconds"]
                                ? from("limits.valid-for-seconds")
                                : undefined
                          }
                        />
                      </>
                    }
                    value={form.validFor}
                    other={form.otherValidFor}
                    others={[
                      { value: "date", label: "Until a date" },
                      { value: "none", label: "No time limit" },
                    ]}
                    onChange={(validFor) => update({ validFor, exactExpiresAt: undefined }, "validFor", "date")}
                    error={errors.validFor}
                    errorRef={register("validFor")}
                    hint="A duration starts when you approve."
                  >
                    {form.validFor === "date" && (
                      <Field label="Last date and time it can be used" className="mt-3 max-w-xs" error={errors.date}>
                        {(control) => (
                          <Input
                            {...control}
                            ref={register("date")}
                            type="datetime-local"
                            value={form.date}
                            onChange={(event) =>
                              update(
                                {
                                  date: event.target.value,
                                  exactExpiresAt: undefined,
                                },
                                "date",
                              )
                            }
                            onBlur={(event) => leftField("date", event)}
                          />
                        )}
                      </Field>
                    )}
                  </DurationChoice>
                  <Field
                    label={
                      <>
                        Most tokens it yields{" "}
                        <SourceMark source={requested.limits?.["max-tokens"] ? from("limits.max-tokens") : undefined} />
                      </>
                    }
                    hint="Leave empty for no count limit."
                    error={errors.maxTokens}
                    className="max-w-xs"
                  >
                    {(control) => (
                      <Input
                        {...control}
                        ref={register("maxTokens")}
                        inputMode="numeric"
                        autoComplete="off"
                        value={form.maxTokens}
                        onChange={(event) => update({ maxTokens: event.target.value }, "maxTokens", "validFor")}
                        onBlur={(event) => leftField("maxTokens", event)}
                      />
                    )}
                  </Field>
                </div>
              </Section>
              {errors.form && (
                <p ref={register("form")} role="alert" tabIndex={-1} className="text-destructive">
                  {errors.form}
                </p>
              )}
              <div className="flex flex-wrap items-center gap-3">
                <Button type="submit" variant={current ? "outline" : "default"}>
                  <SteadyLabel
                    icon={<EyeIcon aria-hidden />}
                    labels={["Preview", "Previewing…", "Preview again"]}
                    shown={working === "preview" ? "Previewing…" : preview ? "Preview again" : "Preview"}
                  />
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => {
                    if (templateSource.current !== form) templateDraft.current = voucherTemplate(form);
                    templateSource.current = form;
                    setEditingTemplate(true);
                  }}
                >
                  Save as template
                </Button>
                <SetApart>
                  <DenyButton
                    kind="voucher"
                    label={requested.label}
                    isPending={working === "deny"}
                    disabled={locked}
                    onConfirm={() => void decide("deny")}
                  />
                </SetApart>
              </div>
              {preview && !current && <p role="status">The form changed. Preview it again before approving.</p>}
            </fieldset>
          </form>
        ) : (
          <Section title={entry.approved ? "Approved terms and limits" : "Proposed terms and limits"}>
            <TermsSummary terms={entry.approved ?? requested} operator={entry["decided-by"] ?? operator} />
          </Section>
        )}
        {entry.status === "pending" && current && (
          <Section title="Approval">
            <div className="grid min-w-0 gap-3">
              <h3 ref={previewHeading} tabIndex={-1} className="font-semibold">
                Voucher preview
              </h3>
              <p>
                <VisibleText text={current.terms.label} />
              </p>
              <TermsSummary terms={current.terms} operator={operator} fromApproval />
              <p>
                Example of a token signed now for <code>other:example</code>.
              </p>
              <pre className="bg-muted/50 rounded-md border p-4 font-mono text-sm wrap-anywhere whitespace-pre-wrap">
                <VisibleText text={current.datalog.replace(/\n$/, "")} multiline />
              </pre>
              <p>
                Whoever holds the voucher can get tokens on these terms. The requester can collect it after you approve.
              </p>
              {me.data && !me.data["has-keypair"] && (
                <p>
                  <Link to="/key" target="_blank" rel="noopener" className="underline underline-offset-4">
                    Create your keypair (opens in a new tab)
                  </Link>{" "}
                  to approve this voucher.
                </p>
              )}
              <Button
                className="justify-self-start"
                disabled={locked || !me.data?.["has-keypair"]}
                onClick={() => void decide("approve")}
              >
                <SteadyLabel
                  labels={["Approve voucher", "Approving…"]}
                  shown={working === "approve" ? "Approving…" : "Approve voucher"}
                />
              </Button>
            </div>
          </Section>
        )}
      </div>
    </>
  );
}

function TermsSummary({
  terms,
  operator,
  fromApproval = false,
}: {
  terms: VoucherRequestEntry["requested"] | VoucherTerms;
  operator: string;
  fromApproval?: boolean;
}) {
  const duration = terms.limits?.["valid-for-seconds"];
  const limits = {
    "max-tokens": terms.limits?.["max-tokens"] ?? null,
    "valid-for-seconds": duration ?? null,
    "expires-at": terms.limits?.["expires-at"] ?? null,
  };
  return (
    <div className="grid min-w-0 gap-2">
      <GrantList operator={operator} choice={terms["operator-choice"]} grants={terms.grants} />
      <DirectiveList directives={terms.directives} />
      <p>Time to live per token · {lifetimeText(terms)}</p>
      {limits["max-tokens"] === null && limits["valid-for-seconds"] === null && limits["expires-at"] === null ? (
        <p>No voucher limit proposed.</p>
      ) : fromApproval && duration != null ? (
        <ul className="grid gap-1">
          <li>
            {limits["max-tokens"] === null
              ? "No count limit"
              : `At most ${limits["max-tokens"]} ${limits["max-tokens"] === 1 ? "token" : "tokens"}`}
          </li>
          <li>Usable for {formatDuration(duration)} from approval</li>
        </ul>
      ) : (
        <VoucherLimitsSummary limits={limits} />
      )}
    </div>
  );
}
