import { useMutation, useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { CircleAlertIcon, FileTextIcon, ListPlusIcon, PenLineIcon, PlusIcon, Trash2Icon } from "lucide-react";
import { type ReactNode, useEffect, useId, useMemo, useRef, useState } from "react";
import { CopyButton } from "@/components/copy-button";
import { Field, FieldError } from "@/components/field";
import { PageHeading, Section } from "@/components/page";
import { DirectiveList, GrantList } from "@/components/token-contents";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Textarea } from "@/components/ui/textarea";
import { VisibleText } from "@/components/visible-text";
import { ApiError, api, describeError, type SubjectKind, type TokenEntry, type TokenRequest } from "@/lib/api";
import { grantNamesQuery, useMe } from "@/lib/queries";
import { SUBJECT_KINDS, subjectKindLabel } from "@/lib/terms";
import { formatDateTime, PRESETS, type Ttl, toLocalInput } from "@/lib/time";
import {
  type Errors,
  emptyDirective,
  emptyGrant,
  errorKeyFor,
  formExpiry,
  localErrors,
  type Row,
  rowField,
  sentence,
  subjectFromInput,
  type TokenForm,
  toRequest,
} from "@/lib/token-form";
import { cn } from "@/lib/utils";
import { hasHidden } from "@/lib/visible";

