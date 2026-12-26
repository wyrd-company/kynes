import { useQueryClient } from "@tanstack/react-query";
import { ArrowLeftIcon } from "lucide-react";
import { type ReactNode, type RefObject, useRef, useState } from "react";
import { toast } from "sonner";
import { PageHeading } from "@/components/page";
import { TemplateEditor } from "@/components/template-editor";
import type { TokenDraft } from "@/components/token-editor";
import { Button } from "@/components/ui/button";
import { api, type Template } from "@/lib/api";
import { templateQuery, templatesQuery, useMe } from "@/lib/queries";
import { differences, formFromTokenForm, type TemplateForm, templateName, toTerms } from "@/lib/template-form";
import type { TokenForm } from "@/lib/token-form";

/** The editor for a new template, wherever its content comes from. */
export function NewTemplateEditor({
  initialForm,
  written,
  keep,
  intro,
  onSaved,
}: {
  initialForm: TemplateForm;
  written?: TemplateForm;
  keep?: RefObject<TemplateForm>;
  intro: ReactNode;
  onSaved: (template: Template) => void;
}) {
  const queryClient = useQueryClient();
  const me = useMe();
  const operator = me.data?.operator ?? "";
  return (
    <TemplateEditor
      isNew
      initialForm={initialForm}
      written={written}
      keep={keep}
      intro={intro}
      saveLabel="Save template"
      save={async (form) => {
        const template = await api.createTemplate(form.scope, form.name, toTerms(form));
        queryClient.setQueryData(templateQuery(template.id).queryKey, template);
        void queryClient.invalidateQueries({ queryKey: ["templates"] });
        toast.success(`Saved the template ${templateName(template, operator)}.`);
        return template;
      }}
      onSaved={onSaved}
      onRefused={async (error, form) => {
        if (error.code !== "template-name-in-use") return false;
        // It may be this very template, saved before, whose answer was lost.
        const templates = await queryClient.fetchQuery({ ...templatesQuery, staleTime: 0 }).catch(() => []);
        const saved = templates.find(({ scope, name }) => scope === form.scope && name === form.name);
        const mine = saved?.revision === 1 && saved["revised-by"] === operator;
        if (!mine || differences(saved, toTerms(form)).length > 0) return false;
        toast.success(`The template ${templateName(saved, operator)} already holds what you wrote.`);
        return saved;
      }}
    />
  );
}

/** What was written for a template, and the token form it was made from. */
interface Written {
  of: string;
  form: TemplateForm;
}

/**
 * Lets a view hand its token form to the template editor, which takes the form's place until the template is saved or left. The token form is then as
 * it was, with its preview and what Undo restores, and what was written for the template is there again for as long as it comes from the same token.
 */
export function useSaveAsTemplate(back: string) {
  const [left, setLeft] = useState<{ draft: TokenDraft; open: boolean; written: Written | null } | null>(null);
  return {
    /** What the token form held when it was left. */
    draft: left?.draft,
    onSaveAsTemplate: (draft: TokenDraft) => setLeft({ draft, open: true, written: left?.written ?? null }),
    reset: () => setLeft(null),
    /** The template editor, while it is open. */
    editor: left?.open ? (
      <SaveAsTemplate
        form={left.draft.form}
        written={left.written}
        back={back}
        onDone={(written) => setLeft({ draft: left.draft, open: false, written })}
      />
    ) : null,
  };
}

function SaveAsTemplate({
  form,
  written,
  back,
  onDone,
}: {
  form: TokenForm;
  written: Written | null;
  back: string;
  onDone: (written: Written | null) => void;
}) {
  const of = JSON.stringify(form);
  const [initialForm] = useState(() => formFromTokenForm(form));
  const now = useRef(initialForm);
  return (
    <>
      <p className="mb-4">
        <Button
          variant="ghost"
          size="sm"
          className="text-muted-foreground -ml-2.5"
          onClick={() => onDone({ of, form: now.current })}
        >
          <ArrowLeftIcon aria-hidden />
          {back}
        </Button>
      </p>
      <PageHeading title="Save as template" />
      <NewTemplateEditor
        initialForm={initialForm}
        written={written?.of === of ? written.form : undefined}
        keep={now}
        intro={
          <p>
            The template keeps what you filled in, except who the token is for. Empty the values that vary. Nothing is
            signed, and the token is as you left it when you go back.
          </p>
        }
        onSaved={() => onDone(null)}
      />
    </>
  );
}
