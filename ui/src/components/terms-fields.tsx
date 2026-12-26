import { useQuery } from "@tanstack/react-query";
import { ListPlusIcon, PlusIcon, Trash2Icon } from "lucide-react";
import { type FocusEvent, type ReactNode, useId, useRef, useState } from "react";
import { Field, FieldError } from "@/components/field";
import { SourceMark } from "@/components/source-mark";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { Textarea } from "@/components/ui/textarea";
import { VisibleText } from "@/components/visible-text";
import { grantNamesQuery } from "@/lib/queries";
import { DURATIONS, formatDuration } from "@/lib/time";
import {
  type Errors,
  emptyDirective,
  emptyGrant,
  type Row,
  rowField,
  type TermSource,
  type TermsForm,
} from "@/lib/token-form";
import { hasHidden } from "@/lib/visible";

// The fields of a token's terms, which the token editor and the template editor share.

export type Register = (key: string) => (element: HTMLElement | null) => void;

/** The errors of a form by field, and the elements that take the focus when their field has one. */
export function useFieldErrors(atFirst: Errors = {}) {
  const [errors, setErrors] = useState<Errors>(atFirst);
  const elements = useRef<Record<string, HTMLElement | null>>({});
  return {
    errors,
    register: ((key) => (element) => {
      elements.current[key] = element;
    }) as Register,
    clear: () => setErrors({}),
    /** Shows `found` in place of any earlier errors, and moves to the first in `order`. Returns whether there is any. */
    show(found: Errors, order: string[]): boolean {
      setErrors(found);
      const first = order.find((key) => found[key]);
      // The form can still be locked, when the errors came with the answer to what it sent, and a locked field takes no focus.
      const focus = () => {
        const field = first && elements.current[first];
        if (!field) return;
        if (field.matches(":disabled")) requestAnimationFrame(focus);
        else field.focus();
      };
      requestAnimationFrame(focus);
      return first !== undefined;
    },
    /** Takes the errors off these fields, which the operator is changing, and off the form as a whole. */
    changing(...keys: string[]) {
      if (!keys.some((key) => errors[key] || errors.form)) return;
      setErrors((old) =>
        Object.fromEntries(Object.entries(old).filter(([key]) => key !== "form" && !keys.includes(key))),
      );
    },
    /**
     * Shows what `found` says about one field that the operator leaves. When they leave it for the button that submits the form, that checks
     * every field, and an error put in here would move the button away under the pointer.
     */
    left(key: string, { relatedTarget: to }: FocusEvent, found: Errors) {
      if (to instanceof HTMLButtonElement && to.type === "submit") return;
      setErrors((old) => {
        const { [key]: _, ...others } = old;
        return found[key] ? { ...others, [key]: found[key] } : others;
      });
    },
  };
}

/** The keys of the rows' fields, in the order they are on the page. */
export function rowOrder(rows: Row[]): string[] {
  return rows.flatMap((row) => [rowField(row.key, "name"), rowField(row.key, "value"), rowField(row.key, "text")]);
}

/** A note under a field whose text holds characters that would otherwise be invisible. */
export function Hidden({ text, multiline = false }: { text: string; multiline?: boolean }) {
  if (!hasHidden(text, multiline ? "\n" : "")) return null;
  return (
    <p className="text-warning -mt-3 text-sm wrap-anywhere">
      This holds characters you cannot see: <VisibleText text={text} multiline={multiline} />
    </p>
  );
}

export function OperatorChoice({
  operator,
  form,
  update,
  error,
  register,
  source,
  reserveSource,
}: {
  /** Whose handle the grant holds, in words when it is not known yet. */
  operator: string;
  form: TermsForm;
  update: (change: Partial<TermsForm>) => void;
  error?: string;
  register: Register;
  source?: TermSource;
  reserveSource?: boolean;
}) {
  const id = useId();
  return (
    <fieldset className="mb-6 rounded-md border p-4">
      <legend className="px-1 text-sm font-medium">
        Operator choice <SourceMark source={source} reserve={reserveSource} />
      </legend>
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
        Adds the grant <code className="font-mono">operator = {operator}</code>: the holder works for that operator. It
        may register them as the operator for its commits and pushes, and act on their behalf within the token's other
        grants and directives. It still brings them the decisions it would otherwise bring them.
      </p>
      <FieldError error={error} />
    </fieldset>
  );
}

