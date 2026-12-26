import { useQueryClient } from "@tanstack/react-query";
import { CircleAlertIcon } from "lucide-react";
import { createContext, type ReactNode, useContext, useRef, useState } from "react";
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
  onFormChange,
  intro,
  notice,
  onSaved,
}: {
  initialForm: TemplateForm;
  written?: TemplateForm;
  onFormChange?: (form: TemplateForm) => void;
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
      onFormChange={onFormChange}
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
      template.start(formFromTokenForm(next.form));
    },
    reset() {
      setDraft(undefined);
      template.reset();
    },
  };
}

type DraftAction = "restore" | "undo" | "restore-again";

const DRAFT_NOTICE = {
  restore: "Newer terms from the form replaced your template edits",
  undo: "Earlier template terms restored",
  "restore-again": "Restore undone",
};

interface TemplateDraft {
  initial: TemplateForm;
  written: TemplateForm;
  alternative?: { form: TemplateForm; action: DraftAction };
}

function termsContent(form: TemplateForm) {
  return draftContent({ ...form, name: "", scope: "personal" });
}

/** Opens a copy using the current source terms and keeps the identity of the template being written. */
function openDraft(initial: TemplateForm, old?: TemplateDraft): TemplateDraft {
  if (!old) return { initial, written: initial };
  if (termsContent(old.initial) === termsContent(initial)) return old;
  const { name, scope } = old.written;
  const earlier =
    termsContent(old.written) !== termsContent(old.initial)
      ? old.written
      : old.alternative && old.alternative.action !== "undo"
        ? old.alternative.form
        : undefined;
  return {
    initial,
    written: { ...initial, name, scope },
    alternative: earlier && { form: earlier, action: "restore" },
  };
}

function TemplateDraftEditor({
  draft,
  intro,
  onChange,
  onSaved,
}: {
  draft: TemplateDraft;
  intro: ReactNode;
  onChange: (draft: TemplateDraft) => void;
  onSaved: (template: Template) => void;
}) {
  const [alternative, setAlternative] = useState(draft.alternative);
  const notice = useRef<HTMLDivElement>(null);
  return (
    <NewTemplateEditor
      initialForm={draft.initial}
      written={draft.written}
      intro={intro}
      onFormChange={(written) => onChange({ ...draft, written, alternative })}
      notice={(form, replace) => {
        if (!alternative) return null;
        const restoring = alternative.action !== "undo";
        return (
          <Alert ref={notice} tabIndex={-1} variant={alternative.action === "restore" ? "warning" : "info"}>
            <CircleAlertIcon aria-hidden />
            <AlertTitle className="line-clamp-none">{DRAFT_NOTICE[alternative.action]}</AlertTitle>
            <AlertDescription>
              <Button
                type="button"
                variant="outline"
                onClick={() => {
                  const written = { ...alternative.form, name: form.name, scope: form.scope };
                  const next: TemplateDraft["alternative"] = { form, action: restoring ? "undo" : "restore-again" };
                  replace(written);
                  setAlternative(next);
                  onChange({ ...draft, written, alternative: next });
                  requestAnimationFrame(() => notice.current?.focus());
                }}
              >
                {restoring ? "Restore earlier template terms" : "Undo restore"}
              </Button>
            </AlertDescription>
          </Alert>
        );
      }}
      onSaved={onSaved}
    />
  );
}

/** Keeps a template draft while the operator goes between the two forms on one page. */
export function useTemplateDraft(back: string, intro: ReactNode, onSaved?: (template: Template) => void) {
  const [open, setOpen] = useState<TemplateDraft>();
  const latest = useRef<TemplateDraft | undefined>(undefined);

  function reset() {
    latest.current = undefined;
    setOpen(undefined);
  }

  return {
    hasWritten: latest.current !== undefined,
    start(initial: TemplateForm) {
      const next = openDraft(initial, latest.current);
      latest.current = next;
      setOpen(next);
    },
    reset,
    editor: open ? (
      <>
        <FormBackButton
          onClick={() => {
            const draft = latest.current;
            if (draft && !draft.alternative && draftContent(draft.initial) === draftContent(draft.written)) {
              reset();
            } else {
              setOpen(undefined);
            }
          }}
        >
          {back}
        </FormBackButton>
        <PageHeading title="Save as template" />
        <TemplateDraftEditor
          draft={open}
          intro={intro}
          onChange={(next) => {
            latest.current = next;
          }}
          onSaved={(saved) => {
            onSaved?.(saved);
            reset();
          }}
        />
      </>
    ) : null,
  };
}

const LinkedDrafts = createContext<Map<string, TemplateDraft> | null>(null);

/** Keeps copies opened through links within this signed-in operator's browser tab. */
export function LinkedTemplateDrafts({ children }: { children: ReactNode }) {
  const [drafts] = useState(() => new Map<string, TemplateDraft>());
  return <LinkedDrafts.Provider value={drafts}>{children}</LinkedDrafts.Provider>;
}

export function LinkedTemplateEditor({
  source,
  initial,
  intro,
  onSaved,
}: {
  source: string;
  initial: TemplateForm;
  intro: ReactNode;
  onSaved: (template: Template) => void;
}) {
  const drafts = useContext(LinkedDrafts);
  const [draft] = useState(() => openDraft(initial, drafts?.get(source)));
  return (
    <TemplateDraftEditor
      draft={draft}
      intro={intro}
      onChange={(next) => drafts?.set(source, next)}
      onSaved={(saved) => {
        drafts?.delete(source);
        onSaved(saved);
      }}
    />
  );
}
