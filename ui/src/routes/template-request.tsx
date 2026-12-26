import { queryOptions, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { CircleAlertIcon } from "lucide-react";
import { type ReactNode, useRef, useState } from "react";
import { Asking } from "@/components/asking";
import { Field } from "@/components/field";
import { LoadedNow } from "@/components/loaded-now";
import { PageHeading, Section } from "@/components/page";
import { RequestClient } from "@/components/request-client";
import { decisionWord, RequestStatusBadge } from "@/components/request-status";
import { SetApart } from "@/components/set-apart";
import { RevisedBy, TermsDifference, TermsSummary } from "@/components/template-contents";
import { TemplateEditor } from "@/components/template-editor";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { VisibleText } from "@/components/visible-text";
import { ApiError, api, type Template, type TemplateRequestEntry, type TemplateRevision } from "@/lib/api";
import { requestQuery, useMe } from "@/lib/queries";
import { differences, formFromTerms, type TemplateForm, templateName, toTerms } from "@/lib/template-form";
import { subjectKindLabel } from "@/lib/terms";
import { formatDateTime } from "@/lib/time";

interface DetailProps {
  entry: TemplateRequestEntry;
  conflictMessage: string | null;
  onDecided: (error: ApiError) => Promise<boolean>;
  denyPending: boolean;
  denyButton: ReactNode;
}

type Source = Extract<TemplateRequestEntry["requested"], { revises: string }>;

const reviewQuery = (source: Source | null) =>
  queryOptions({
    queryKey: ["templates", "proposal", source?.revises, source?.replaces],
    queryFn: async () => {
      const templates = await api.templates();
      const original = source && templates.find(({ id }) => id === source.revises);
      let basis: TemplateRevision | undefined = original || undefined;
      if (source && original && original.revision !== source.replaces) {
        try {
          const revisions = await api.templateRevisions(original.id);
          basis = revisions.find(({ revision }) => revision === source.replaces);
        } catch (error) {
          if (!(error instanceof ApiError && error.status === 404)) throw error;
          // The source was deleted between the list and the history read.
          return { templates: templates.filter(({ id }) => id !== original.id), basis: undefined };
        }
      }
      return { templates, basis };
    },
  });

function proposalTitle(proposal: TemplateRequestEntry["requested"]) {
  return "revises" in proposal
    ? `Revision proposal for ${proposal["source-name"]}`
    : `New template proposal for ${proposal.name}`;
}

export function TemplateRequestDetail(props: DetailProps) {
  const { entry, conflictMessage } = props;
  const title = proposalTitle(entry.requested);
  const source = "revises" in entry.requested ? entry.requested : null;
  if (entry.status === "pending") {
    return (
      <LoadedNow
        query={reviewQuery(source)}
        title={title}
        missing={{
          title: "Templates could not be loaded",
          text: "Reload the templates before approving the proposal.",
          action: <Link to="/requests">Back to requests</Link>,
        }}
      >
        {({ templates, basis }) => <ReviewProposal {...props} templates={templates} basis={basis} />}
      </LoadedNow>
    );
  }

  const approved = entry.approved;
  return (
    <>
      <PageHeading title={title}>
        <RequestStatusBadge status={entry.status} />
      </PageHeading>
      <div className="flex flex-col gap-6">
        {conflictMessage && (
          <Alert variant="warning">
            <CircleAlertIcon aria-hidden />
            <AlertTitle>This request was already decided</AlertTitle>
            <AlertDescription>
              <p>{conflictMessage}</p>
            </AlertDescription>
          </Alert>
        )}
        <Section title="Decision">
          <p>
            {decisionWord(entry.status)} by {entry["decided-by"]}
            {entry["decided-at"] && ` on ${formatDateTime(entry["decided-at"])}`}.
          </p>
          {approved ? (
            <>
              <p className="wrap-anywhere">
                Saved revision {approved.revision} of{" "}
                <Link className="underline" to="/templates/$id" params={{ id: approved.id }}>
                  {templateName(approved, entry["decided-by"] ?? "")}
                </Link>
                .
              </p>
              <p>
                {approved.scope === "personal"
                  ? "The agent can see that it was approved."
                  : "The agent can collect this approved revision."}
              </p>
            </>
          ) : (
            <p>Nothing was saved.</p>
          )}
        </Section>
        <Section title={approved ? "Approved terms" : "Proposed terms"}>
          <TermsSummary terms={approved ?? entry.requested} />
        </Section>
        <Section title="Who asked">
          <Proposer entry={entry} />
        </Section>
      </div>
    </>
  );
}

function Proposer({ entry }: { entry: TemplateRequestEntry }) {
  const who = entry.requested["requested-by"];
  return (
    <>
      <p>
        <RequestClient client={entry.client} />
      </p>
      <p className="mt-1 wrap-anywhere">
        As stated by the agent, {subjectKindLabel(who.kind)} <VisibleText text={who.id} className="font-mono" />.
        Submitted {formatDateTime(entry["created-at"])}.
      </p>
    </>
  );
}

/** The target is kept at the revision the operator has seen until they accept the comparison. */
type ApprovalRefusal = { type: "changed"; seen: Template; latest: Template } | { type: "deleted"; seen: Template };

function ReviewProposal({
  entry,
  onDecided,
  denyPending,
  denyButton,
  templates,
  basis,
}: DetailProps & { templates: Template[]; basis?: TemplateRevision }) {
  const queryClient = useQueryClient();
  const operator = useMe().data?.operator ?? "";
  const proposal = entry.requested;
  const source = "revises" in proposal ? proposal : null;
  const [targets, setTargets] = useState(templates);
  const [targetId, setTargetId] = useState(source?.revises ?? "new");
  const [refusal, setRefusal] = useState<ApprovalRefusal | null>(null);
  const destinationControl = useRef<HTMLButtonElement>(null);
  const revisionChanges = useRef<HTMLDivElement>(null);
  const selected = targets.find(({ id }) => id === targetId);
  const original = source && targets.find(({ id }) => id === source.revises);
  const creating = targetId === "new";
  const missing = !creating && !selected;
  const name = "name" in proposal ? proposal.name : proposal["source-name"];
  const scope = "scope" in proposal ? proposal.scope : "team";
  const initial = formFromTerms(proposal, { name, scope });
  const originalHasChanged = source && original && original.revision > source.replaces;
  const destinationName = selected ? templateName(selected, operator) : name;

  async function save(form: TemplateForm): Promise<Template> {
    const destination = selected
      ? { id: selected.id, replaces: selected.revision }
      : { name: form.name, scope: form.scope };
    const result = await api.approveTemplateRequest(entry.id, { ...toTerms(form), ...destination });
    queryClient.setQueryData(requestQuery(entry.id).queryKey, result.request);
    void queryClient.invalidateQueries({ queryKey: ["requests"] });
    void queryClient.invalidateQueries({ queryKey: ["templates"] });
    return result.template;
  }

  function refreshTargets(current: Template[]) {
    // Refresh membership. Keep each known revision fixed until the operator explicitly reviews a change.
    setTargets((known) => current.map((item) => known.find(({ id }) => id === item.id) ?? item));
  }

  async function refused(error: ApiError) {
    if (error.code === "request-already-decided") {
      return (await onDecided(error)) ? ("reported" as const) : false;
    }
    if (creating && error.code === "template-name-in-use") {
      refreshTargets(await api.templates());
      return false;
    }
    if (!selected || (error.status !== 404 && error.code !== "template-changed")) return false;
    const current = await api.templates();
    const latest = current.find(({ id }) => id === selected.id);
    refreshTargets(current);
    setRefusal(latest ? { type: "changed", seen: selected, latest } : { type: "deleted", seen: selected });
    return true;
  }

  function acceptRevision(latest: Template) {
    setTargets((known) => known.map((target) => (target.id === latest.id ? latest : target)));
    setRefusal(null);
  }

  function blocked(form: TemplateForm) {
    if (missing) return "Choose where to save this proposal.";
    if (refusal?.type === "changed") return "Review the new revision before approving.";
    if (selected && differences(selected, toTerms(form)).length === 0) {
      return `Revision ${selected.revision} already holds these terms. Edit the proposal or choose another destination.`;
    }
    return null;
  }

  return (
    <>
      <PageHeading title={proposalTitle(proposal)}>
        <RequestStatusBadge status="pending" />
      </PageHeading>
      <TemplateEditor
        initialForm={initial}
        intro={<Proposer entry={entry} />}
        isNew={creating}
        revisionScope={selected?.scope ?? null}
        locked={denyPending}
        save={save}
        onRefused={refused}
        saveLabel={creating ? "Approve and create" : "Approve revision"}
        blocked={blocked}
        secondaryAction={<SetApart>{denyButton}</SetApart>}
        notice={() => {
          if (!refusal) return null;
          if (refusal.type === "deleted") {
            return (
              <Asking about={refusal.seen.id}>
                <AlertTitle>Approval was not saved</AlertTitle>
                <AlertDescription>
                  <p>
                    {templateName(refusal.seen, operator)} was deleted. Choose another destination to keep these terms.
                  </p>
                  <Button type="button" variant="outline" onClick={() => destinationControl.current?.focus()}>
                    Choose destination
                  </Button>
                </AlertDescription>
              </Asking>
            );
          }
          const { seen, latest } = refusal;
          return (
            <>
              <div ref={revisionChanges} tabIndex={-1} className="rounded-lg focus-visible:outline-2">
                <Section title={`Changed since revision ${seen.revision}`}>
                  <p className="mb-3">
                    Revision {latest.revision} was saved by <RevisedBy revision={latest} />.
                  </p>
                  <TermsDifference before={seen} after={latest} same="The saved revisions hold the same terms." />
                  <Button type="button" variant="outline" className="mt-3" onClick={() => acceptRevision(latest)}>
                    Use revision {latest.revision}
                  </Button>
                </Section>
              </div>
              <Asking about={latest.revision}>
                <AlertTitle>Approval was not saved</AlertTitle>
                <AlertDescription>
                  <p>
                    Revision {latest.revision} of {templateName(latest, operator)} was saved during your review.
                  </p>
                  <Button type="button" variant="outline" onClick={() => revisionChanges.current?.focus()}>
                    Review revision {latest.revision}
                  </Button>
                </AlertDescription>
              </Asking>
            </>
          );
        }}
        destination={(form) => (
          <>
            <p className="font-semibold">The agent supplied all the proposed terms.</p>
            <Section title="Save proposal as">
              {source && (
                <p className="mb-4 wrap-anywhere">
                  The agent worked from revision {source.replaces} of <code>{name}</code>.
                  {!original && " That template has been deleted."}
                </p>
              )}
              <Field
                label="Destination"
                className="max-w-md"
                hint={
                  selected?.scope === "personal"
                    ? "The agent will learn only that its proposal was approved."
                    : undefined
                }
              >
                {(control) => (
                  <Select
                    value={targetId}
                    onValueChange={(id) => {
                      setRefusal(null);
                      setTargetId(id);
                    }}
                  >
                    <SelectTrigger {...control} ref={destinationControl}>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="new">New template</SelectItem>
                      {missing && (
                        <SelectItem value={targetId} disabled>
                          Deleted template
                        </SelectItem>
                      )}
                      {targets.map((template) => (
                        <SelectItem key={template.id} value={template.id}>
                          {templateName(template, operator)} · revision {template.revision}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                )}
              </Field>
            </Section>
            {originalHasChanged && basis && (
              <>
                <Alert variant="warning">
                  <CircleAlertIcon aria-hidden />
                  <AlertTitle>The agent did not see revision {original.revision}</AlertTitle>
                  <AlertDescription>
                    <p>
                      They worked from revision {source.replaces}. Approving these terms in {name} can undo changes
                      saved since then.
                    </p>
                  </AlertDescription>
                </Alert>
                <Section title={`What the agent proposed for ${name}`}>
                  <TermsDifference
                    before={basis}
                    after={proposal}
                    same="The proposal matches the revision the agent read."
                  />
                </Section>
                <Section title={`Changes saved to ${name} since revision ${source.replaces}`}>
                  <p className="mb-3">
                    Revision {original.revision} was saved by <RevisedBy revision={original} />.
                  </p>
                  <TermsDifference before={basis} after={original} same="These revisions hold the same terms." />
                </Section>
              </>
            )}
            {selected && (
              <Section
                title={`Changes to ${destinationName}, revision ${selected.revision}`}
                description={
                  <p>
                    This comparison shows what approval would save, including your edits. Revision {selected.revision}
                    {" was saved by "}
                    <RevisedBy revision={selected} />.
                  </p>
                }
              >
                <TermsDifference before={selected} after={toTerms(form)} same="The terms match this revision." />
              </Section>
            )}
          </>
        )}
      />
    </>
  );
}
