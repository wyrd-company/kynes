import { useQueryClient } from "@tanstack/react-query";
import { ArrowLeftIcon } from "lucide-react";
import type { ReactNode } from "react";
import { toast } from "sonner";
import { PageHeading } from "@/components/page";
import { TemplateEditor } from "@/components/template-editor";
import { Button } from "@/components/ui/button";
import { api, type Template } from "@/lib/api";
import { templateQuery, useMe } from "@/lib/queries";
import { formFromTokenForm, type TemplateForm, templateName, toTerms } from "@/lib/template-form";
import type { TokenForm } from "@/lib/token-form";

/** The editor for a new template, wherever its content comes from. */
export function NewTemplateEditor({
  initialForm,
  intro,
  onSaved,
}: {
  initialForm: TemplateForm;
  intro: ReactNode;
  onSaved: (template: Template) => void;
}) {
  const queryClient = useQueryClient();
  const me = useMe();
  return (
    <TemplateEditor
      isNew
      initialForm={initialForm}
      intro={intro}
      saveLabel="Save template"
      save={async (form) => {
        const template = await api.createTemplate(form.scope, form.name, toTerms(form));
        queryClient.setQueryData(templateQuery(template.id).queryKey, template);
        void queryClient.invalidateQueries({ queryKey: ["templates"] });
        toast.success(`Saved the template ${templateName(template, me.data?.operator ?? "")}.`);
        onSaved(template);
      }}
    />
  );
}

/** What a token form holds, as a new template. It takes the form's place until it is saved or left, and the form is as it was afterwards. */
export function SaveAsTemplate({ form, back, onDone }: { form: TokenForm; back: string; onDone: () => void }) {
  return (
    <>
      <p className="mb-4">
        <Button variant="ghost" size="sm" className="text-muted-foreground -ml-2.5" onClick={onDone}>
          <ArrowLeftIcon aria-hidden />
          {back}
        </Button>
      </p>
      <PageHeading title="Save as template" />
      <NewTemplateEditor
        initialForm={formFromTokenForm(form)}
        intro={
          <p>
            The template keeps what you filled in, except who the token is for. Empty the values that vary. Nothing is
            signed, and the token is as you left it when you go back.
          </p>
        }
        onSaved={onDone}
      />
    </>
  );
}
