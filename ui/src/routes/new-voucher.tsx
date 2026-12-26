import { onlineManager, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { CircleAlertIcon, EyeIcon } from "lucide-react";
import {
  type FocusEvent,
  type FormEvent,
  type RefObject,
  useEffect,
  useId,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { flushSync } from "react-dom";
import { toast } from "sonner";
import { BackLink, FormBackButton } from "@/components/back-link";
import { CopyButton } from "@/components/copy-button";
import { Field } from "@/components/field";
import { LoadedNow } from "@/components/loaded-now";
import { PageHeading, Section } from "@/components/page";
import { NewTemplateEditor } from "@/components/save-as-template";
import { SteadyLabel } from "@/components/steady-label";
import { SummaryRow } from "@/components/summary-row";
import { TemplatePicker } from "@/components/template-picker";
import { DurationChoice, Hidden, OperatorChoice, rowOrder, TermsRows, useFieldErrors } from "@/components/terms-fields";
import { DirectiveList, GrantList } from "@/components/token-contents";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { VisibleText } from "@/components/visible-text";
import { VoucherLimitsSummary } from "@/components/voucher-contents";
import { ApiError, api, type CreatedVoucher, describeError, type Template, type VoucherTerms } from "@/lib/api";
import { meQuery, templateQuery, useMe, vouchersQuery } from "@/lib/queries";
import { sessionEnded } from "@/lib/session";
import { useStillHere } from "@/lib/still-here";
import { lifetimeText, type TemplateForm } from "@/lib/template-form";
import { formatDateTime } from "@/lib/time";
import {
  matchesVoucher,
  toVoucher,
  type VoucherForm,
  voucherErrorKey,
  voucherErrors,
  voucherForm,
  voucherTemplate,
} from "@/lib/voucher-form";

export function NewVoucherView({ template }: { template?: string }) {
  if (!template) return <NewVoucher />;
  return (
    <LoadedNow
      query={templateQuery(template)}
      title="New voucher"
      missing={{
        title: "Template not found",
        text: "It has been deleted, or you cannot see it.",
        action: <Link to="/vouchers/new">Start blank</Link>,
      }}
    >
      {(found) => <NewVoucher template={found} />}
    </LoadedNow>
  );
}

interface Preview {
  form: VoucherForm;
  terms: VoucherTerms;
  datalog: string;
}

function NewVoucher({ template }: { template?: Template }) {
  const me = useMe();
  const queryClient = useQueryClient();
  const operator = me.data?.operator ?? "";
  const [form, setForm] = useState(() => voucherForm(template));
  const latestForm = useRef(form);
  latestForm.current = form;
  const [picked, setPicked] = useState(() => (template ? { template, before: voucherForm(), filled: form } : null));
  const [pickerError, setPickerError] = useState<string>();
  const [preview, setPreview] = useState<Preview | null>(null);
  const labelControl = useRef<HTMLInputElement>(null);
  const previewHeading = useRef<HTMLHeadingElement>(null);
  const [pending, setPending] = useState<"preview" | "create" | null>(null);
  const inFlight = useRef(false);
  const [createError, setCreateError] = useState<string>();
  const [refused, setRefused] = useState(false);
  const [uncertain, setUncertain] = useState<VoucherTerms>();
  const outcome = useRef<HTMLDivElement>(null);
  const [created, setCreated] = useState<CreatedVoucher | null>(null);
  const [lostText, setLostText] = useState(false);
  const documentVisit = useRef(0);
  const creating = useRef(false);
  const revealed = useRef(false);
  const here = useStillHere();
  const [editingTemplate, setEditingTemplate] = useState(false);
  const templateDraft = useRef<TemplateForm>(voucherTemplate(form));
  const templateSource = useRef<VoucherForm | null>(null);
  const { errors, register, show, left, changing, clear } = useFieldErrors();
  const current = preview?.form === form ? preview : null;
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

  useEffect(() => {
    if (uncertain || createError) outcome.current?.focus();
  }, [uncertain, createError]);

  useEffect(() => {
    if (preview) previewHeading.current?.focus();
  }, [preview]);

  useEffect(() => {
    // A full-page navigation can freeze this document in the browser's back/forward cache.
    // Clear the text before the freeze and ignore an answer whose request left with it.
    const drop = () => {
      documentVisit.current += 1;
      if (revealed.current || creating.current) {
        revealed.current = false;
        flushSync(() => {
          setCreated(null);
          setLostText(true);
        });
      }
    };
    window.addEventListener("pagehide", drop);
    return () => {
      window.removeEventListener("pagehide", drop);
    };
  }, []);

  function update(change: Partial<VoucherForm>, ...fields: string[]) {
    changing(...fields);
    setForm((old) => ({ ...old, ...change }));
  }

  function leftField(key: string, event: FocusEvent) {
    left(key, event, voucherErrors(form, new Date()));
  }

  async function previewVoucher(event: FormEvent) {
    event.preventDefault();
    if (inFlight.current) return;
    if (show(voucherErrors(form, new Date()), order)) return;
    const terms = toVoucher(form);
    inFlight.current = true;
    setPending("preview");
    try {
      const { datalog } = await api.previewVoucher(terms);
      setPreview({ form, terms, datalog });
      setRefused(false);
      setCreateError(undefined);
    } catch (error) {
      if (error instanceof ApiError && error.signedOut) return sessionEnded();
      setPreview(null);
      const field = error instanceof ApiError ? error.field : undefined;
      show({ [voucherErrorKey(field, form)]: describeError(error) }, order);
    } finally {
      inFlight.current = false;
      setPending(null);
    }
  }

  async function create() {
    if (!current || inFlight.current || refused || uncertain || !me.data?.["has-keypair"]) return;
    inFlight.current = true;
    creating.current = true;
    const visit = documentVisit.current;
    setPending("create");
    setCreateError(undefined);
    let sent = false;
    const terms = current.terms;
    function unanswered() {
      if (queryClient.getQueryData(meQuery.queryKey)?.operator !== operator) return;
      if (here.current) {
        setUncertain(terms);
      } else {
        toast.warning("The voucher you left may have been created.", {
          duration: Infinity,
          description: (
            <Link className="underline" to="/vouchers" search={{ all: true }}>
              See all vouchers
            </Link>
          ),
        });
      }
    }
    try {
      const result = await api.createVoucher(terms, {
        onSend: () => {
          sent = true;
        },
      });
      void queryClient.invalidateQueries({ queryKey: ["vouchers"] });
      if (visit !== documentVisit.current) return;
      // Only an identified replacement operator can take away a successful answer.
      // This short read is outside the session query's error handler.
      const active = await api.checkSession(AbortSignal.timeout(2_000)).catch(() => undefined);
      if (visit !== documentVisit.current) return;
      if (typeof active?.operator === "string" && active.operator !== operator) {
        queryClient.setQueryData(meQuery.queryKey, active);
        return;
      }
      if (queryClient.getQueryData(meQuery.queryKey)?.operator !== operator) return;
      if (!result?.voucher?.id || !/^kynes-voucher\.[A-Za-z0-9_-]{43}$/.test(result.text)) {
        unanswered();
        return;
      }
      if (!here.current) {
        toast.warning("The voucher you left is live and its text is gone.", {
          duration: Infinity,
          description: (
            <Link className="underline" to="/vouchers/$id" params={{ id: result.voucher.id }}>
              View voucher
            </Link>
          ),
        });
        return;
      }
      revealed.current = true;
      setCreated(result);
    } catch (error) {
      if (visit !== documentVisit.current) return;
      if (sent && (!(error instanceof ApiError) || error.status === 0 || error.status >= 500)) {
        unanswered();
        return;
      }
      if (!here.current) return;
      if (error instanceof ApiError && error.signedOut) return sessionEnded();
      if (!sent) {
        setCreateError(
          "Kynes could not check your session. The request was never sent and no voucher was created. Check your connection and try again.",
        );
      } else {
        setRefused(true);
        setCreateError(`${describeError(error)} Preview again before creating the voucher.`);
      }
    } finally {
      inFlight.current = false;
      creating.current = false;
      setPending(null);
    }
  }

  if (created && !lostText) return <Created created={created} />;
  if (lostText)
    return (
      <>
        <BackLink to="/vouchers">Back to vouchers</BackLink>
        <PageHeading title="Voucher text is gone" />
        <Section>
          <p className="max-w-prose">
            You left the creation page. A voucher that was created stays live. Find it in the list and cancel it if you
            need a replacement.
          </p>
          <Button asChild className="mt-4">
            <Link to="/vouchers" search={{ all: true }}>
              See all vouchers
            </Link>
          </Button>
        </Section>
      </>
    );
  if (editingTemplate)
    return (
      <>
        <FormBackButton onClick={() => setEditingTemplate(false)}>Back to new voucher</FormBackButton>
        <PageHeading title="Save as template" />
        <NewTemplateEditor
          initialForm={templateDraft.current}
          keep={templateDraft}
          intro={<p>Save these terms and limits for reuse. Empty the grant values that vary.</p>}
          onSaved={() => {
            templateSource.current = null;
            setEditingTemplate(false);
          }}
        />
      </>
    );

  return (
    <>
      <BackLink to="/vouchers">Back to vouchers</BackLink>
      <PageHeading title="New voucher" />
      {me.data && !me.data["has-keypair"] && (
        <Alert variant="info" className="mb-6">
          <AlertTitle>Create a keypair to issue vouchers</AlertTitle>
          <AlertDescription className="max-w-prose">
            <p>
              You can fill in and preview this voucher now.{" "}
              <Link to="/key" target="_blank" rel="noopener" className="underline underline-offset-4">
                Create your keypair (opens in a new tab)
              </Link>
              , then come back to this form to create the voucher.
            </p>
          </AlertDescription>
        </Alert>
      )}
      {uncertain && (
        <UncertainCreation
          focus={outcome}
          terms={uncertain}
          onContinue={() => {
            setUncertain(undefined);
            setPreview(null);
            labelControl.current?.focus();
          }}
        />
      )}
      <form noValidate onSubmit={previewVoucher}>
        <fieldset disabled={pending !== null} className="flex min-w-0 flex-col gap-6">
          <TemplatePicker
            filledIn={picked}
            unchanged={picked?.filled === form}
            operator={operator}
            error={pickerError}
            onError={setPickerError}
            hint="It fills in the terms and any voucher limits from the current revision. You can change all of them."
            disabled={pending !== null}
            onPick={(next) => {
              if (inFlight.current) return;
              const filled = voucherForm(next);
              setPicked({ template: next, before: latestForm.current, filled });
              setForm(filled);
              clear();
            }}
            onUndo={(before) => {
              setForm(before);
              setPicked(null);
              clear();
            }}
          />
          <Section title="What it is for">
            <div className="grid max-w-3xl gap-5">
              <p className="max-w-prose">
                A voucher lets whoever has its text get tokens on the terms and within the limits you approve here.
              </p>
              <Field label="Label" hint="Every token from this voucher carries this label." error={errors.label}>
                {(control) => (
                  <Input
                    {...control}
                    ref={(element) => {
                      register("label")(element);
                      labelControl.current = element;
                    }}
                    value={form.label}
                    autoComplete="off"
                    onChange={(event) => update({ label: event.target.value }, "label")}
                    onBlur={(event) => leftField("label", event)}
                  />
                )}
              </Field>
              <Hidden text={form.label} />
            </div>
          </Section>
          <Section title="What each token grants">
            <p className="mb-4 max-w-prose">
              A holder can pass a delegable grant on when it delegates a token. Directives are rules in prose that bind
              every holder.
            </p>
            <OperatorChoice
              operator={operator}
              form={form}
              update={(change) => update(change, "operator-choice")}
              error={errors["operator-choice"]}
              register={register}
            />
            <TermsRows
              rows={form.rows}
              setRows={(change) => setForm((old) => ({ ...old, rows: change(old.rows) }))}
              errors={errors}
              register={register}
              changing={changing}
              left={leftField}
            />
          </Section>
          <Section title="How long each token lasts">
            <DurationChoice
              legend="Time to live"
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
            <div className="grid gap-6">
              <DurationChoice
                legend="The voucher can be used for"
                value={form.validFor}
                other={form.otherValidFor}
                others={[
                  { value: "date", label: "Until a date" },
                  { value: "none", label: "No time limit" },
                ]}
                onChange={(validFor) => update({ validFor }, "validFor", "date")}
                error={errors.validFor}
                errorRef={register("validFor")}
              >
                {form.validFor === "date" && (
                  <Field label="Last date and time it can be used" className="mt-4 max-w-xs" error={errors.date}>
                    {(control) => (
                      <Input
                        {...control}
                        ref={register("date")}
                        type="datetime-local"
                        value={form.date}
                        onChange={(event) => update({ date: event.target.value }, "date")}
                        onBlur={(event) => leftField("date", event)}
                      />
                    )}
                  </Field>
                )}
              </DurationChoice>
              <Field
                label="Most tokens it yields"
                hint="Leave empty for no count limit. Holders can pass delegable authority on without using the voucher again."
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
          <div className="flex flex-wrap items-center gap-3">
            <Button type="submit" variant={current ? "outline" : "default"}>
              <SteadyLabel
                icon={<EyeIcon aria-hidden />}
                labels={["Preview", "Previewing…", "Preview again"]}
                shown={pending === "preview" ? "Previewing…" : current ? "Preview again" : "Preview"}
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
            {preview && !current && (
              <p role="status" className="text-sm">
                The form changed. Preview it again to create the voucher.
              </p>
            )}
          </div>
          {errors.form && (
            <p ref={register("form")} role="alert" tabIndex={-1} className="text-destructive">
              {errors.form}
            </p>
          )}
        </fieldset>
      </form>
      {current && (
        <section aria-labelledby="voucher-preview" className="bg-card mt-6 min-w-0 rounded-lg border p-6">
          <h2 id="voucher-preview" ref={previewHeading} tabIndex={-1} className="mb-3 text-lg font-semibold">
            Voucher preview
          </h2>
          <div className="grid gap-3">
            <p className="max-w-prose">You are about to approve tokens on these terms within these voucher limits.</p>
            <dl className="grid gap-x-6 gap-y-2 sm:grid-cols-[8rem_minmax(0,1fr)]">
              <SummaryRow term="Label">
                <VisibleText text={current.terms.label} />
              </SummaryRow>
              <SummaryRow term="Grants">
                <GrantList
                  operator={operator}
                  choice={current.terms["operator-choice"]}
                  grants={current.terms.grants}
                />
              </SummaryRow>
              {current.terms.directives.length > 0 && (
                <SummaryRow term="Directives">
                  <DirectiveList directives={current.terms.directives} />
                </SummaryRow>
              )}
              <SummaryRow term="Expires">{lifetimeText(current.terms)}</SummaryRow>
              <SummaryRow term="Voucher limits">
                <VoucherLimitsSummary limits={current.terms.limits} />
              </SummaryRow>
            </dl>
            <p>
              Example of a token signed now for <code>other:example</code>.
            </p>
            <pre className="bg-muted/50 rounded-md border p-4 font-mono text-sm wrap-anywhere whitespace-pre-wrap">
              <VisibleText text={current.datalog.replace(/\n$/, "")} multiline />
            </pre>
            <p className="max-w-prose">
              Kynes shows the voucher text once. Stay here until you copy it. If you use a navigation link while
              creation is under way, the voucher may be live and its text may be gone.
            </p>
            <div>
              <Button
                onClick={() => void create()}
                disabled={pending !== null || refused || Boolean(uncertain) || !me.data?.["has-keypair"]}
                aria-describedby={
                  [
                    me.data && !me.data["has-keypair"] && "voucher-needs-keypair",
                    uncertain && "voucher-earlier-attempt",
                  ]
                    .filter(Boolean)
                    .join(" ") || undefined
                }
              >
                <SteadyLabel
                  labels={["Create voucher", "Creating…"]}
                  shown={pending === "create" ? "Creating…" : "Create voucher"}
                />
              </Button>
              {me.data && !me.data["has-keypair"] && (
                <p id="voucher-needs-keypair" className="mt-2 text-sm">
                  <Link to="/key" target="_blank" rel="noopener" className="underline underline-offset-4">
                    Create your keypair (opens in a new tab)
                  </Link>{" "}
                  to issue vouchers.
                </p>
              )}
              {uncertain && (
                <p id="voucher-earlier-attempt" className="mt-2 text-sm">
                  Check the earlier attempt under{" "}
                  <a href="#voucher-creation-check" className="underline underline-offset-4">
                    A voucher may have been created
                  </a>{" "}
                  before creating another.
                </p>
              )}
            </div>
            {createError && (
              <Alert ref={outcome} variant="destructive" tabIndex={-1} className="max-w-prose">
                <AlertTitle>Voucher creation did not complete</AlertTitle>
                <AlertDescription>
                  <p>{createError}</p>
                </AlertDescription>
              </Alert>
            )}
          </div>
        </section>
      )}
    </>
  );
}

function UncertainCreation({
  focus,
  terms,
  onContinue,
}: {
  focus: RefObject<HTMLDivElement | null>;
  terms: VoucherTerms;
  onContinue: () => void;
}) {
  const lookup = useId();
  const online = useSyncExternalStore(onlineManager.subscribe, () => onlineManager.isOnline());
  // A recovery starts its own read after this attempt, even if the list already has a read in flight.
  const vouchers = useQuery({ ...vouchersQuery("all"), queryKey: ["voucher-creation-check", lookup], retry: false });
  const matches = vouchers.data?.filter((entry) => matchesVoucher(entry, terms)) ?? [];
  return (
    <Alert id="voucher-creation-check" ref={focus} variant="warning" tabIndex={-1} className="mb-6 max-w-prose">
      <CircleAlertIcon aria-hidden />
      <AlertTitle>A voucher may have been created</AlertTitle>
      <AlertDescription className="text-base">
        <p>
          Kynes did not return the voucher text. Check these possible matches before creating another. Open a match to
          cancel it if you need a replacement.
        </p>
        {!online ? (
          <p role="status">The voucher list could not be checked while the browser is offline.</p>
        ) : vouchers.isError && !vouchers.isFetching ? (
          <p>The voucher list could not be read. {describeError(vouchers.error)}</p>
        ) : vouchers.isFetching || !vouchers.isFetchedAfterMount ? (
          <p role="status">Looking up vouchers with these terms and limits…</p>
        ) : matches.length ? (
          <ul className="my-2 list-disc space-y-1 pl-5">
            {matches.map((entry) => (
              <li key={entry.id} className="wrap-anywhere">
                <Link className="underline underline-offset-4" to="/vouchers/$id" params={{ id: entry.id }}>
                  <VisibleText text={entry.label} />
                </Link>
                {" · "}
                Created {formatDateTime(entry["created-at"])}
              </li>
            ))}
          </ul>
        ) : (
          <p>No voucher with these terms and limits was found.</p>
        )}
        <div className="mt-2 flex flex-wrap gap-2">
          <Button variant="outline" onClick={() => void vouchers.refetch()} disabled={!online || vouchers.isFetching}>
            Check again
          </Button>
          <Button asChild variant="outline">
            <Link to="/vouchers" search={{ all: true }}>
              See all vouchers
            </Link>
          </Button>
          <Button variant="outline" onClick={onContinue}>
            Return to form
          </Button>
        </div>
      </AlertDescription>
    </Alert>
  );
}

function Created({ created }: { created: CreatedVoucher }) {
  return (
    <>
      <PageHeading title="Voucher created" />
      <div className="grid gap-4 sm:gap-6">
        <Alert variant="warning">
          <CircleAlertIcon aria-hidden />
          <AlertTitle className="line-clamp-none">Copy the voucher before leaving</AlertTitle>
          <AlertDescription className="max-w-prose text-base">
            <p>Whoever has this text can use the voucher. Share it privately.</p>
          </AlertDescription>
        </Alert>
        <Section title="Voucher text">
          <p className="font-semibold">
            <VisibleText text={created.voucher.label} />
          </p>
          <pre
            data-testid="voucher-text"
            className="bg-muted/50 my-3 rounded-md border p-4 font-mono text-sm wrap-anywhere whitespace-pre-wrap"
          >
            {created.text}
          </pre>
          <CopyButton label="voucher" value={created.text} variant="default" inlineError />
          <p className="mt-3 max-w-prose">
            Clear the text from your clipboard after sharing it. Leaving in any way removes the text, including View
            voucher, the navigation links, closing, reloading and going back. The voucher stays live within its limits,
            and Kynes cannot show the text again.
          </p>
        </Section>
        <div>
          <p className="mb-3 max-w-prose">
            To stop it, open the voucher and choose Cancel voucher. You can also revoke its tokens there.
          </p>
          <Button asChild variant="outline">
            <Link to="/vouchers/$id" params={{ id: created.voucher.id }} replace>
              View voucher
            </Link>
          </Button>
        </div>
      </div>
    </>
  );
}
