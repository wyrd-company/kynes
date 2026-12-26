import { useQueryClient } from "@tanstack/react-query";
import { CircleAlertIcon } from "lucide-react";
import { type ReactNode, type RefObject, useRef, useState } from "react";
import { toast } from "sonner";
import { FormBackButton } from "@/components/back-link";
import { PageHeading } from "@/components/page";
import { TemplateEditor } from "@/components/template-editor";
import type { TokenDraft } from "@/components/token-editor";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { api, type Template } from "@/lib/api";
import { templateQuery, templatesQuery, useMe } from "@/lib/queries";
import { draftContent } from "@/lib/request-draft";
import { differences, formFromTokenForm, type TemplateForm, templateName, toTerms } from "@/lib/template-form";

/** The editor for a new template, wherever its content comes from. */
export function NewTemplateEditor({
  initialForm,
  written,
  keep,
  intro,
  notice,
  onSaved,
}: {
  initialForm: TemplateForm;
  written?: TemplateForm;
  keep?: RefObject<TemplateForm | null>;
  intro: ReactNode;
  notice?: (form: TemplateForm, replace: (form: TemplateForm) => void) => ReactNode;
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
      notice={notice}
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

/** Keeps the token editor, including its preview and Undo, while creating a separate template. */
export function useSaveAsTemplate(back: string, onSaved?: (template: Template) => void) {
  const [draft, setDraft] = useState<TokenDraft>();
  const template = useTemplateDraft(
    back,
    <p>
      The template keeps what you filled in, except who the token is for. Empty the values that vary. Nothing is signed,
      and the token is as you left it when you go back.
    </p>,
    onSaved,
  );
  return {
    ...template,
    draft,
    onSaveAsTemplate(next: TokenDraft) {
      setDraft(next);
      template.start(formFromTokenForm(next.form), draftContent(next.form));
    },
    reset() {
      setDraft(undefined);
      template.reset();
    },
  };
}

interface TemplateDraft {
  source: string;
  initial: TemplateForm;
  written: TemplateForm;
  earlier?: TemplateForm;
  restored?: boolean;
  open: boolean;
}

/** Starts from the current form and keeps the name, scope and any template edits made independently. */
export function useTemplateDraft(back: string, intro: ReactNode, onSaved?: (template: Template) => void) {
  const [session, setSession] = useState<TemplateDraft>();
  const keep = useRef<TemplateForm | null>(null);
  const notice = useRef<HTMLDivElement>(null);
  return {
    hasWritten: session !== undefined,
    start(initial: TemplateForm, source = draftContent(initial)) {
      setSession((old) => {
        if (!old) return { source, initial, written: initial, open: true };
        if (old.source === source) return { ...old, open: true };
        const { name, scope } = old.written;
        const changedTerms = draftContent({ ...old.written, name: old.initial.name, scope: old.initial.scope });
        const earlier = changedTerms !== draftContent(old.initial) ? old.written : old.earlier;
        return { source, initial, written: { ...initial, name, scope }, open: true, earlier };
      });
    },
    resume: () => setSession((old) => old && { ...old, open: true }),
    reset: () => setSession(undefined),
    editor: session?.open ? (
      <>
        <FormBackButton
          onClick={() => {
            const written = keep.current ?? session.written;
            setSession(
              !session.earlier && draftContent(session.initial) === draftContent(written)
                ? undefined
                : { ...session, written, restored: false, open: false },
            );
          }}
        >
          {back}
        </FormBackButton>
        <PageHeading title="Save as template" />
        <NewTemplateEditor
          initialForm={session.initial}
          written={session.written}
          keep={keep}
          intro={intro}
          notice={(form, replace) => {
            const earlier = session.earlier;
            if (!earlier && !session.restored) return null;
            return (
              <Alert ref={notice} tabIndex={-1} variant={earlier ? "warning" : "info"}>
                <CircleAlertIcon aria-hidden />
                <AlertTitle>
                  {earlier
                    ? "Newer terms from the form replaced your template edits"
                    : "Earlier template terms restored"}
                </AlertTitle>
                {earlier && (
                  <AlertDescription>
                    <Button
                      type="button"
                      variant="outline"
                      onClick={() => {
                        replace({ ...earlier, name: form.name, scope: form.scope });
                        setSession((old) => old && { ...old, earlier: undefined, restored: true });
                        requestAnimationFrame(() => notice.current?.focus());
                      }}
                    >
                      Restore earlier template terms
                    </Button>
                  </AlertDescription>
                )}
              </Alert>
            );
          }}
          onSaved={(saved) => {
            onSaved?.(saved);
            setSession(undefined);
          }}
        />
      </>
    ) : null,
  };
}
