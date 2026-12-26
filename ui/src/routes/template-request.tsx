import { queryOptions, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { CircleAlertIcon } from "lucide-react";
import { type ReactNode, type RefObject, useCallback, useEffect, useRef, useState } from "react";
import { ApprovalLosses } from "@/components/approval-losses";
import { Field } from "@/components/field";
import { LoadedNow } from "@/components/loaded-now";
import { PageHeading, Section } from "@/components/page";
import { RequestClient } from "@/components/request-client";
import { RequestDraftHeading } from "@/components/request-draft-heading";
import { decisionWord, RequestStatusBadge } from "@/components/request-status";
import { useTemplateDraft } from "@/components/save-as-template";
import { SetApart } from "@/components/set-apart";
import { RevisedBy, TermsDifference, TermsSummary } from "@/components/template-contents";
import { TemplateEditor } from "@/components/template-editor";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { VisibleText } from "@/components/visible-text";
import {
  ApiError,
  api,
  type RequestEntry,
  type Template,
  type TemplateRequestEntry,
  type TemplateRevision,
} from "@/lib/api";
import { requestQuery, useMe } from "@/lib/queries";
import type { RequestDraft } from "@/lib/request-draft";
import { revisionLosses } from "@/lib/revision-losses";
import { differences, formFromTerms, type TemplateForm, templateName, toTerms } from "@/lib/template-form";
import { subjectKindLabel } from "@/lib/terms";
import { formatDateTime } from "@/lib/time";

interface DetailProps {
  entry: TemplateRequestEntry;
  conflictMessage: string | null;
  decisionNotice: ReactNode;
  readNotice: ReactNode;
  draft: RequestDraft;
  approvalFailure: ReactNode;
  onFailure: (error: unknown, action: "approve", matches: (found: RequestEntry) => boolean) => Promise<void>;
  clearFailure: () => void;
  denyPending: boolean;
  denyButton: ReactNode;
}

type Source = Extract<TemplateRequestEntry["requested"], { revises: string }>;

async function historyBetween(template: Template, from: number) {
  if (template.revision === from) return [template];
  const revisions = await api.templateRevisions(template.id);
  return revisions
    .filter(({ revision }) => from <= revision && revision <= template.revision)
    .toSorted((a, b) => a.revision - b.revision);
}

const reviewQuery = (source: Source | null) =>
  queryOptions({
    queryKey: ["templates", "proposal", source?.revises, source?.replaces],
    queryFn: async () => {
      const templates = await api.templates();
      const original = source && templates.find(({ id }) => id === source.revises);
      if (!source || !original) return { templates, history: [] };
      try {
        return { templates, history: await historyBetween(original, source.replaces) };
      } catch (error) {
        if (!(error instanceof ApiError && error.status === 404)) throw error;
        // The source was deleted between the list and the history read.
        return { templates: templates.filter(({ id }) => id !== original.id), history: [] };
      }
    },
  });

function proposalTitle(proposal: TemplateRequestEntry["requested"]) {
  return "revises" in proposal
    ? `Revision proposal for ${proposal["source-name"]}`
    : `New template proposal for ${proposal.name}`;
}

export function TemplateRequestDetail(props: DetailProps) {
  const { entry, decisionNotice, draft } = props;
  const asTemplate = useTemplateDraft(
    "Back to the request",
    <p>Save your draft as a separate template.</p>,
    draft.saved,
  );
  const latest = useRef<TemplateForm | null>(null);
  function saveAsTemplate() {
    if (latest.current) asTemplate.start({ ...latest.current, name: "", scope: "personal" });
  }
  const title = proposalTitle(entry.requested);
  const source = "revises" in entry.requested ? entry.requested : null;
  const closed = Boolean(decisionNotice) || entry.status !== "pending";
  const decision =
    decisionNotice ?? (closed && <TemplateDecision entry={entry} conflictMessage={props.conflictMessage} />);
  if (closed && !draft.hasDraft && !asTemplate.editor)
    return (
      <>
        {decision}
        {asTemplate.hasWritten && (
          <Button variant="outline" className="mt-4" onClick={saveAsTemplate}>
            Save as template
          </Button>
        )}
      </>
    );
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
      {({ templates, history }) => (
        <ReviewProposal
          {...props}
          closed={closed}
          decision={decision}
          asTemplate={asTemplate}
          proposalDraft={latest}
          saveAsTemplate={saveAsTemplate}
          templates={templates}
          originalHistory={history}
        />
      )}
    </LoadedNow>
  );
}

