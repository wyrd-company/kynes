import { useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { CircleAlertIcon } from "lucide-react";
import { type ReactNode, useId, useState } from "react";
import { LoadedNow } from "@/components/loaded-now";
import { PageHeading, Section } from "@/components/page";
import { RequestClient } from "@/components/request-client";
import { decisionWord, RequestStatusBadge } from "@/components/request-status";
import { RevisedBy, TermsDifference, TermsSummary } from "@/components/template-contents";
import { TemplateEditor } from "@/components/template-editor";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { VisibleText } from "@/components/visible-text";
import { type ApiError, api, type Template, type TemplateRequestEntry } from "@/lib/api";
import { requestQuery, templatesQuery, useMe } from "@/lib/queries";
import { formFromTerms, type TemplateForm, templateName, toTerms } from "@/lib/template-form";
import { subjectKindLabel } from "@/lib/terms";
import { formatDateTime } from "@/lib/time";

interface DetailProps {
  entry: TemplateRequestEntry;
  conflictMessage: string | null;
  onDecided: (error: ApiError) => Promise<void>;
  denyPending: boolean;
  denyButton: ReactNode;
}

export function TemplateRequestDetail(props: DetailProps) {
  const { entry, conflictMessage } = props;
  if (entry.status === "pending") {
    return (
      <LoadedNow
        query={templatesQuery}
        title="Review template proposal"
        missing={{
          title: "Templates could not be loaded",
          text: "Reload the templates before approving the proposal.",
          action: <Link to="/requests">Back to requests</Link>,
        }}
      >
        {(templates) => <ReviewProposal {...props} templates={templates} />}
      </LoadedNow>
    );
  }

  const approved = entry.approved;
  return (
    <>
      <PageHeading title="Template proposal">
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
          {approved && (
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

function ReviewProposal({
  entry,
  onDecided,
  denyPending,
  denyButton,
  templates,
}: DetailProps & { templates: Template[] }) {
  const queryClient = useQueryClient();
  const operator = useMe().data?.operator ?? "";
  const proposal = entry.requested;
  const source = "revises" in proposal ? proposal : null;
  const [targets, setTargets] = useState(templates);
  // Keep the revision the operator saw. A background refresh cannot change what the save acts on.
  const [targetId, setTargetId] = useState(source?.revises ?? "");
  const [refreshMessage, setRefreshMessage] = useState<string | null>(null);
  const selected = targets.find(({ id }) => id === targetId);
  const original = source && targets.find(({ id }) => id === source.revises);
  const creating = targetId === "";
  const missing = !creating && !selected;
  const destinationId = useId();

  const name = "name" in proposal ? proposal.name : proposal["source-name"];
  const scope = "scope" in proposal ? proposal.scope : "team";
  const initial = formFromTerms(proposal, { name, scope });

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

  async function refused(error: ApiError) {
    if (error.code === "request-already-decided") {
      await onDecided(error);
      return true;
    }
    if (creating || (error.status !== 404 && error.code !== "template-changed")) return false;
    const current = await api.templates();
    const latest = current.find(({ id }) => id === targetId);
    setTargets(current);
    setRefreshMessage(
      latest
        ? `Revision ${latest.revision} was saved while you were reviewing. Check the updated comparison before approving.`
        : "The selected template was deleted. Choose where to save the proposal.",
    );
    return true;
  }

  return (
    <>
      <PageHeading title="Review template proposal">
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
        blocked={() => (missing ? "Choose where to save this proposal." : null)}
        secondaryAction={denyButton}
        destination={(form) => (
          <>
            <p className="font-semibold">The agent supplied all the proposed terms.</p>
            <Section title="Save proposal as">
              {source && (
                <p className="wrap-anywhere">
                  The agent proposed a revision of <code>{name}</code>, based on revision {source.replaces}.
                  {original &&
                    original.revision !== source.replaces &&
                    ` Revision ${original.revision} is now current.`}
                  {!original && " That template has been deleted."}
                </p>
              )}
              <div className="grid max-w-md gap-2">
                <label htmlFor={destinationId}>Destination</label>
                <select
                  id={destinationId}
                  value={targetId}
                  className="bg-card border-input min-h-10 min-w-0 rounded-md border px-3 text-base"
                  onChange={(event) => {
                    setRefreshMessage(null);
                    setTargetId(event.target.value);
                  }}
                >
                  <option value="">New template</option>
                  {missing && (
                    <option value={targetId} disabled>
                      Deleted template
                    </option>
                  )}
                  {targets.map((template) => (
                    <option key={template.id} value={template.id}>
                      {templateName(template, operator)} · revision {template.revision}
                    </option>
                  ))}
                </select>
              </div>
              {refreshMessage && (
                <Alert variant="warning">
                  <CircleAlertIcon aria-hidden />
                  <AlertTitle>Approval was not saved</AlertTitle>
                  <AlertDescription>
                    <p>{refreshMessage}</p>
                  </AlertDescription>
                </Alert>
              )}
              {!creating && selected?.scope === "personal" && (
                <p>The agent will learn only that its proposal was approved.</p>
              )}
            </Section>
            {selected && (
              <Section
                title={`Changes to revision ${selected.revision}`}
                description={
                  <p>
                    Current revision saved by <RevisedBy revision={selected} />.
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