/** A clock that ticks every 30 seconds, so the expiry the form shows stays true. */
function useNow(): Date {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const timer = setInterval(() => setNow(new Date()), 30_000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

interface Previewed {
  request: TokenRequest;
  datalog: string;
  /** The form the preview was made from: a change to it makes the preview stale. */
  form: string;
}

export interface TokenEditorProps {
  initialForm: TokenForm;
  intro: ReactNode;
  signFn: (request: TokenRequest) => Promise<TokenEntry>;
  onSigned: (entry: TokenEntry) => void;
  /** The request is no longer pending: someone decided it, or its token was signed now and could not be stored. */
  onDecided?: (error: ApiError) => void;
  /** Extra controls placed beside the Preview button (such as Deny request on a pending request). */
  secondaryActions?: ReactNode;
  signLabel?: string;
}

/** Shared token editor, Datalog preview, and signing flow used by New Token and Review Token Request. */
export function TokenEditor({
  initialForm,
  intro,
  signFn,
  onSigned,
  onDecided,
  secondaryActions,
  signLabel = "Sign token",
}: TokenEditorProps) {
  const [form, setForm] = useState<TokenForm>(initialForm);
  const [errors, setErrors] = useState<Errors>({});
  const [previewed, setPreviewed] = useState<Previewed | null>(null);
  const fields = useRef<Record<string, HTMLElement | null>>({});
  const previewHeading = useRef<HTMLHeadingElement>(null);
  const me = useMe();
  const now = useNow();
  const formText = JSON.stringify(form);
  const current = previewed?.form === formText ? previewed : null;

  const register = (key: string) => (element: HTMLElement | null) => {
    fields.current[key] = element;
  };

  function focusFirst(found: Errors) {
    const order = [
      "label",
      "subject.kind",
      "subject.id",
      "operator-choice",
      ...form.rows.flatMap((row) => [rowField(row.key, "name"), rowField(row.key, "value"), rowField(row.key, "text")]),
      "expires-at",
      "form",
    ];
    const first = order.find((key) => found[key]);
    if (first) requestAnimationFrame(() => fields.current[first]?.focus());
  }

  function update(change: Partial<TokenForm>) {
    setForm((old) => ({ ...old, ...change }));
  }

  function updateRow(key: string, change: Partial<Row>) {
    setForm((old) => ({
      ...old,
      rows: old.rows.map((row) => (row.key === key ? ({ ...row, ...change } as Row) : row)),
    }));
  }

  function clearError(...keys: string[]) {
    if (!keys.some((key) => errors[key] || errors.form)) return;
    setErrors((old) => {
      const next = { ...old };
      for (const key of [...keys, "form"]) delete next[key];
      return next;
    });
  }

  function checkOnLeave(key: string) {
    const found = localErrors(form, new Date());
    setErrors((old) => {
      const next = { ...old };
      if (found[key]) next[key] = found[key];
      else delete next[key];
      return next;
    });
  }

  function serviceError(error: unknown) {
    if (
      error instanceof ApiError &&
      ["request-already-decided", "token-not-stored"].includes(error.code) &&
      onDecided
    ) {
      onDecided(error);
      return;
    }
    if (error instanceof ApiError && error.code === "invalid-request") {
      const key = errorKeyFor(error.field, form);
      const found = { [key]: sentence(error.message) };
      setErrors(found);
      focusFirst(found);
    } else {
      const found = { form: describeError(error) };
      setErrors(found);
      focusFirst(found);
    }
  }

  const preview = useMutation({
    mutationFn: async (request: TokenRequest) => ({ request, datalog: await api.preview(request) }),
    onSuccess: ({ request, datalog }) => {
      setPreviewed({ request, datalog, form: formText });
      setErrors({});
      requestAnimationFrame(() => previewHeading.current?.focus());
    },
    onError: serviceError,
  });

  const sign = useMutation({
    mutationFn: signFn,
    onSuccess: (entry) => {
      onSigned(entry);
    },
    onError: (error) => {
      setPreviewed(null);
      serviceError(error);
    },
  });

  function onPreview(event: React.FormEvent) {
    event.preventDefault();
    const at = new Date();
    const found = localErrors(form, at);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      focusFirst(found);
      return;
    }
    preview.mutate(toRequest(form, at));
  }

  const hasKeypair = me.data?.["has-keypair"] ?? true;
  const expiry = formExpiry(form, now);

  return (
    <>
      {!hasKeypair && (
        <Alert variant="warning" className="mb-6">
          <CircleAlertIcon aria-hidden />
          <AlertTitle>You need a keypair to sign a token</AlertTitle>
          <AlertDescription>
            <p>
              You can fill in the form and preview it now. To sign it, first{" "}
              <Link to="/key" className="font-medium underline underline-offset-4">
                create your keypair
              </Link>
              .
            </p>
          </AlertDescription>
        </Alert>
      )}
      <form noValidate onSubmit={onPreview} className="flex flex-col gap-6" aria-describedby="token-editor-intro">
        <div id="token-editor-intro" className="text-muted-foreground -mt-2 max-w-prose">
          {intro}
        </div>

        <Section title="What it is for">
          <div className="grid max-w-3xl gap-5">
            <Field
              label="Label"
              hint="Your name for the token, shown in your tokens and to every holder."
              error={errors.label}
            >
              {(control) => (
                <Input
                  {...control}
                  ref={register("label")}
                  value={form.label}
                  autoComplete="off"
                  placeholder="Kynes release night"
                  onChange={(event) => {
                    update({ label: event.target.value });
                    clearError("label");
                  }}
                  onBlur={() => checkOnLeave("label")}
                />
              )}
            </Field>
            <Hidden text={form.label} />
            <fieldset className="grid gap-4 sm:grid-cols-[14rem_1fr]">
              <legend className="mb-2 text-sm font-medium">Subject</legend>
              <Field label="Kind" error={errors["subject.kind"]}>
                {(control) => (
                  <Select
                    value={form.kind}
                    onValueChange={(kind) => {
                      update({ kind: kind as SubjectKind });
                      clearError("subject.kind", "subject.id");
                    }}
                  >
                    <SelectTrigger {...control} ref={register("subject.kind")}>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {SUBJECT_KINDS.map((kind) => (
                        <SelectItem key={kind.value} value={kind.value}>
                          {kind.label}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                )}
              </Field>
              <Field
                label="Id"
                hint={SUBJECT_KINDS.find((kind) => kind.value === form.kind)?.hint}
                error={errors["subject.id"]}
              >
                {(control) => (
                  <Input
                    {...control}
                    ref={register("subject.id")}
                    value={form.id}
                    autoComplete="off"
                    spellCheck={false}
                    className="font-mono"
                    onChange={(event) => {
                      update(subjectFromInput(form.kind, event.target.value));
                      clearError("subject.kind", "subject.id");
                    }}
                    onBlur={() => checkOnLeave("subject.id")}
                  />
                )}
              </Field>
              <Hidden text={form.id} />
            </fieldset>
          </div>
        </Section>

        <Section
          title="What it grants"
          description={
            <p>
              A holder may pass a delegable grant on to another thread or workflow. A grant that is not delegable counts
              only for the subject. Directives are rules in prose that bind every holder.
            </p>
          }
        >
          <OperatorChoice
            operator={me.data?.operator ?? ""}
            form={form}
            update={(change) => {
              update(change);
              clearError("operator-choice");
            }}
            error={errors["operator-choice"]}
            register={register}
          />
          <GrantRows
            form={form}
            errors={errors}
            register={register}
            updateRow={(key, change) => {
              updateRow(key, change);
              clearError(rowField(key, "name"), rowField(key, "value"), rowField(key, "text"));
            }}
            removeRow={(key) => update({ rows: form.rows.filter((row) => row.key !== key) })}
            checkOnLeave={checkOnLeave}
          />
          <div className="mt-4 flex flex-wrap gap-2">
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => update({ rows: [...form.rows, emptyGrant()] })}
            >
              <PlusIcon aria-hidden />
              Add grant
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => update({ rows: [...form.rows, emptyDirective()] })}
            >
              <ListPlusIcon aria-hidden />
              Add directive
            </Button>
          </div>
        </Section>

        <Section title="How long it lasts">
          <TimeToLive
            form={form}
            update={update}
            expiry={expiry}
            error={errors["expires-at"]}
            register={register}
            clearError={() => clearError("expires-at")}
          />
        </Section>

        <div className="flex flex-col gap-3">
          {errors.form && (
            <div ref={register("form")} tabIndex={-1} className="outline-none">
              <Alert variant="destructive">
                <CircleAlertIcon aria-hidden />
                <AlertTitle>The token was not {current || sign.isError ? "signed" : "previewed"}</AlertTitle>
                <AlertDescription>
                  <p>{errors.form}</p>
                </AlertDescription>
              </Alert>
            </div>
          )}
          <div className="flex flex-wrap items-center gap-3">
            <Button type="submit" variant={current ? "outline" : "default"} disabled={preview.isPending}>
              <FileTextIcon aria-hidden />
              {preview.isPending ? "Previewing…" : current ? "Preview again" : "Preview"}
            </Button>
            {secondaryActions}
            {previewed && !current && (
              <p role="status" className="text-warning text-sm">
                You changed the form since the preview. Preview it again to sign it.
              </p>
            )}
          </div>
        </div>
      </form>

      {current && (
        <section aria-labelledby="preview-heading" className="bg-card mt-6 rounded-lg border p-6">
          <h2
            id="preview-heading"
            ref={previewHeading}
            tabIndex={-1}
            className="mb-1 text-lg font-semibold outline-none"
          >
            Preview
          </h2>
          <p className="text-muted-foreground mb-4 max-w-prose">
            This is what you are about to sign, as the facts Kynes writes into the token. Signing cannot be undone, but
            you can revoke the token afterwards.
          </p>
          <PreviewSummary request={current.request} operator={me.data?.operator ?? ""} />
          <pre
            data-testid="preview"
            className="bg-muted mt-4 rounded-md border p-4 font-mono text-sm leading-relaxed whitespace-pre-wrap wrap-anywhere"
          >
            <VisibleText text={current.datalog} multiline />
          </pre>
          <div className="mt-4 flex flex-wrap items-center gap-3">
            <Button onClick={() => sign.mutate(current.request)} disabled={sign.isPending || !hasKeypair}>
              <PenLineIcon aria-hidden />
              {sign.isPending ? "Signing…" : signLabel}
            </Button>
            {!hasKeypair && (
              <p className="text-muted-foreground text-sm">
                <Link to="/key" className="text-primary underline underline-offset-4">
                  Create your keypair
                </Link>{" "}
                to sign.
              </p>
            )}
          </div>
        </section>
      )}
    </>
  );
}

/** A note under a field whose text holds characters that would otherwise be invisible. */
function Hidden({ text, multiline = false }: { text: string; multiline?: boolean }) {
  if (!hasHidden(text, multiline ? "\n" : "")) return null;
  return (
    <p className="text-warning -mt-3 text-sm">
      This holds characters you cannot see: <VisibleText text={text} multiline={multiline} />
    </p>
  );
}

function OperatorChoice({
  operator,
  form,
  update,
  error,
  register,
}: {
  operator: string;
  form: TokenForm;
  update: (change: Partial<TokenForm>) => void;
  error?: string;
  register: (key: string) => (element: HTMLElement | null) => void;
}) {
  const id = useId();
  return (
    <fieldset className="mb-6 rounded-md border p-4">
      <legend className="px-1 text-sm font-medium">Operator choice</legend>
      <div className="flex flex-wrap items-center gap-x-8 gap-y-3">
        <div className="flex items-center gap-2">
          <Checkbox
            id={`${id}-choice`}
            ref={register("operator-choice")}
            className="size-5"
            checked={form.choice}
            onCheckedChange={(checked) =>
              update({ choice: checked === true, choiceDelegable: checked === true ? form.choiceDelegable : false })
            }
            aria-describedby={`${id}-hint`}
          />
          <Label htmlFor={`${id}-choice`} className="text-base font-normal">
            Include the operator choice
          </Label>
        </div>
        <div className="flex items-center gap-2">
          <Checkbox
            id={`${id}-delegable`}
            className="size-5"
            checked={form.choiceDelegable}
            disabled={!form.choice}
            onCheckedChange={(checked) => update({ choiceDelegable: checked === true })}
          />
          <Label htmlFor={`${id}-delegable`} className="text-base font-normal">
            Delegable
          </Label>
        </div>
      </div>
      <p id={`${id}-hint`} className="text-muted-foreground mt-2 text-sm">
        Adds the grant <code className="font-mono">operator = {operator || "your handle"}</code>: the holder works for
        you. It may register you as the operator for its commits and pushes, and act on your behalf within the token's
        other grants and directives. It still brings you the decisions it would otherwise bring you.
      </p>
      <FieldError error={error} />
    </fieldset>
  );
}

function GrantRows({
  form,
  errors,
  register,
  updateRow,
  removeRow,
  checkOnLeave,
}: {
  form: TokenForm;
  errors: Errors;
  register: (key: string) => (element: HTMLElement | null) => void;
  updateRow: (key: string, change: Partial<Row>) => void;
  removeRow: (key: string) => void;
  checkOnLeave: (key: string) => void;
}) {
  const names = useQuery(grantNamesQuery);
  const listId = useId();
  let grantNumber = 0;
  let directiveNumber = 0;
  if (form.rows.length === 0)
    return <p className="text-muted-foreground text-sm">No grants or directives. Add a grant or a directive below.</p>;
  return (
    <>
      <datalist id={listId}>
        {(names.data ?? []).map((name) => (
          <option key={name} value={name} />
        ))}
      </datalist>
      <ol className="flex flex-col gap-3">
        {form.rows.map((row) => {
          const title = row.type === "grant" ? `Grant ${++grantNumber}` : `Directive ${++directiveNumber}`;
          return (
            <li key={row.key}>
              <fieldset className="bg-muted/50 relative rounded-md border p-4">
                <legend className="float-left mb-2 h-9 text-sm leading-9 font-medium">{title}</legend>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="absolute top-4 right-4"
                  onClick={() => removeRow(row.key)}
                  aria-label={`Remove ${title.toLowerCase()}`}
                >
                  <Trash2Icon aria-hidden />
                  Remove
                </Button>
                <div className="clear-both" />
                {row.type === "grant" ? (
                  <div className="grid items-start gap-4 sm:grid-cols-[minmax(0,14rem)_minmax(0,1fr)_auto]">
                    <Field label="Name" error={errors[rowField(row.key, "name")]}>
                      {(control) => (
                        <Input
                          {...control}
                          ref={register(rowField(row.key, "name"))}
                          list={listId}
                          value={row.name}
                          autoComplete="off"
                          spellCheck={false}
                          className="font-mono"
                          placeholder={names.data?.[0] ?? "merge"}
                          onChange={(event) => updateRow(row.key, { name: event.target.value })}
                          onBlur={() => checkOnLeave(rowField(row.key, "name"))}
                        />
                      )}
                    </Field>
                    <Field label="Value" error={errors[rowField(row.key, "value")]}>
                      {(control) => (
                        <Input
                          {...control}
                          ref={register(rowField(row.key, "value"))}
                          value={row.value}
                          autoComplete="off"
                          spellCheck={false}
                          className="font-mono"
                          placeholder="wyrd-company/kynes"
                          onChange={(event) => updateRow(row.key, { value: event.target.value })}
                          onBlur={() => checkOnLeave(rowField(row.key, "value"))}
                        />
                      )}
                    </Field>
                    <DelegableBox checked={row.delegable} onChange={(delegable) => updateRow(row.key, { delegable })} />
                  </div>
                ) : (
                  <Field label="Text" error={errors[rowField(row.key, "text")]}>
                    {(control) => (
                      <Textarea
                        {...control}
                        ref={register(rowField(row.key, "text"))}
                        value={row.text}
                        rows={2}
                        placeholder="Do not merge until CI is green"
                        onChange={(event) => updateRow(row.key, { text: event.target.value })}
                      />
                    )}
                  </Field>
                )}
                <div className="mt-3 empty:hidden">
                  {row.type === "grant" ? <Hidden text={row.value} /> : <Hidden text={row.text} multiline />}
                </div>
              </fieldset>
            </li>
          );
        })}
      </ol>
    </>
  );
}

function DelegableBox({ checked, onChange }: { checked: boolean; onChange: (checked: boolean) => void }) {
  const id = useId();
  return (
    <div className="flex h-10 items-center gap-2 sm:mt-6">
      <Checkbox id={id} className="size-5" checked={checked} onCheckedChange={(value) => onChange(value === true)} />
      <Label htmlFor={id} className="text-base font-normal">
        Delegable
      </Label>
    </div>
  );
}

function TimeToLive({
  form,
  update,
  expiry,
  error,
  register,
  clearError,
}: {
  form: TokenForm;
  update: (change: Partial<TokenForm>) => void;
  expiry: Date | null | undefined;
  error?: string;
  register: (key: string) => (element: HTMLElement | null) => void;
  clearError: () => void;
}) {
  const id = useId();
  const dateId = `${id}-expires-at`;
  return (
    <fieldset aria-describedby={`${id}-result`}>
      <legend id={`${id}-legend`} className="mb-3 text-sm font-medium">
        Time to live
      </legend>
      <RadioGroup
        aria-labelledby={`${id}-legend`}
        value={form.ttl}
        onValueChange={(ttl) => {
          const change: Partial<TokenForm> = { ttl: ttl as Ttl, exactExpiresAt: undefined };
          if (ttl === "date" && !form.date) change.date = toLocalInput(new Date(Date.now() + 24 * 3_600_000));
          update(change);
          clearError();
        }}
        className="flex flex-wrap gap-2"
      >
        {PRESETS.map((preset) => (
          <Label
            key={preset.value}
            htmlFor={`${id}-${preset.value}`}
            className={cn(
              "has-[[data-state=checked]]:border-primary has-[[data-state=checked]]:bg-accent bg-card flex h-10 cursor-pointer items-center gap-2 rounded-md border px-3 text-base font-normal",
            )}
          >
            <RadioGroupItem id={`${id}-${preset.value}`} value={preset.value} />
            {preset.label}
          </Label>
        ))}
      </RadioGroup>
      {form.ttl === "date" && (
        <div className="mt-4 max-w-xs">
          <Label htmlFor={dateId} className="mb-2">
            Expires at (your local time)
          </Label>
          <Input
            id={dateId}
            ref={register("expires-at")}
            type="datetime-local"
            value={form.date}
            min={toLocalInput(new Date())}
            aria-invalid={error ? true : undefined}
            aria-describedby={error ? `${id}-error` : undefined}
            onChange={(event) => {
              update({ date: event.target.value, exactExpiresAt: undefined });
              clearError();
            }}
          />
        </div>
      )}
      <p id={`${id}-result`} className="mt-4" aria-live="polite">
        {expiry === null ? (
          <>The token never expires. You can still revoke it.</>
        ) : expiry ? (
          <>
            Expires <strong className="font-semibold">{formatDateTime(expiry)}</strong>
            {form.ttl !== "date" && <span className="text-muted-foreground"> if you sign it now</span>}.
          </>
        ) : (
          <span className="text-muted-foreground">Choose when the token expires.</span>
        )}
      </p>
      {form.ttl !== "date" && error && <span ref={register("expires-at")} tabIndex={-1} />}
      <FieldError id={`${id}-error`} error={error} />
    </fieldset>
  );
}

export function PreviewSummary({ request, operator }: { request: TokenRequest; operator: string }) {
  const expires = request["expires-at"];
  return (
    <dl className="grid gap-x-6 gap-y-2 sm:grid-cols-[8rem_1fr]">
      <SummaryRow term="Label">
        <VisibleText text={request.label} />
      </SummaryRow>
      <SummaryRow term="Subject">
        {subjectKindLabel(request.subject.kind)}: <VisibleText text={request.subject.id} className="font-mono" />
      </SummaryRow>
      <SummaryRow term="Grants">
        <GrantList operator={operator} choice={request["operator-choice"] ?? null} grants={request.grants ?? []} />
      </SummaryRow>
      {(request.directives ?? []).length > 0 && (
        <SummaryRow term="Directives">
          <DirectiveList directives={request.directives ?? []} />
        </SummaryRow>
      )}
      <SummaryRow term="Expires">{expires ? formatDateTime(expires) : "Never"}</SummaryRow>
    </dl>
  );
}

function SummaryRow({ term, children }: { term: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-muted-foreground text-sm font-medium sm:pt-0.5">{term}</dt>
      <dd className="min-w-0 break-words">{children}</dd>
    </>
  );
}

/** The signed token, to copy and hand to its subject. */
export function Signed({
  entry,
  operator,
  onAnother,
  secondaryAction,
  collected = false,
}: {
  entry: TokenEntry;
  operator: string;
  /** Whether the agent that asked for the token collects it, so that nobody has to hand it over. */
  collected?: boolean;
  onAnother?: () => void;
  secondaryAction?: ReactNode;
}) {
  const request = useMemo<TokenRequest>(
    () => ({
      label: entry.label,
      subject: entry.subject,
      "operator-choice": entry["operator-choice"],
      grants: entry.grants,
      directives: entry.directives,
      "expires-at": entry["expires-at"],
    }),
    [entry],
  );
  return (
    <>
      <PageHeading title="Token signed" />
      <Section
        description={
          <p>
            {collected
              ? "The agent that asked collects this token by itself, so you have nothing to hand over. You can copy it here or from your tokens."
              : "Copy the token and give it to its subject, for example in the thread's prompt. You can copy it again from your tokens."}
          </p>
        }
      >
        {/* What there is to do next comes first. When the agent collects the token that is only going on, so it comes before the token, which
            fills a phone's screen. */}
        {collected && <div className="mb-4">{secondaryAction}</div>}
        <pre
          data-testid="signed-token"
          className="bg-muted mb-4 rounded-md border p-4 font-mono text-sm break-all whitespace-pre-wrap"
        >
          {entry.token}
        </pre>
        <div className="mb-6 flex flex-wrap items-center gap-3">
          <CopyButton value={entry.token} label="token" variant={collected ? "outline" : "default"} />
          <Button asChild variant="outline" size="sm">
            <Link to="/tokens">See your tokens</Link>
          </Button>
          {!collected && secondaryAction}
          {onAnother && (
            <Button variant="ghost" size="sm" onClick={onAnother}>
              New token
            </Button>
          )}
        </div>
        <PreviewSummary request={request} operator={operator} />
      </Section>
    </>
  );
}
