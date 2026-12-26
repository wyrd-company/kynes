import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import { CircleAlertIcon, HistoryIcon, PencilIcon, PlusIcon, RotateCwIcon, Trash2Icon } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { toast } from "sonner";
import { BackLink } from "@/components/back-link";
import { Field } from "@/components/field";
import { PageHeading, Section } from "@/components/page";
import { SetApart } from "@/components/set-apart";
import { SteadyLabel } from "@/components/steady-label";
import { RevisedBy, ScopeBadge, TermsDifference, TermsSummary } from "@/components/template-contents";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "@/components/ui/alert-dialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { ApiError, api, describeError, type Template, type TemplateRevision } from "@/lib/api";
import { templateQuery, templateRevisionsQuery, useMe } from "@/lib/queries";
import { useStillHere } from "@/lib/still-here";
import { templateName } from "@/lib/template-form";

/** One template: what it holds, its revisions, and how any two of them differ. */
export function TemplateDetailView({ id }: { id: string }) {
  const template = useQuery(templateQuery(id));
  const revisions = useQuery(templateRevisionsQuery(id));
  const me = useMe();
  const error = template.error ?? revisions.error;
  const missing = error instanceof ApiError && error.status === 404;

  // The two are fetched apart. Both views of the template show the one with the higher number, so that they agree.
  const list = revisions.data ?? [];
  const current = list[0] && template.data && list[0].revision > template.data.revision ? list[0] : template.data;

  return (
    <>
      <BackLink to="/templates">Back to templates</BackLink>
      {error ? (
        <>
          <PageHeading title="Template" />
          <Alert variant="destructive">
            <CircleAlertIcon aria-hidden />
            <AlertTitle>{missing ? "Template not found" : "The template could not be loaded"}</AlertTitle>
            <AlertDescription>
              <p>{missing ? "It has been deleted, or you cannot see it." : describeError(error)}</p>
              {!missing && (
                <Button
                  variant="outline"
                  size="sm"
                  className="mt-2"
                  onClick={() => {
                    void template.refetch();
                    void revisions.refetch();
                  }}
                >
                  <RotateCwIcon aria-hidden />
                  Try again
                </Button>
              )}
            </AlertDescription>
          </Alert>
        </>
      ) : template.data && current && revisions.data ? (
        <>
          <PageHeading title={templateName(template.data, me.data?.operator ?? "")}>
            <div className="flex flex-wrap items-center gap-2">
              <Button asChild variant="outline">
                <Link to="/templates/$id/edit" params={{ id }}>
                  <PencilIcon aria-hidden />
                  Edit
                </Link>
              </Button>
              <Button asChild>
                <Link to="/tokens/new" search={{ template: id }}>
                  <PlusIcon aria-hidden />
                  New token
                </Link>
              </Button>
              <Button asChild variant="outline">
                <Link to="/vouchers/new" search={{ template: id }}>
                  <PlusIcon aria-hidden />
                  New voucher
                </Link>
              </Button>
              <SetApart>
                <DeleteButton template={template.data} name={templateName(template.data, me.data?.operator ?? "")} />
              </SetApart>
            </div>
          </PageHeading>
          <div className="flex flex-col gap-6">
            <Section
              title={`Revision ${current.revision}`}
              description={
                <p className="flex flex-wrap items-center gap-x-3 gap-y-1">
                  <ScopeBadge scope={template.data.scope} />
                  <span>
                    The current revision, saved by <RevisedBy revision={current} />.
                  </span>
                </p>
              }
            >
              <TermsSummary terms={current} />
            </Section>
            {list.length > 1 && <Compare revisions={list} />}
            <Section title="Revisions">
              <ul aria-label="Revisions" className="divide-y">
                {list.map((revision) => (
                  <RevisionItem
                    key={revision.revision}
                    id={id}
                    revision={revision}
                    isCurrent={revision.revision === current.revision}
                  />
                ))}
              </ul>
            </Section>
          </div>
        </>
      ) : (
        <>
          <PageHeading title="Template" />
          <div role="status" aria-busy="true" aria-label="Loading template" className="bg-card rounded-lg border p-6">
            <div className="bg-muted mb-3 h-6 w-64 max-w-full animate-pulse rounded" />
            <div className="bg-muted h-4 w-96 max-w-full animate-pulse rounded" />
          </div>
        </>
      )}
    </>
  );
}

function RevisionItem({ id, revision, isCurrent }: { id: string; revision: TemplateRevision; isCurrent: boolean }) {
  const [open, setOpen] = useState(false);
  const contentsId = useId();
  const number = revision.revision;
  return (
    <li className="py-3 first:pt-0 last:pb-0">
      <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-2">
        <div>
          <p className="flex flex-wrap items-center gap-2 font-medium">
            Revision {number}
            {isCurrent && <Badge variant="success">Current</Badge>}
          </p>
          <p className="text-muted-foreground text-sm">
            <RevisedBy revision={revision} />
          </p>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button
            variant="outline"
            size="sm"
            aria-expanded={open}
            aria-controls={contentsId}
            aria-label={`${open ? "Hide" : "Show"} what revision ${number} holds`}
            onClick={() => setOpen(!open)}
          >
            <SteadyLabel labels={["Show", "Hide"]} shown={open ? "Hide" : "Show"} />
          </Button>
          {!isCurrent && (
            <Button asChild variant="outline" size="sm">
              <Link
                to="/templates/$id/edit"
                params={{ id }}
                search={{ from: number }}
                aria-label={`Restore revision ${number}`}
              >
                <HistoryIcon aria-hidden />
                Restore
              </Link>
            </Button>
          )}
        </div>
      </div>
      <div id={contentsId} hidden={!open} className="bg-muted/50 mt-3 rounded-md border p-4">
        <TermsSummary terms={revision} />
      </div>
    </li>
  );
}

