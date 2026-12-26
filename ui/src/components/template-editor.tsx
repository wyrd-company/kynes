import { useMutation } from "@tanstack/react-query";
import { CircleAlertIcon, SaveIcon } from "lucide-react";
import { type FocusEvent, type ReactNode, type RefObject, useEffect, useId, useState } from "react";
import { toast } from "sonner";
import { Field } from "@/components/field";
import { Section } from "@/components/page";
import { SteadyLabel } from "@/components/steady-label";
import { SCOPE_MEANS, WHOEVER_SIGNS } from "@/components/template-contents";
import { DurationChoice, Hidden, OperatorChoice, rowOrder, TermsRows, useFieldErrors } from "@/components/terms-fields";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { ApiError, describeError, type Template, type TemplateScope, UNREACHABLE } from "@/lib/api";
import { useMe } from "@/lib/queries";
import { useStillHere } from "@/lib/still-here";
import { type TemplateForm, templateErrorKey, templateErrors, templateName } from "@/lib/template-form";
import { type Errors, sentence } from "@/lib/token-form";

const SAVING = "Saving…";

const SCOPES = [
  { value: "personal", label: "Personal" },
  { value: "team", label: "Team" },
] as const;

/**
 * The form for a template's content: the token editor's without a subject, with values that may be blank, a lifetime in place of an expiry, and
 * a voucher's limits. A new template also gets its name and its scope here, which do not change afterwards.
 */
