import { useMutation } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { BookmarkPlusIcon, CircleAlertIcon, FileTextIcon, PenLineIcon } from "lucide-react";
import { type FocusEvent, type ReactNode, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { toast } from "sonner";
import { CopyButton } from "@/components/copy-button";
import { Field } from "@/components/field";
import { PageHeading, Section } from "@/components/page";
import { SetApart } from "@/components/set-apart";
import { SourceMark } from "@/components/source-mark";
import { SteadyLabel } from "@/components/steady-label";
import { SummaryRow } from "@/components/summary-row";
import { TemplatePicker } from "@/components/template-picker";
import {
  DurationChoice,
  Hidden,
  OperatorChoice,
  type Register,
  rowOrder,
  TermsRows,
  useFieldErrors,
} from "@/components/terms-fields";
import { DirectiveList, GrantList } from "@/components/token-contents";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { VisibleText } from "@/components/visible-text";
import {
  ApiError,
  api,
  describeError,
  type ProposedToken,
  type SubjectKind,
  type Template,
  type TokenEntry,
  type TokenRequest,
  UNREACHABLE,
} from "@/lib/api";
import { useMe } from "@/lib/queries";
import { useStillHere } from "@/lib/still-here";
import { SUBJECT_KINDS, subjectKindLabel } from "@/lib/terms";
import { DEFAULT_DURATION, formatDateTime, formatDuration, toLocalInput } from "@/lib/time";
import {
  type Errors,
  errorKeyFor,
  formExpiry,
  formFromTemplate,
  localErrors,
  sentence,
  subjectFromInput,
  type TokenForm,
  toRequest,
} from "@/lib/token-form";

/** A clock that ticks every 30 seconds, so the expiry the form shows stays true. */
function useNow(): Date {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const timer = setInterval(() => setNow(new Date()), 30_000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

/** All that the editor holds, to go on from when it is left for another form. */
export interface TokenDraft {
  form: TokenForm;
  filledIn: FilledIn | null;
  previewed: Previewed | null;
  errors: Errors;
  /** What the error of the form as a whole kept from being done. */
  failed: Failed;
  /** Why the form could not be filled in from a template. */
  notFilledIn: string | undefined;
}

type Failed = "previewed" | "signed";

export interface Previewed {
  request: TokenRequest;
  datalog: string;
  /** The lifetime the operator approves, in seconds, when the request has one. */
  lifetime: number | null;
  /** The form the preview was made from: a change to it makes the preview stale. */
  form: string;
}

export interface TokenEditorProps {
  initialForm: TokenForm;
  /** What an earlier editor for the same token or request held, in place of the initial form. */
  draft?: TokenDraft;
  /** The template that fills the form in at first. */
  initialTemplate?: Template;
  /** Whether the operator can fill the form in from a template. */
  offersTemplates?: boolean;
  intro: ReactNode;
  signFn: (request: TokenRequest) => Promise<TokenEntry>;
  onSigned: (entry: TokenEntry) => void;
  /** The request is no longer pending: someone decided it, or its token was signed now and could not be stored. */
  onDecided?: (error: ApiError) => void;
  /** What else can be done with what the form is about, such as denying the request, apart from the everyday actions. */
  secondaryActions?: ReactNode;
  /** Something else is being done with what the form is about, such as denying the request. */
  locked?: boolean;
  /** The request was decided while the operator had this draft open. */
  requestClosed?: boolean;
  requestReadAt?: number;
  onDraftChange?: (initial: TokenForm, current: TokenForm) => void;
  signLabel?: string;
  /** Takes what the form holds to the template editor. */
  onSaveAsTemplate: (draft: TokenDraft) => void;
}

/** Where a form's content came from, until the operator changes it. */
export interface FilledIn {
  template: Template;
  /** The form as it was filled in. */
  after: string;
  /** What it was before that, which may have come from another template. */
  before: { form: TokenForm; filledIn: FilledIn | null };
}

function fillIn(template: Template, before: FilledIn["before"]): { form: TokenForm; filledIn: FilledIn } {
  const form = formFromTemplate(template, before.form);
  return { form, filledIn: { template, before, after: JSON.stringify(form) } };
}

function begin(initialForm: TokenForm, initialTemplate?: Template): TokenDraft {
  const blank = { form: initialForm, filledIn: null };
  return {
    ...blank,
    ...(initialTemplate && fillIn(initialTemplate, blank)),
    previewed: null,
    errors: {},
    failed: "previewed",
    notFilledIn: undefined,
  };
}

/** Shared token editor, Datalog preview, and signing flow used by New Token and Review Token Request. */
export function TokenEditor({
  initialForm,
  draft,
  initialTemplate,
  offersTemplates = false,
  intro,
  signFn,
  onSigned,
  onDecided,
  secondaryActions,
  locked = false,
  requestClosed = false,
  requestReadAt,
  onDraftChange,
  signLabel = "Sign token",
  onSaveAsTemplate,
}: TokenEditorProps) {
  const [start] = useState(() => draft ?? begin(initialForm, initialTemplate));
  const [form, setForm] = useState<TokenForm>(start.form);
  const [filledIn, setFilledIn] = useState<FilledIn | null>(start.filledIn);
  const { errors, register, ...fieldErrors } = useFieldErrors(start.errors);
  const [previewed, setPreviewed] = useState<Previewed | null>(start.previewed);
  const [failed, setFailed] = useState(start.failed);
  const [lostAnswerAt, setLostAnswerAt] = useState<number>();
  const [notFilledIn, setNotFilledIn] = useState(start.notFilledIn);
  const previewHeading = useRef<HTMLHeadingElement>(null);
  const focusPreview = useRef<Previewed | null>(null);
  const me = useMe();
  const now = useNow();
  const here = useStillHere();
  const formText = JSON.stringify(form);
  // As it is once a template has been fetched, which the operator may have changed meanwhile.
  const latest = useRef({ form, filledIn });
  latest.current = { form, filledIn };
  const current = previewed?.form === formText ? previewed : null;
  useEffect(() => onDraftChange?.(initialForm, form), [form, initialForm, onDraftChange]);
  useLayoutEffect(() => {
    if (previewed && previewed === focusPreview.current) {
      focusPreview.current = null;
      if (current) previewHeading.current?.focus();
    }
  }, [current, previewed]);

  function show(found: Errors) {
    const order = [
      "label",
      "subject.kind",
      "subject.id",
      "operator-choice",
      ...rowOrder(form.rows),
      "expires-at",
      "form",
    ];
    return fieldErrors.show(found, order);
  }

  function update(change: Partial<TokenForm>, field: keyof NonNullable<TokenForm["source"]>) {
    setForm((old) => {
      if (!old.source) return { ...old, ...change };
      const source = { ...old.source };
      delete source[field];
      return { ...old, ...change, source };
    });
  }

  const left = (key: string, event: FocusEvent) => fieldErrors.left(key, event, localErrors(form, new Date()));

  function serviceError(error: unknown, what: Failed) {
    setFailed(what);
    setLostAnswerAt(
      what === "signed" && error instanceof ApiError && (error.status === UNREACHABLE || error.status >= 500)
        ? requestReadAt
        : undefined,
    );
    if (
      error instanceof ApiError &&
      ["request-already-decided", "token-not-stored"].includes(error.code) &&
      onDecided
    ) {
      onDecided(error);
      return;
    }
    if (error instanceof ApiError && error.code === "invalid-request") {
      show({ [errorKeyFor(error.field, form)]: sentence(error.message) });
    } else {
      show({ form: describeError(error) });
    }
  }

  const preview = useMutation({
    mutationFn: async ({ request, form }: { request: TokenRequest; form: string }) => {
      const { datalog, "lifetime-seconds": lifetime } = await api.preview(request);
      return { request, datalog, lifetime, form };
    },
    onSuccess: (made) => {
      focusPreview.current = made;
      setPreviewed(made);
      fieldErrors.clear();
    },
    onError: (error) => serviceError(error, "previewed"),
  });

  const sign = useMutation({
    mutationFn: signFn,
    onSuccess: (entry) => {
      if (!here.current) toast.success("The token you left is signed. It is in your tokens.");
      onSigned(entry);
    },
    onError: (error) => {
      if (!here.current) {
        // An approval can also have been decided, or its token signed and not stored, which its own message says.
        const said = error instanceof ApiError && ["request-already-decided", "token-not-stored"].includes(error.code);
        toast.error(`${said ? "" : "The token you left was not signed. "}${describeError(error)}`, {
          duration: Infinity,
        });
        return;
      }
      setPreviewed(null);
      serviceError(error, "signed");
    },
  });

  function onPreview(event: React.FormEvent) {
    event.preventDefault();
    if (requestClosed || locked) return;
    if (show(localErrors(form, new Date()))) return;
    preview.mutate({ request: toRequest(form), form: formText });
  }

  const hasKeypair = me.data?.["has-keypair"] ?? true;
  return (
    <>
      {!requestClosed && !hasKeypair && (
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
      <form noValidate onSubmit={onPreview} aria-describedby="token-editor-intro">
        {/* What is signed is what was previewed, so nothing written meanwhile would be part of it. */}
        <fieldset disabled={!requestClosed && (sign.isPending || locked)} className="flex min-w-0 flex-col gap-6">
          <div id="token-editor-intro" className="text-muted-foreground -mt-2 max-w-prose">
            {intro}
          </div>

          {offersTemplates && (
            <TemplatePicker
              filledIn={filledIn}
              unchanged={filledIn?.after === formText}
              operator={me.data?.operator ?? ""}
              error={notFilledIn}
              onError={setNotFilledIn}
              onPick={(template) => {
                const filled = fillIn(template, latest.current);
                setForm(filled.form);
                setFilledIn(filled.filledIn);
                fieldErrors.clear();
              }}
              onUndo={(before) => {
                setForm(before.form);
                setFilledIn(before.filledIn);
                fieldErrors.clear();
              }}
            />
          )}

          <Section title="What it is for">
            <div className="grid max-w-3xl gap-5">
              <Field
                label={
                  <>
                    Label <SourceMark source={form.source?.label} reserve={Boolean(form.source)} />
                  </>
                }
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
                      update({ label: event.target.value }, "label");
                      fieldErrors.changing("label");
                    }}
                    onBlur={(event) => left("label", event)}
                  />
                )}
              </Field>
              <Hidden text={form.label} />
              <fieldset className="grid gap-4 sm:grid-cols-[14rem_1fr]">
                <legend className="mb-2 text-sm font-medium">
                  Subject <SourceMark source={form.source?.subject} reserve={Boolean(form.source)} />
                </legend>
                <Field label="Kind" error={errors["subject.kind"]}>
                  {(control) => (
                    <Select
                      value={form.kind}
                      onValueChange={(kind) => {
                        update({ kind: kind as SubjectKind }, "subject");
                        fieldErrors.changing("subject.kind", "subject.id");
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
                        update(subjectFromInput(form.kind, event.target.value), "subject");
                        fieldErrors.changing("subject.kind", "subject.id");
                      }}
                      onBlur={(event) => left("subject.id", event)}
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
                A holder may pass a delegable grant on to another thread or workflow. A grant that is not delegable
                counts only for the subject. Directives are rules in prose that bind every holder.
              </p>
            }
          >
            <OperatorChoice
              operator={me.data?.operator ?? "your handle"}
              form={form}
              source={form.source?.choice}
              reserveSource={Boolean(form.source)}
              update={(change) => {
                update(change, "choice");
                fieldErrors.changing("operator-choice");
              }}
              error={errors["operator-choice"]}
              register={register}
            />
            <TermsRows
              rows={form.rows}
              setRows={(change) => setForm((old) => ({ ...old, rows: change(old.rows) }))}
              errors={errors}
              register={register}
              changing={fieldErrors.changing}
              left={left}
              reserveSources={Boolean(form.source)}
            />
          </Section>

          <Section title="How long it lasts">
            <TimeToLive
              form={form}
              update={(change) => {
                update(change, "lifetime");
                fieldErrors.changing("expires-at");
              }}
              now={now}
              error={errors["expires-at"]}
              register={register}
            />
          </Section>

          <div className="flex flex-col gap-3">
            {!requestClosed && errors.form && (lostAnswerAt === undefined || lostAnswerAt === requestReadAt) && (
              <div ref={register("form")} tabIndex={-1} className="outline-none">
                <Alert variant="destructive">
                  <CircleAlertIcon aria-hidden />
                  <AlertTitle>The token was not {failed}</AlertTitle>
                  <AlertDescription>
                    <p>{errors.form}</p>
                  </AlertDescription>
                </Alert>
              </div>
            )}
            <div className="flex flex-wrap items-center gap-3">
              {!requestClosed && (
                <Button type="submit" variant={current ? "outline" : "default"} disabled={preview.isPending}>
                  <SteadyLabel
                    icon={<FileTextIcon aria-hidden />}
                    labels={["Preview", "Preview again", "Previewing…"]}
                    shown={preview.isPending ? "Previewing…" : current ? "Preview again" : "Preview"}
                  />
                </Button>
              )}
              <Button
                type="button"
                variant="ghost"
                onClick={() => onSaveAsTemplate({ form, filledIn, previewed, errors, failed, notFilledIn })}
              >
                <BookmarkPlusIcon aria-hidden />
                Save as template
              </Button>
              {!requestClosed && secondaryActions && <SetApart>{secondaryActions}</SetApart>}
              {!requestClosed && previewed && !current && (
                <p role="status" className="text-warning text-sm">
                  You changed the form since the preview. Preview it again to sign it.
                </p>
              )}
            </div>
          </div>
        </fieldset>
      </form>

      {!requestClosed && current && (
        <section aria-labelledby="preview-heading" className="bg-card mt-6 rounded-lg border p-6">
          <h2
            id="preview-heading"
            ref={previewHeading}
            tabIndex={-1}
            className="focus-visible:outline-ring mb-1 text-lg font-semibold focus-visible:outline-2 focus-visible:outline-offset-2"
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
            {/* The last statement ends its line, which is no part of what it says. */}
            <VisibleText text={current.datalog.replace(/\n$/, "")} multiline />
          </pre>
          {current.lifetime !== null && (
            <p className="text-muted-foreground mt-2 max-w-prose text-sm">
              The times above are an example: those of a token signed at the moment of this preview. The token you sign
              expires {formatDuration(current.lifetime)} from its signing.
            </p>
          )}
          <div className="mt-4 flex flex-wrap items-center gap-3">
            <Button onClick={() => sign.mutate(current.request)} disabled={sign.isPending || locked || !hasKeypair}>
              <SteadyLabel
                icon={<PenLineIcon aria-hidden />}
                labels={[signLabel, "Signing…"]}
                shown={sign.isPending ? "Signing…" : signLabel}
              />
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

function TimeToLive({
  form,
  update,
  now,
  error,
  register,
}: {
  form: TokenForm;
  update: (change: Partial<TokenForm>) => void;
  now: Date;
  error?: string;
  register: Register;
}) {
  const id = useId();
  const dateId = `${id}-expires-at`;
  const expiry = formExpiry(form, now);
  const byDate = form.ttl === "date";
  return (
    <DurationChoice
      legend={
        <>
          Time to live <SourceMark source={form.source?.lifetime} reserve={Boolean(form.source)} />
        </>
      }
      value={form.ttl}
      other={form.otherDuration}
      others={[
        { value: "date", label: "Until a date" },
        { value: "none", label: "No expiry" },
      ]}
      onChange={(ttl) => {
        const change: Partial<TokenForm> = { ttl, exactExpiresAt: undefined };
        if (ttl === "date" && !form.date) change.date = toLocalInput(new Date(Date.now() + DEFAULT_DURATION * 1000));
        update(change);
      }}
      error={error}
      errorRef={byDate ? () => {} : register("expires-at")}
      hint={
        expiry === null ? (
          "The token never expires. You can still revoke it."
        ) : expiry && typeof form.ttl === "number" ? (
          <>
            Expires <strong className="font-semibold">{formatDuration(form.ttl)} from signing</strong>:{" "}
            {formatDateTime(expiry)} if you sign it now.
          </>
        ) : expiry ? (
          <>
            Expires <strong className="font-semibold">{formatDateTime(expiry)}</strong>.
          </>
        ) : (
          <span className="text-muted-foreground">Choose when the token expires.</span>
        )
      }
    >
      {byDate && (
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
            onChange={(event) => update({ date: event.target.value, exactExpiresAt: undefined })}
          />
        </div>
      )}
    </DurationChoice>
  );
}

export function PreviewSummary({ request, operator }: { request: ProposedToken; operator: string }) {
  const [expires, lifetime] = [request["expires-at"], request["lifetime-seconds"]];
  const supplied = request.template ? new Set(request.template.supplied) : undefined;
  const agent = (...fields: string[]) =>
    fields.some((field) => supplied?.has(field)) ? <SourceMark source="agent" /> : null;
  return (
    <dl className="grid gap-x-6 gap-y-2 sm:grid-cols-[8rem_1fr]">
      <SummaryRow term="Label">
        <VisibleText text={request.label} /> {agent("label")}
      </SummaryRow>
      <SummaryRow term="Subject">
        {subjectKindLabel(request.subject.kind)}: <VisibleText text={request.subject.id} className="font-mono" />{" "}
        {agent("subject")}
      </SummaryRow>
      <SummaryRow term="Grants">
        <GrantList
          operator={operator}
          choice={request["operator-choice"] ?? null}
          grants={request.grants ?? []}
          supplied={supplied}
        />
      </SummaryRow>
      {(request.directives ?? []).length > 0 && (
        <SummaryRow term="Directives">
          <DirectiveList directives={request.directives ?? []} supplied={supplied} />
        </SummaryRow>
      )}
      <SummaryRow term="Expires">
        {expires && formatDateTime(expires)}
        {expires && lifetime ? ", " : ""}
        {lifetime ? `${formatDuration(lifetime)} from signing` : !expires && "Never"}{" "}
        {agent("expires-at", "lifetime-seconds")}
      </SummaryRow>
    </dl>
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
      "lifetime-seconds": entry["lifetime-seconds"],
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