/** How two revisions differ, at first the current one and the one before it. */
function Compare({ revisions }: { revisions: TemplateRevision[] }) {
  const [chosen, setChosen] = useState<{ before?: number; after?: number }>({});
  const of = (number: number | undefined, otherwise: TemplateRevision) =>
    revisions.find((revision) => revision.revision === number) ?? otherwise;
  const before = of(chosen.before, revisions[1]);
  const after = of(chosen.after, revisions[0]);
  const choice = (label: string, value: TemplateRevision, side: "before" | "after") => (
    <Field label={label} className="w-44">
      {(control) => (
        <Select
          value={String(value.revision)}
          onValueChange={(number) => setChosen((old) => ({ ...old, [side]: Number(number) }))}
        >
          <SelectTrigger {...control}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {revisions.map((revision) => (
              <SelectItem key={revision.revision} value={String(revision.revision)}>
                Revision {revision.revision}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      )}
    </Field>
  );
  return (
    <Section title="Compare revisions">
      <div className="mb-5 flex flex-wrap gap-4">
        {choice("From", before, "before")}
        {choice("To", after, "after")}
      </div>
      <div aria-live="polite">
        <TermsDifference
          before={before}
          after={after}
          same={
            before.revision === after.revision
              ? "Choose two revisions to compare."
              : `Revisions ${before.revision} and ${after.revision} hold the same.`
          }
        />
      </div>
    </Section>
  );
}

function DeleteButton({ template, name }: { template: Template; name: string }) {
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  const here = useStillHere();
  const [asking, setAsking] = useState(false);

  async function gone(said: string) {
    toast.success(said);
    if (here.current) await navigate({ to: "/templates" });
    queryClient.removeQueries({ queryKey: templateQuery(template.id).queryKey });
    queryClient.removeQueries({ queryKey: templateRevisionsQuery(template.id).queryKey });
    await queryClient.invalidateQueries({ queryKey: ["templates"] });
  }

  const remove = useMutation({
    mutationFn: () => api.deleteTemplate(template.id),
    onSuccess: () => gone(`Deleted the template ${name}.`),
    onError: (error) => {
      if (error instanceof ApiError && error.status === 404) return gone(`The template ${name} was already deleted.`);
      toast.error(`The template was not deleted. ${describeError(error)}`, { duration: Infinity });
    },
  });

  return (
    <AlertDialog open={asking} onOpenChange={setAsking}>
      <AlertDialogTrigger asChild>
        <Button variant="outline" className="text-destructive" disabled={remove.isPending}>
          <SteadyLabel
            icon={<Trash2Icon aria-hidden />}
            labels={["Delete", "Deleting…"]}
            shown={remove.isPending ? "Deleting…" : "Delete"}
          />
        </Button>
      </AlertDialogTrigger>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>
            Delete <span className="font-mono">{name}</span>?
          </AlertDialogTitle>
        </AlertDialogHeader>
        <DeleteQuestion
          template={template}
          onConfirm={() => remove.mutate()}
          onGone={() => {
            setAsking(false);
            void gone(`The template ${name} was already deleted.`);
          }}
        />
      </AlertDialogContent>
    </AlertDialog>
  );
}

/** What deleting would take, read when the question is asked: someone may have saved a revision since the page was. It is not confirmed before that is there. */
function DeleteQuestion({
  template,
  onConfirm,
  onGone,
}: {
  template: Template;
  onConfirm: () => void;
  onGone: () => void;
}) {
  const revisions = useQuery({
    // Kept apart from the page's own, and for this question only, so that nothing read earlier answers it.
    queryKey: ["templates", "to-delete", template.id],
    queryFn: () => api.templateRevisions(template.id),
    gcTime: 0,
  });
  const missing = revisions.error instanceof ApiError && revisions.error.status === 404;
  // biome-ignore lint/correctness/useExhaustiveDependencies: once, when it turns out to be gone.
  useEffect(() => {
    if (missing) onGone();
  }, [missing]);
  const count = revisions.data?.length ?? 0;
  const latest = revisions.data?.[0];
  const known = latest !== undefined && !revisions.isFetching && !revisions.isError;
  return (
    <>
      <AlertDialogDescription aria-live="polite" className="min-h-15">
        {known ? (
          <>
            This deletes the template and {count === 1 ? "its only revision" : `its ${count} revisions`}
            {template.scope === "team" && " for every operator"}. The latest is revision {latest.revision}, saved by{" "}
            {latest["revised-by"]}. Deleting cannot be undone. Tokens and requests made from the template stay as they
            are.
          </>
        ) : revisions.isError && !revisions.isFetching ? (
          `Its revisions could not be read. ${describeError(revisions.error)}`
        ) : (
          "Reading its revisions…"
        )}
      </AlertDialogDescription>
      {revisions.isError && !revisions.isFetching && !missing && (
        <Button variant="outline" size="sm" className="justify-self-start" onClick={() => revisions.refetch()}>
          <RotateCwIcon aria-hidden />
          Try again
        </Button>
      )}
      <AlertDialogFooter>
        <AlertDialogCancel>Cancel</AlertDialogCancel>
        <AlertDialogAction disabled={!known} onClick={onConfirm}>
          Delete template
        </AlertDialogAction>
      </AlertDialogFooter>
    </>
  );
}
