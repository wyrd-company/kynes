import { queryOptions, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import { CircleAlertIcon, FilePlusIcon } from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { BackLink } from "@/components/back-link";
import { LoadedNow } from "@/components/loaded-now";
import { PageHeading, Section } from "@/components/page";
import { NewTemplateEditor } from "@/components/save-as-template";
import { RevisedBy, TermsDifference } from "@/components/template-contents";
import { TemplateEditor } from "@/components/template-editor";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { ApiError, api, type Template, type TemplateRevision } from "@/lib/api";
import { templateQuery, templateRevisionsQuery, useMe } from "@/lib/queries";
import { differences, formFromTerms, type TemplateForm, templateName, toTerms } from "@/lib/template-form";

/** The template and all its revisions, as one answer that either both give or neither. */
const editedQuery = (id: string) =>
  queryOptions({
    queryKey: ["templates", "edited", id],
    queryFn: async () => {
      const [template, revisions] = await Promise.all([api.template(id), api.templateRevisions(id)]);
      return { template, revisions };
    },
  });

/** A new revision of a template, started from its current one or from the revision `from`. */
export function EditTemplateView({ id, from }: { id: string; from?: number }) {
  return (
    <LoadedNow
      query={editedQuery(id)}
      title="Edit template"
      missing={{
        title: "Template not found",
        text: "It has been deleted, or you cannot see it.",
        action: <Link to="/templates">See the templates</Link>,
      }}
    >
      {({ template, revisions }) => {
        // The revisions may have been read just after another one was added, so the current one is the first of them.
        const [current] = revisions;
        const start = from === undefined ? current : revisions.find((revision) => revision.revision === from);
        return <EditTemplate template={template} current={current} start={start ?? current} />;
      }}
    </LoadedNow>
  );
}

/** Another operator saved a revision after `seen`, the one this operator last saw as the current one. */
interface Meanwhile {
  seen: TemplateRevision;
  current: TemplateRevision;
}

function EditTemplate({
  template,
  current,
  start,
}: {
  template: Template;
  current: TemplateRevision;
  start: TemplateRevision;
}) {
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  const me = useMe();
  const [meanwhile, setMeanwhile] = useState<Meanwhile | null>(null);
  const [deleted, setDeleted] = useState(false);
  const [asNew, setAsNew] = useState<TemplateForm | null>(null);
  const name = templateName(template, me.data?.operator ?? "");
  const replaced = meanwhile?.current ?? current;
  const toTemplate = () => navigate({ to: "/templates/$id", params: { id: template.id } });

  /** The template was read or saved as `now`. Its list of revisions is older than that, and is read again before it is shown. */
  function keep(now: Template) {
    queryClient.setQueryData(templateQuery(template.id).queryKey, now);
    queryClient.removeQueries({ queryKey: templateRevisionsQuery(template.id).queryKey });
    void queryClient.invalidateQueries({ queryKey: ["templates"] });
  }

  async function save(form: TemplateForm): Promise<Template> {
    const saved = await api.reviseTemplate(template.id, replaced.revision, toTerms(form));
    keep(saved);
    toast.success(`Saved revision ${saved.revision} of ${name}.`);
    return saved;
  }

  /** Answers a save that came after someone else's change, and says whether it was one. */
  async function onRefused(error: ApiError, form: TemplateForm): Promise<Template | boolean> {
    const gone = () => {
      setDeleted(true);
      void queryClient.invalidateQueries({ queryKey: ["templates"] });
      return true;
    };
    if (error.status === 404) return gone();
    if (error.code !== "template-changed") return false;
    let now: TemplateRevision;
    try {
      [now] = await queryClient.fetchQuery({ ...templateRevisionsQuery(template.id), staleTime: 0 });
    } catch (further) {
      // It was changed, and deleted before the change could be read.
      if (further instanceof ApiError && further.status === 404) return gone();
      throw further;
    }
    if (differences(now, toTerms(form)).length === 0) {
      // This operator's own change, whose answer was lost, or the same change by someone else.
      const { id, scope, name: ownName } = template;
      const saved = { id, scope, name: ownName, ...now };
      keep(saved);
      toast.success(`Revision ${now.revision} of ${name} already holds what you wrote.`);
      return saved;
    }
    setMeanwhile({ seen: replaced, current: now });
    return true;
  }

  if (asNew)
    return (
      <>
        <BackLink to="/templates">Back to templates</BackLink>
        <PageHeading title="New template" />
        <NewTemplateEditor
          initialForm={asNew}
          intro={<p>This is what you wrote for the template that was deleted. Saving it makes a new one.</p>}
          onSaved={({ id }) => void navigate({ to: "/templates/$id", params: { id } })}
        />
      </>
    );

  return (
    <>
      <BackLink to="/templates/$id" params={{ id: template.id }}>
        Back to {name}
      </BackLink>
      <PageHeading title={start === current ? `Edit ${name}` : `Restore ${name}`} />
      <TemplateEditor
        initialForm={formFromTerms(start, template)}
        intro={
          start === current ? (
            <p>
              Saving adds revision {replaced.revision + 1}. Every earlier revision is kept, and what was made from them
              stays as it is.
            </p>
          ) : (
            <p>
              This is the content of revision {start.revision}. Save it as it is to restore it, or change it first.
              Saving adds revision {replaced.revision + 1}, and every earlier one is kept.
            </p>
          )
        }
        save={save}
        onSaved={toTemplate}
        onRefused={onRefused}
        saveLabel={`Save as revision ${replaced.revision + 1}`}
        blocked={(form) => {
          if (deleted) return "The template has been deleted.";
          return differences(replaced, toTerms(form)).length > 0
            ? null
            : `This is what revision ${replaced.revision} holds.`;
        }}
        notice={(form) =>
          deleted ? (
            <Asking about="deleted">
              <AlertTitle>This template has been deleted</AlertTitle>
              <AlertDescription>
                <p className="max-w-prose">
                  Someone deleted it while you were editing. What you wrote is still in this form, and you can save it
                  as a new template.
                </p>
                <Button type="button" className="mt-2" onClick={() => setAsNew(form)}>
                  <FilePlusIcon aria-hidden />
                  Make a new template
                </Button>
              </AlertDescription>
            </Asking>
          ) : meanwhile || start !== current ? (
            <div className="flex flex-col gap-4">
              {meanwhile && <ChangedMeanwhile meanwhile={meanwhile} />}
              <Section
                title={`What this changes in revision ${replaced.revision}`}
                description={
                  <p>
                    Saved by <RevisedBy revision={replaced} />.
                  </p>
                }
              >
                <TermsDifference
                  before={replaced}
                  after={toTerms(form)}
                  same={`Nothing: revision ${replaced.revision} already holds this.`}
                />
              </Section>
            </div>
          ) : null
        }
        secondaryAction={
          meanwhile && !deleted ? (
            <Button type="button" variant="outline" onClick={toTemplate}>
              Drop my changes
            </Button>
          ) : null
        }
      />
    </>
  );
}

/** What someone else changed while the operator was editing. */
function ChangedMeanwhile({ meanwhile: { seen, current } }: { meanwhile: Meanwhile }) {
  const added = current.revision - seen.revision;
  return (
    <>
      <Asking about={current.revision}>
        <AlertTitle>Your changes are not saved</AlertTitle>
        <AlertDescription>
          <p className="max-w-prose">
            {added > 1
              ? `${added} revisions were saved while you were editing, the last one by `
              : `Revision ${current.revision} was saved while you were editing, by `}
            <RevisedBy revision={current} />. See below what changed, and what your version changes in that. Saving
            yours replaces it, and every revision is kept.
          </p>
        </AlertDescription>
      </Asking>
      <Section title={`Changed since revision ${seen.revision}`}>
        <TermsDifference
          before={seen}
          after={current}
          same={`Revision ${current.revision} holds the same as revision ${seen.revision}.`}
        />
      </Section>
    </>
  );
}

/** A notice that needs an answer, so it takes the focus, and takes it again when it is about something else. */
function Asking({ about, children }: { about: string | number; children: ReactNode }) {
  const notice = useRef<HTMLDivElement>(null);
  // biome-ignore lint/correctness/useExhaustiveDependencies: only another subject asks again.
  useEffect(() => notice.current?.focus(), [about]);
  return (
    <Alert ref={notice} tabIndex={-1} variant="warning" className="outline-none">
      <CircleAlertIcon aria-hidden />
      {children}
    </Alert>
  );
}