export function TemplateEditor({
  initialForm: startsWith,
  written,
  locked = false,
  revisionScope,
  destination,
  onFormChange,
  onDraftChange,
  keep,
  isNew = false,
  intro,
  save,
  onSaved,
  onRefused,
  saveLabel,
  requestReadAt,
  showUnsavedChanges = true,
  blocked = () => null,
  notice,
  secondaryAction,
}: {
  initialForm: TemplateForm;
  /** What had been written when the form was left, to go on from. */
  written?: TemplateForm;
  /** Holds the form as it is now, for who takes the operator away from it. */
  keep?: RefObject<TemplateForm>;
  isNew?: boolean;
  locked?: boolean;
  revisionScope?: TemplateScope | null;
  /** The destination and comparison for a request, inside the fieldset that the save locks. */
  destination?: (form: TemplateForm) => ReactNode;
  onFormChange?: (form: TemplateForm) => void;
  onDraftChange?: (initial: TemplateForm, current: TemplateForm) => void;
  intro: ReactNode;
  save: (form: TemplateForm) => Promise<Template>;
  /** What follows a save, unless the operator has gone elsewhere by then. */
  onSaved?: (template: Template) => void;
  /** Returns true for a message in the editor, "reported" for one outside it, or the template if it already holds these terms. */
  onRefused?: (error: ApiError, form: TemplateForm) => Promise<Template | boolean | "reported">;
  /** Omitted when the form is a draft for a request that has already been decided. */
  saveLabel?: string;
  requestReadAt?: number;
  showUnsavedChanges?: boolean;
  /** Why there is nothing to save, or null when there is. */
  blocked?: (form: TemplateForm) => string | null;
  /** What the operator has to know before they save, beside the button. */
  notice?: (form: TemplateForm, replace: (form: TemplateForm) => void) => ReactNode;
  secondaryAction?: ReactNode;
}) {
  const [initialForm] = useState(startsWith);
  const [form, setForm] = useState(written ?? initialForm);
  const [lostAnswerAt, setLostAnswerAt] = useState<number>();
  if (keep) keep.current = form;
  const { errors, register, ...fieldErrors } = useFieldErrors();
  const me = useMe();
  const scopeId = useId();
  useEffect(() => onDraftChange?.(initialForm, form), [form, initialForm, onDraftChange]);

  function show(found: Errors) {
    const rows = rowOrder(form.rows);
    return fieldErrors.show(found, [
      "name",
      "scope",
      "label",
      "operator-choice",
      ...rows,
      "lifetime",
      "validFor",
      "maxTokens",
      "form",
    ]);
  }

  function update(change: Partial<TemplateForm>, ...keys: string[]) {
    const next = { ...form, ...change };
    setForm(next);
    onFormChange?.(next);
    fieldErrors.changing(...keys);
  }

  function replace(next: TemplateForm) {
    setForm(next);
    onFormChange?.(next);
    fieldErrors.clear();
  }

  const checked = () => {
    const found = templateErrors(form);
    if (!isNew) delete found.name;
    return found;
  };
  const left = (key: string, event: FocusEvent) => fieldErrors.left(key, event, checked());

  const here = useStillHere();
  const saving = useMutation({
    mutationFn: save,
    onSuccess: (template) => {
      if (here.current) onSaved?.(template);
    },
    onError: async (error, sent) => {
      try {
        const settled = error instanceof ApiError && (await onRefused?.(error, sent));
        if (typeof settled === "object") {
          if (here.current) onSaved?.(settled);
          return;
        }
        if (settled === "reported") return;
        if (settled && here.current) return fieldErrors.clear();
      } catch (further) {
        // What the answer was about could not be loaded. Saving again asks for it again.
        const why = `It was changed by someone else meanwhile, and that change could not be loaded. ${describeError(further)}`;
        if (here.current) return void show({ form: why });
      }
      if (!here.current) {
        toast.error(`What you wrote for the template you left was not saved. ${describeError(error)}`, {
          duration: Infinity,
        });
        return;
      }
      const key =
        error instanceof ApiError && error.code === "invalid-request"
          ? templateErrorKey(error.field, sent)
          : error instanceof ApiError && error.code === "template-name-in-use"
            ? "name"
            : "form";
      setLostAnswerAt(
        error instanceof ApiError && (error.status === UNREACHABLE || error.status >= 500) ? requestReadAt : undefined,
      );
      show({ [key]: key === "form" ? describeError(error) : sentence(error.message) });
    },
  });

  function onSave(event: React.FormEvent) {
    event.preventDefault();
    if (!saveLabel || saving.isPending || locked || blocked(form) !== null || show(checked())) return;
    saving.mutate(form);
  }

  const operator = me.data?.operator ?? "";
  const nothingToSave = blocked(form);
  const savedScope = isNew || revisionScope === undefined ? form.scope : revisionScope;
  return (
    <form noValidate onSubmit={onSave} aria-describedby="template-editor-intro">
      {/* What is saved is what was sent, so nothing can be written until the answer is there. */}
      <fieldset disabled={Boolean(saveLabel) && (saving.isPending || locked)} className="flex min-w-0 flex-col gap-6">
        <div id="template-editor-intro" className="text-muted-foreground -mt-2 max-w-prose">
          {intro}
        </div>

        {saveLabel && destination?.(form)}

        {isNew && (
          <Section title="Its name and who it is for">
            <div className="grid max-w-3xl gap-5">
              <Field
                label="Name"
                hint={
                  form.scope === "personal" ? (
                    <>
                      Written{" "}
                      <code className="font-mono">
                        {templateName({ ...form, name: form.name || "<name>" }, operator)}
                      </code>
                      . The name and the scope stay as they are once the template is saved.
                    </>
                  ) : (
                    "The name and the scope stay as they are once the template is saved."
                  )
                }
                error={errors.name}
              >
                {(control) => (
                  <Input
                    {...control}
                    ref={register("name")}
                    value={form.name}
                    autoComplete="off"
                    spellCheck={false}
                    className="font-mono"
                    placeholder="release"
                    onChange={(event) => update({ name: event.target.value }, "name")}
                    onBlur={(event) => left("name", event)}
                  />
                )}
              </Field>
              <fieldset>
                <legend id={`${scopeId}-legend`} className="mb-2 text-sm font-medium">
                  Scope
                </legend>
                <RadioGroup
                  ref={register("scope")}
                  aria-labelledby={`${scopeId}-legend`}
                  value={form.scope}
                  onValueChange={(scope) => update({ scope: scope as TemplateScope }, "scope", "name")}
                  className="gap-3 outline-none"
                >
                  {SCOPES.map((scope) => (
                    <div key={scope.value} className="flex items-start gap-2">
                      <RadioGroupItem
                        id={`${scopeId}-${scope.value}`}
                        value={scope.value}
                        aria-describedby={`${scopeId}-${scope.value}-means`}
                        className="mt-1 size-5"
                      />
                      <div>
                        <Label htmlFor={`${scopeId}-${scope.value}`} className="min-h-7 text-base font-normal">
                          {scope.label}
                        </Label>
                        <p id={`${scopeId}-${scope.value}-means`} className="text-muted-foreground text-sm">
                          {SCOPE_MEANS[scope.value]}
                        </p>
                      </div>
                    </div>
                  ))}
                </RadioGroup>
              </fieldset>
            </div>
          </Section>
        )}

        <Section title="What it is for">
          <div className="grid max-w-3xl gap-5">
            <Field
              label="Label"
              hint="The label of each token made from the template. Whoever uses it can change it."
              error={errors.label}
            >
              {(control) => (
                <Input
                  {...control}
                  ref={register("label")}
                  value={form.label}
                  autoComplete="off"
                  placeholder="Kynes release night"
                  onChange={(event) => update({ label: event.target.value }, "label")}
                  onBlur={(event) => left("label", event)}
                />
              )}
            </Field>
            <Hidden text={form.label} />
          </div>
        </Section>

        <Section
          title="What it grants"
          description={
            <p>
              Leave a grant's value empty when it varies, such as the repository to release. Whoever makes a token from
              the template gives it. Directives are rules in prose that bind every holder.
            </p>
          }
        >
          <OperatorChoice
            operator={WHOEVER_SIGNS}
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
            changing={fieldErrors.changing}
            left={left}
            blanks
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
            hint={
              form.lifetime === null
                ? "What you started from ends at a fixed time, which would have passed when the template is used. Choose one of these instead."
                : form.lifetime === "none"
                  ? "Tokens made from the template never expire."
                  : "Counted from when each token is signed."
            }
          />
        </Section>

        <Section
          title="Voucher limits"
          description={
            <p>
              Optional. They are filled in when a voucher is made from the template. A token made from it ignores them.
            </p>
          }
        >
          <div className="grid gap-6">
            <DurationChoice
              legend="The voucher can be used for"
              value={form.validFor}
              other={form.otherValidFor}
              others={[{ value: "none", label: "No time limit" }]}
              onChange={(validFor) => update({ validFor }, "validFor")}
              hint={
                form.validFor === null
                  ? "This voucher has a fixed deadline. Choose a duration or no time limit for this template."
                  : undefined
              }
              error={errors.validFor}
              errorRef={register("validFor")}
            />
            <Field
              label="Most tokens it yields"
              hint="Empty for no limit."
              error={errors.maxTokens}
              className="max-w-48"
            >
              {(control) => (
                <Input
                  {...control}
                  ref={register("maxTokens")}
                  inputMode="numeric"
                  autoComplete="off"
                  value={form.maxTokens}
                  onChange={(event) => update({ maxTokens: event.target.value }, "maxTokens")}
                  onBlur={(event) => left("maxTokens", event)}
                />
              )}
            </Field>
          </div>
        </Section>

        <div className="flex flex-col gap-3">
          {saveLabel && notice?.(form, replace)}
          {saveLabel && errors.form && (lostAnswerAt === undefined || lostAnswerAt === requestReadAt) && (
            <div ref={register("form")} tabIndex={-1} className="outline-none">
              <Alert variant="destructive">
                <CircleAlertIcon aria-hidden />
                <AlertTitle>The template was not saved</AlertTitle>
                <AlertDescription>
                  <p>{errors.form}</p>
                </AlertDescription>
              </Alert>
            </div>
          )}
          {saveLabel && savedScope === "team" && (
            <p className="text-muted-foreground max-w-prose text-sm">
              This is a team template: every operator and every configured client can read what you save.
            </p>
          )}
          <div className="flex flex-wrap items-center gap-3">
            {saveLabel && (
              <Button type="submit" disabled={nothingToSave !== null}>
                <SteadyLabel
                  icon={<SaveIcon aria-hidden />}
                  labels={[saveLabel, SAVING]}
                  shown={saving.isPending ? SAVING : saveLabel}
                />
              </Button>
            )}
            {secondaryAction}
            {nothingToSave !== null ? (
              <p className="text-muted-foreground text-sm">{nothingToSave}</p>
            ) : (
              showUnsavedChanges &&
              JSON.stringify(form) !== JSON.stringify(initialForm) && (
                <p role="status" className="text-warning text-sm">
                  Unsaved changes
                </p>
              )
            )}
          </div>
        </div>
      </fieldset>
    </form>
  );
}