function TemplateDecision({ entry, conflictMessage }: { entry: TemplateRequestEntry; conflictMessage: string | null }) {
  const approved = entry.approved;
  return (
    <>
      <PageHeading title={proposalTitle(entry.requested)}>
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

type ApprovalRefusal = { type: "changed"; latest: Template } | { type: "deleted"; seen: Template };

function ReviewProposal({
  entry,
  closed,
  decision,
  readNotice,
  draft,
  approvalFailure,
  onFailure,
  clearFailure,
  asTemplate,
  proposalDraft,
  saveAsTemplate,
  denyPending,
  denyButton,
  templates,
  originalHistory,
}: DetailProps & {
  closed: boolean;
  decision: ReactNode;
  asTemplate: ReturnType<typeof useTemplateDraft>;
  proposalDraft: RefObject<TemplateForm | null>;
  saveAsTemplate: () => void;
  templates: Template[];
  originalHistory: TemplateRevision[];
}) {
  const queryClient = useQueryClient();
  const operator = useMe().data?.operator ?? "";
  const proposal = entry.requested;
  const source = "revises" in proposal ? proposal : null;
  const [targets, setTargets] = useState(templates);
  const initialTargetId = source?.revises ?? "new";
  const [targetId, setTargetId] = useState(initialTargetId);
  const [histories, setHistories] = useState<Record<string, TemplateRevision[]>>(
    source ? { [source.revises]: originalHistory } : {},
  );
  const [refusal, setRefusal] = useState<ApprovalRefusal | null>(null);
  const [acceptedLoss, setAcceptedLoss] = useState<string | null>(null);
  const [loaded, setLoaded] = useState<{ revision: number; draft: TemplateForm } | null>(null);
  const [noticeFocus, setNoticeFocus] = useState(0);
  const destinationControl = useRef<HTMLButtonElement>(null);
  const reviewNotice = useRef<HTMLDivElement>(null);
  const selected = targets.find(({ id }) => id === targetId);
  const original = source && targets.find(({ id }) => id === source.revises);
  const basis = originalHistory[0];
  const creating = targetId === "new";
  const missing = !creating && !selected;
  const name = "name" in proposal ? proposal.name : proposal["source-name"];
  const scope = "scope" in proposal ? proposal.scope : "team";
  const [initial] = useState(() => formFromTerms(proposal, { name, scope }));
  const observeDraft = draft.observe;
  const onDraftChange = useCallback(
    (before: TemplateForm, after: TemplateForm) => observeDraft(before, after, initialTargetId, targetId),
    [observeDraft, initialTargetId, targetId],
  );
  const originalHasChanged = source && original && original.revision > source.replaces;
  const destinationName = selected ? templateName(selected, operator) : name;

  useEffect(() => {
    if (noticeFocus === 0) return;
    reviewNotice.current?.focus({ preventScroll: true });
    reviewNotice.current?.scrollIntoView({ block: "end" });
  }, [noticeFocus]);

  function losses(form: TemplateForm) {
    return selected ? revisionLosses(histories[selected.id] ?? [], toTerms(form)) : [];
  }

  function lossKey(changes: ReturnType<typeof revisionLosses>) {
    return JSON.stringify([
      selected?.id,
      selected?.revision,
      changes.map(({ revision, terms }) => [revision.revision, terms]),
    ]);
  }

  async function save(form: TemplateForm): Promise<Template> {
    clearFailure();
    const destination = selected
      ? { id: selected.id, replaces: selected.revision }
      : { name: form.name, scope: form.scope };
    const result = await api.approveTemplateRequest(entry.id, { ...toTerms(form), ...destination });
    draft.decided();
    queryClient.setQueryData(requestQuery(entry.id).queryKey, result.request);
    void queryClient.invalidateQueries({ queryKey: ["requests"] });
    void queryClient.invalidateQueries({ queryKey: ["templates"] });
    return result.template;
  }

  function refreshTargets(current: Template[], refreshed?: Template) {
    // Refresh membership. Keep each known revision fixed until the operator explicitly reviews a change.
    setTargets((known) =>
      current.map((item) => (item.id === refreshed?.id ? refreshed : (known.find(({ id }) => id === item.id) ?? item))),
    );
  }

  async function refused(error: unknown, sent: TemplateForm) {
    const selectedTemplate = selected;
    const matches = (found: RequestEntry) => {
      if (found.kind !== "template" || found.status !== "approved" || !found.approved) return false;
      const approved = found.approved;
      return (
        (selectedTemplate
          ? approved.id === selectedTemplate.id && approved.revision === selectedTemplate.revision + 1
          : approved.name === sent.name && approved.scope === sent.scope && approved.revision === 1) &&
        differences(approved, toTerms(sent)).length === 0
      );
    };
    if (!(error instanceof ApiError) || error.code === "request-already-decided") {
      await onFailure(error, "approve", matches);
      return "reported" as const;
    }
    if (creating && error.code === "template-name-in-use") {
      refreshTargets(await api.templates());
      return false;
    }
    if (error.code === "invalid-request" && error.field) return false;
    if (!selectedTemplate || (error.status !== 404 && error.code !== "template-changed")) {
      await onFailure(error, "approve", matches);
      return "reported" as const;
    }
    const current = await api.templates();
    const latest = current.find(({ id }) => id === selected.id);
    if (latest && latest.revision <= selected.revision) return false;
    if (latest) {
      try {
        const history = await historyBetween(latest, histories[selected.id]?.[0]?.revision ?? selected.revision);
        setHistories((known) => ({ ...known, [latest.id]: history }));
        refreshTargets(current, latest);
        setRefusal({ type: "changed", latest });
        setAcceptedLoss(null);
        setNoticeFocus((previous) => previous + 1);
        return true;
      } catch (error) {
        if (!(error instanceof ApiError && error.status === 404)) throw error;
      }
    }
    refreshTargets(current.filter(({ id }) => id !== selected.id));
    setRefusal({ type: "deleted", seen: selected });
    setNoticeFocus((previous) => previous + 1);
    return true;
  }

  function blocked(form: TemplateForm) {
    if (missing) return "Choose where to save this proposal.";
    const changes = losses(form);
    if (changes.length && acceptedLoss !== lossKey(changes)) return "Review what approval would undo.";
    if (selected && differences(selected, toTerms(form)).length === 0) {
      return `Revision ${selected.revision} already holds these terms. Edit the terms or choose another destination.`;
    }
    return null;
  }

  if (asTemplate.editor) return asTemplate.editor;

  return (
    <>
      {closed ? (
        <>
          {decision}
          <RequestDraftHeading />
        </>
      ) : (
        <PageHeading title={proposalTitle(proposal)}>
          <RequestStatusBadge status="pending" />
        </PageHeading>
      )}
      {readNotice}
      <TemplateEditor
        initialForm={initial}
        written={proposalDraft.current ?? undefined}
        keep={proposalDraft}
        intro={closed ? null : <Proposer entry={entry} />}
        isNew={creating}
        revisionScope={selected?.scope ?? null}
        locked={denyPending || Boolean(readNotice)}
        save={save}
        onRequestError={refused}
        onDraftChange={onDraftChange}
        showUnsavedChanges={false}
        saveLabel={closed ? undefined : creating ? "Approve and create" : "Approve revision"}
        blocked={closed ? undefined : blocked}
        secondaryAction={
          closed ? (
            <Button type="button" variant="outline" onClick={saveAsTemplate}>
              Save as template
            </Button>
          ) : (
            <SetApart>{denyButton}</SetApart>
          )
        }
        onFormChange={(form) => {
          if (acceptedLoss && acceptedLoss !== lossKey(losses(form))) setAcceptedLoss(null);
        }}
        failure={approvalFailure}
        notice={(form, replace) => {
          if (refusal?.type === "deleted") {
            return (
              <Alert ref={reviewNotice} tabIndex={-1} variant="warning" className="scroll-mb-36">
                <CircleAlertIcon aria-hidden />
                <AlertTitle>Approval was not saved</AlertTitle>
                <AlertDescription>
                  <p>
                    {templateName(refusal.seen, operator)} was deleted. Choose another destination to keep these terms.
                  </p>
                  <Button type="button" variant="outline" onClick={() => destinationControl.current?.focus()}>
                    Choose destination
                  </Button>
                </AlertDescription>
              </Alert>
            );
          }
          const changes = losses(form);
          const losing = changes.length > 0;
          if (!refusal && !losing && !loaded) return null;
          const kept = losing && acceptedLoss === lossKey(changes);
          return (
            <Alert
              ref={reviewNotice}
              tabIndex={-1}
              variant={losing || refusal ? "warning" : "info"}
              className="scroll-mb-36"
            >
              <CircleAlertIcon aria-hidden />
              <AlertTitle>
                {refusal
                  ? "Approval was not saved"
                  : losing
                    ? "Approval would undo saved changes"
                    : `Revision ${loaded?.revision} loaded`}
              </AlertTitle>
              <AlertDescription className="min-w-0 gap-3">
                {losing && selected ? (
                  <>
                    <p>
                      Approving would make the following changes to revision {selected.revision} of{" "}
                      <VisibleText text={destinationName} />.
                    </p>
                    <section
                      aria-label="Changes approval would undo"
                      // biome-ignore lint/a11y/noNoninteractiveTabindex: Keyboard users can scroll long comparisons.
                      tabIndex={0}
                      className="text-foreground bg-card grid max-h-[36vh] w-full min-w-0 gap-4 overflow-auto rounded-md border p-3 [scrollbar-gutter:stable] [scrollbar-width:thin]"
                    >
                      <ApprovalLosses changes={changes} />
                    </section>
                    {kept ? (
                      <p>You chose to keep these terms. Approval will make the changes listed above.</p>
                    ) : (
                      <Button
                        type="button"
                        variant="outline"
                        className="h-auto whitespace-normal text-left"
                        onClick={() => {
                          setAcceptedLoss(lossKey(changes));
                          setNoticeFocus((previous) => previous + 1);
                        }}
                      >
                        Keep these terms and accept the losses
                      </Button>
                    )}
                    <div className="grid gap-1">
                      <Button
                        type="button"
                        variant="outline"
                        className="justify-self-start"
                        onClick={() => {
                          setAcceptedLoss(null);
                          setLoaded({ revision: selected.revision, draft: form });
                          replace(formFromTerms(selected, form));
                          setNoticeFocus((previous) => previous + 1);
                        }}
                      >
                        Load revision {selected.revision} into the editor
                      </Button>
                      <p>This replaces the terms in the editor. You can undo it.</p>
                    </div>
                  </>
                ) : (
                  refusal &&
                  loaded?.revision !== refusal.latest.revision && (
                    <p>Revision {refusal.latest.revision} was saved during your review. Your terms keep its changes.</p>
                  )
                )}
                {loaded && (
                  <>
                    <p>
                      Revision {loaded.revision} replaced the terms in the editor. Apply the changes you want from the
                      agent’s proposal above, then approve.
                    </p>
                    <Button
                      type="button"
                      variant="outline"
                      onClick={() => {
                        setLoaded(null);
                        replace(loaded.draft);
                        setNoticeFocus((previous) => previous + 1);
                      }}
                    >
                      Undo loading revision {loaded.revision}
                    </Button>
                  </>
                )}
              </AlertDescription>
            </Alert>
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
                      setAcceptedLoss(null);
                      setLoaded(null);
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
            {source && basis && (originalHasChanged || loaded) && (
              <>
                {originalHasChanged && (
                  <Alert variant="info">
                    <CircleAlertIcon aria-hidden />
                    <AlertTitle>The agent did not see revision {original.revision}</AlertTitle>
                    <AlertDescription>
                      <p>They worked from revision {source.replaces}.</p>
                    </AlertDescription>
                  </Alert>
                )}
                <Section title={`What the agent proposed for ${name}`}>
                  <TermsDifference
                    before={basis}
                    after={proposal}
                    same="The proposal matches the revision the agent read."
                  />
                </Section>
                {originalHasChanged && (
                  <Section title={`Changes saved to ${name} since revision ${source.replaces}`}>
                    <p className="mb-3">
                      Revision {original.revision} was saved by <RevisedBy revision={original} />.
                    </p>
                    <TermsDifference before={basis} after={original} same="These revisions hold the same terms." />
                  </Section>
                )}
              </>
            )}
            {loaded && !basis && (
              <Section title={`What the agent proposed for ${name}`}>
                <TermsSummary terms={proposal} />
              </Section>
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
