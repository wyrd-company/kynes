import { useQuery, useQueryClient } from "@tanstack/react-query";
import { UndoIcon } from "lucide-react";
import { useState } from "react";
import { Field } from "@/components/field";
import { Section } from "@/components/page";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { ApiError, describeError, type Template } from "@/lib/api";
import { templateQuery, templatesQuery } from "@/lib/queries";
import { templateName } from "@/lib/template-form";

/** Fills a token form in from a template, as its current revision has it then, and says which it was. */
export function TemplatePicker<Before>({
  filledIn,
  unchanged,
  operator,
  error,
  onError,
  onPick,
  onUndo,
  hint = "It fills in everything but the subject. You can change all of it.",
  disabled = false,
}: {
  filledIn: { template: Template; before: Before } | null;
  /** Whether the form is still as the template filled it in, so that undoing loses nothing. */
  unchanged: boolean;
  operator: string;
  /** Why the form could not be filled in from the last template that was chosen. */
  error: string | undefined;
  onError: (error: string | undefined) => void;
  onPick: (template: Template) => void;
  onUndo: (before: Before) => void;
  hint?: string;
  disabled?: boolean;
}) {
  const queryClient = useQueryClient();
  const templates = useQuery(templatesQuery);
  const [fetching, setFetching] = useState(false);

  async function pick(id: string) {
    onError(undefined);
    setFetching(true);
    try {
      // The list may be older than the template's current revision, which is the one that every use takes.
      onPick(await queryClient.fetchQuery({ ...templateQuery(id), staleTime: 0 }));
    } catch (error) {
      const gone = error instanceof ApiError && error.status === 404;
      onError(gone ? "That template has been deleted. Your form is as it was." : describeError(error));
      if (gone) void templates.refetch();
    } finally {
      setFetching(false);
    }
  }

  if (templates.data?.length === 0 && !filledIn && !error) return null;
  return (
    <Section>
      <Field
        label="Start from a template"
        hint={hint}
        error={error ?? (templates.isError ? describeError(templates.error) : undefined)}
        className="max-w-md"
      >
        {(control) => (
          <Select value={filledIn?.template.id ?? ""} onValueChange={(id) => id && void pick(id)}>
            <SelectTrigger {...control} disabled={disabled || !templates.data || fetching}>
              <SelectValue placeholder="Choose a template" />
            </SelectTrigger>
            <SelectContent>
              {(templates.data ?? []).map((template) => (
                <SelectItem key={template.id} value={template.id} className="font-mono">
                  {templateName(template, operator)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        )}
      </Field>
      {filledIn && (
        <div className="mt-3 flex min-h-9 flex-wrap items-center gap-2">
          <p role="status" className="text-sm wrap-anywhere">
            Filled in from <span className="font-mono">{templateName(filledIn.template, operator)}</span>, revision{" "}
            {filledIn.template.revision}.
          </p>
          {unchanged && (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              disabled={disabled || fetching}
              onClick={() => onUndo(filledIn.before)}
            >
              <UndoIcon aria-hidden />
              Undo
            </Button>
          )}
        </div>
      )}
    </Section>
  );
}