/** The grants and directives, and the buttons that add one. With `blanks`, a grant that has a name and no value is left blank, and says so. */
export function TermsRows({
  rows,
  setRows,
  errors,
  register,
  changing,
  left,
  blanks = false,
  reserveSources = false,
}: {
  rows: Row[];
  setRows: (change: (rows: Row[]) => Row[]) => void;
  errors: Errors;
  register: Register;
  changing: (...keys: string[]) => void;
  left: (key: string, event: FocusEvent) => void;
  blanks?: boolean;
  reserveSources?: boolean;
}) {
  const names = useQuery(grantNamesQuery);
  const listId = useId();
  let grantNumber = 0;
  let directiveNumber = 0;

  function updateRow(key: string, change: Partial<Row>) {
    setRows((old) =>
      old.map((row) => {
        if (row.key !== key) return row;
        const updated = { ...row, ...change } as Row;
        if (row.source) {
          updated.source = { ...row.source };
          for (const field of ["name", "value", "delegable", "text"] as const) {
            if (field in change) delete updated.source[field];
          }
        }
        return updated;
      }),
    );
    changing(rowField(key, "name"), rowField(key, "value"), rowField(key, "text"));
  }

  return (
    <>
      <datalist id={listId}>
        {(names.data ?? []).map((name) => (
          <option key={name} value={name} />
        ))}
      </datalist>
      {rows.length === 0 && (
        <p className="text-muted-foreground text-sm">No grants or directives. Add a grant or a directive below.</p>
      )}
      <ol className="flex flex-col gap-3">
        {rows.map((row) => {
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
                  onClick={() => setRows((old) => old.filter((other) => other.key !== row.key))}
                  aria-label={`Remove ${title.toLowerCase()}`}
                >
                  <Trash2Icon aria-hidden />
                  Remove
                </Button>
                <div className="clear-both" />
                {row.type === "grant" ? (
                  <div
                    className={
                      reserveSources
                        ? "grid items-start gap-4 md:grid-cols-[minmax(0,14rem)_minmax(0,1fr)_14rem]"
                        : "grid items-start gap-4 sm:grid-cols-[minmax(0,14rem)_minmax(0,1fr)_auto]"
                    }
                  >
                    <Field
                      label={
                        <>
                          Name <SourceMark source={row.source?.name} reserve={reserveSources} />
                        </>
                      }
                      error={errors[rowField(row.key, "name")]}
                    >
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
                          onBlur={(event) => left(rowField(row.key, "name"), event)}
                        />
                      )}
                    </Field>
                    <Field
                      label={
                        <>
                          Value{!blanks && row.leftBlank && " (required)"}{" "}
                          <SourceMark source={row.source?.value} reserve={reserveSources} />
                        </>
                      }
                      error={errors[rowField(row.key, "value")]}
                      hint={
                        row.value
                          ? undefined
                          : blanks
                            ? row.name.trim() && "Left blank: whoever uses the template gives the value."
                            : row.leftBlank && "The template leaves this value to you."
                      }
                    >
                      {(control) => (
                        <Input
                          {...control}
                          ref={register(rowField(row.key, "value"))}
                          value={row.value}
                          required={!blanks && row.leftBlank}
                          autoComplete="off"
                          spellCheck={false}
                          className="font-mono"
                          placeholder={blanks || row.leftBlank ? undefined : "wyrd-company/kynes"}
                          onChange={(event) => updateRow(row.key, { value: event.target.value })}
                          onBlur={(event) => left(rowField(row.key, "value"), event)}
                        />
                      )}
                    </Field>
                    <DelegableBox
                      checked={row.delegable}
                      onChange={(delegable) => updateRow(row.key, { delegable })}
                      source={row.source?.delegable}
                      reserveSource={reserveSources}
                    />
                  </div>
                ) : (
                  <Field
                    label={
                      <>
                        Text <SourceMark source={row.source?.text} reserve={reserveSources} />
                      </>
                    }
                    error={errors[rowField(row.key, "text")]}
                  >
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
      <div className="mt-4 flex flex-wrap gap-2">
        <Button type="button" variant="outline" size="sm" onClick={() => setRows((old) => [...old, emptyGrant()])}>
          <PlusIcon aria-hidden />
          Add grant
        </Button>
        <Button type="button" variant="outline" size="sm" onClick={() => setRows((old) => [...old, emptyDirective()])}>
          <ListPlusIcon aria-hidden />
          Add directive
        </Button>
      </div>
    </>
  );
}

function DelegableBox({
  checked,
  onChange,
  source,
  reserveSource,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  source?: TermSource;
  reserveSource?: boolean;
}) {
  const id = useId();
  return (
    <div className={reserveSource ? "flex h-10 items-center gap-2 md:mt-8" : "flex h-10 items-center gap-2 sm:mt-6"}>
      <Checkbox id={id} className="size-5" checked={checked} onCheckedChange={(value) => onChange(value === true)} />
      <Label htmlFor={id} className="text-base font-normal">
        Delegable <SourceMark source={source} />
      </Label>
    </div>
  );
}

/** One choice among durations, in seconds, and `others` that are none, such as "none". `value` is null while nothing is chosen. */
export function DurationChoice<Other extends string>({
  legend,
  value,
  other,
  others,
  onChange,
  error,
  errorRef,
  hint,
  children,
}: {
  legend: ReactNode;
  value: number | Other | null;
  /** A duration on offer besides the usual ones. */
  other?: number;
  others: { value: Other; label: string }[];
  onChange: (value: number | Other) => void;
  error?: string;
  errorRef: (element: HTMLElement | null) => void;
  hint?: ReactNode;
  /** What belongs to the choice, between it and its hint. */
  children?: ReactNode;
}) {
  const id = useId();
  const durations = other === undefined ? DURATIONS : [...DURATIONS, other].sort((a, b) => a - b);
  const options = [
    ...durations.map((seconds) => ({
      key: String(seconds),
      value: seconds as number | Other,
      label: formatDuration(seconds),
    })),
    ...others.map((option) => ({
      key: option.value as string,
      value: option.value as number | Other,
      label: option.label,
    })),
  ];
  return (
    <fieldset aria-describedby={hint ? `${id}-hint` : undefined}>
      <legend id={`${id}-legend`} className="mb-3 text-sm font-medium">
        {legend}
      </legend>
      <RadioGroup
        ref={errorRef}
        aria-labelledby={`${id}-legend`}
        aria-invalid={error ? true : undefined}
        aria-describedby={error ? `${id}-error` : undefined}
        value={value === null ? "" : String(value)}
        onValueChange={(key) => {
          const chosen = options.find((option) => option.key === key);
          if (chosen) onChange(chosen.value);
        }}
        className="flex flex-wrap gap-2 outline-none"
      >
        {options.map((option) => (
          <Label
            key={option.key}
            htmlFor={`${id}-${option.key}`}
            className="has-[[data-state=checked]]:border-primary has-[[data-state=checked]]:bg-accent bg-card flex h-10 cursor-pointer items-center gap-2 rounded-md border px-3 text-base font-normal"
          >
            <RadioGroupItem id={`${id}-${option.key}`} value={option.key} />
            {option.label}
          </Label>
        ))}
      </RadioGroup>
      {children}
      {hint && (
        <p id={`${id}-hint`} className="mt-4" aria-live="polite">
          {hint}
        </p>
      )}
      <FieldError id={`${id}-error`} error={error} />
    </fieldset>
  );
}
