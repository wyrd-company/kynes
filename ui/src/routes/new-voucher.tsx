import { useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { CircleAlertIcon, EyeIcon } from "lucide-react";
import { type FocusEvent, type FormEvent, useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { BackLink } from "@/components/back-link";
import { CopyButton } from "@/components/copy-button";
import { Field } from "@/components/field";
import { LoadedNow } from "@/components/loaded-now";
import { PageHeading, Section } from "@/components/page";
import { NewTemplateEditor } from "@/components/save-as-template";
import { SteadyLabel } from "@/components/steady-label";
import { TemplatePicker } from "@/components/template-picker";
import { DurationChoice, Hidden, OperatorChoice, rowOrder, TermsRows, useFieldErrors } from "@/components/terms-fields";
import { DirectiveList, GrantList } from "@/components/token-contents";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { VisibleText } from "@/components/visible-text";
import { VoucherLimitsSummary } from "@/components/voucher-contents";
import { ApiError, api, type CreatedVoucher, describeError, type Template, type VoucherTerms } from "@/lib/api";
import { meQuery, templateQuery, useMe } from "@/lib/queries";
import { sessionEnded } from "@/lib/session";
import { useStillHere } from "@/lib/still-here";
import { lifetimeText, type TemplateForm } from "@/lib/template-form";
import {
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
  const previewHeading = useRef<HTMLHeadingElement>(null);
  const [pending, setPending] = useState<"preview" | "create" | null>(null);
  const inFlight = useRef(false);
  const [createError, setCreateError] = useState<string>();
  const [refused, setRefused] = useState(false);
  const [uncertain, setUncertain] = useState(false);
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
  const lifetime = lifetimeText(current?.terms ?? { "lifetime-seconds": null });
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
    if (inFlight.current || uncertain) return;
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
    let changeAnswered = false;
    try {
      const result = await api.createVoucher(current.terms);
      changeAnswered = true;
      void queryClient.invalidateQueries({ queryKey: ["vouchers"] });
      if (!here.current || visit !== documentVisit.current) return;
      // An answer can come back after another tab has replaced the session.
      const active = await queryClient.fetchQuery({ ...meQuery, staleTime: 0, retry: false });
      if (!here.current || visit !== documentVisit.current || active.operator !== operator) return;
      if (!result?.voucher?.id || !/^kynes-voucher\.[A-Za-z0-9_-]{43}$/.test(result.text)) {
        setUncertain(true);
        return;
      }
      revealed.current = true;
      setCreated(result);
    } catch (error) {
      if (!here.current || visit !== documentVisit.current) return;
      if (error instanceof ApiError && error.signedOut) return sessionEnded();
      if (changeAnswered || !(error instanceof ApiError) || error.status === 0 || error.status >= 500) {
        setUncertain(true);
      } else {
        setRefused(true);
        setCreateError(describeError(error));
        if (error.field) show({ [voucherErrorKey(error.field, form)]: describeError(error) }, order);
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
            You left the creation page. Find the voucher in the list and cancel it if you need a replacement.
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
        <Button variant="ghost" className="mb-4" onClick={() => setEditingTemplate(false)}>
          Back to new voucher
        </Button>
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
      <form noValidate onSubmit={previewVoucher}>
        <fieldset disabled={pending !== null || uncertain} className="flex min-w-0 flex-col gap-6">
          <TemplatePicker
            filledIn={picked}
            unchanged={picked?.filled === form}
            operator={operator}
            error={pickerError}
            onError={setPickerError}
            hint="It fills in the terms and any voucher limits from the current revision. You can change all of them."
            disabled={pending !== null || uncertain}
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
                    ref={register("label")}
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
                hint="Leave it empty for no count limit. Set at least one limit."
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
            <p className="font-semibold">
              <VisibleText text={current.terms.label} />
            </p>
            <GrantList operator={operator} choice={current.terms["operator-choice"]} grants={current.terms.grants} />
            <DirectiveList directives={current.terms.directives} />
            <p>
              {current.terms["lifetime-seconds"] === null
                ? "Each token has no expiry."
                : `Each token lasts ${lifetime}.`}
            </p>
            <VoucherLimitsSummary limits={current.terms.limits} />
            <p>
              Example of a token signed now for <code>other:example</code>.
            </p>
            <pre className="bg-muted/50 rounded-md border p-4 font-mono text-sm wrap-anywhere whitespace-pre-wrap">
              <VisibleText text={current.datalog.replace(/\n$/, "")} multiline />
            </pre>
            <p className="max-w-prose">
              The voucher text is shown only after creation. Copy it before leaving this page.
            </p>
            {!me.data?.["has-keypair"] && (
              <p>
                Create{" "}
                <Link to="/key" className="text-primary underline">
                  your keypair
                </Link>{" "}
                before creating a voucher.
              </p>
            )}
            <div>
              <Button
                onClick={() => void create()}
                disabled={pending !== null || refused || uncertain || !me.data?.["has-keypair"]}
              >
                <SteadyLabel
                  labels={["Create voucher", "Creating…"]}
                  shown={pending === "create" ? "Creating…" : "Create voucher"}
                />
              </Button>
            </div>
            <div aria-live="polite" className="min-h-6">
              {uncertain ? (
                <div role="alert" className="grid justify-items-start gap-2">
                  <p>
                    Kynes did not return the voucher text. It may have created the voucher. Check your vouchers and
                    cancel it if it is there before making another.
                  </p>
                  <Button asChild variant="outline">
                    <Link to="/vouchers" search={{ all: true }}>
                      See all vouchers
                    </Link>
                  </Button>
                </div>
              ) : (
                createError && (
                  <p role="alert" className="text-destructive">
                    Voucher creation was refused. {createError} Preview again before creating it.
                  </p>
                )
              )}
            </div>
          </div>
        </section>
      )}
    </>
  );
}

function Created({ created }: { created: CreatedVoucher }) {
  return (
    <>
      <PageHeading title="Voucher created" />
      <div className="grid gap-6">
        <Alert variant="warning">
          <CircleAlertIcon aria-hidden />
          <AlertTitle>Copy the voucher before leaving</AlertTitle>
          <AlertDescription>
            <p>
              Whoever has this text can use the voucher from any configured client. Share it only in a private handoff,
              then clear it from your clipboard. Closing, reloading or going back removes the text from Kynes.
            </p>
          </AlertDescription>
        </Alert>
        <Section title="Voucher text">
          <p className="font-semibold">
            <VisibleText text={created.voucher.label} />
          </p>
          <pre
            data-testid="voucher-text"
            className="bg-muted/50 my-4 rounded-md border p-4 font-mono text-sm wrap-anywhere whitespace-pre-wrap"
          >
            {created.text}
          </pre>
          <CopyButton label="voucher" value={created.text} variant="default" inlineError />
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
