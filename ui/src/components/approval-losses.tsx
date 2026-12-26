import { Fragment, type ReactNode } from "react";
import { VisibleText } from "@/components/visible-text";
import type { Terms } from "@/lib/api";
import type { revisionLosses } from "@/lib/revision-losses";
import type { Difference, ListChange } from "@/lib/template-form";
import { lookAlikes } from "@/lib/visible";

type Grant = Terms["grants"][number];
type Source = (verb: string) => ReactNode;

function quoted(text: string, marks?: ReturnType<typeof lookAlikes>) {
  return (
    <>
      &quot;
      <VisibleText text={text} exact={marks?.get(text)} />
      &quot;
    </>
  );
}

function grantText({ name, value }: Grant, marks?: ReturnType<typeof lookAlikes>) {
  return (
    <>
      &quot;
      <VisibleText text={name} />
      {value !== null && (
        <>
          =<VisibleText text={value} exact={marks?.get(value)} />
        </>
      )}
      &quot;{value === null && " with a blank value"}
    </>
  );
}

function listSentences<Item>(
  change: ListChange<Item>,
  describe: (item: Item) => ReactNode,
  source: Source,
  noun: string,
) {
  const order = (items: Item[]) =>
    items.map((item, index) => (
      // biome-ignore lint/suspicious/noArrayIndexKey: These inline terms can repeat and hold no state.
      <Fragment key={index}>
        {index > 0 && ", "}
        {describe(item)}
      </Fragment>
    ));
  const lines = [
    ...change.removed.map((item) => (
      <>
        Approving removes {describe(item)}, which {source("added")}.
      </>
    )),
    ...change.added.map((item) => (
      <>
        Approving brings back {describe(item)}, which {source("removed")}.
      </>
    )),
  ];
  if (change.previousOrder && change.reordered) {
    lines.push(
      <>
        Approving puts the affected {noun} in the order {order(change.reordered)}, replacing the order{" "}
        {order(change.previousOrder)} that {source("set")}.
      </>,
    );
  }
  return lines;
}

function grantSentences(change: ListChange<Grant>, source: Source) {
  const marks = lookAlikes(
    change.removed.flatMap(({ value }) => value ?? []),
    change.added.flatMap(({ value }) => value ?? []),
  );
  const describe = (grant: Grant) => (
    <>
      the {grant.delegable ? "delegable" : "non-delegable"} grant {grantText(grant, marks)}
    </>
  );
  const restored = [...change.added];
  const toggles: ReactNode[] = [];
  const removed = change.removed.filter((grant) => {
    const matching = restored.findIndex(
      (other) => other.name === grant.name && other.value === grant.value && other.delegable !== grant.delegable,
    );
    if (matching < 0) return true;
    const [draft] = restored.splice(matching, 1);
    toggles.push(
      <>
        Approving makes the grant {grantText(grant, marks)} {draft.delegable ? "delegable" : "non-delegable"}, reversing
        the flag that {source(grant.delegable ? "set to delegable" : "set to non-delegable")}.
      </>,
    );
    return false;
  });
  return [...toggles, ...listSentences({ ...change, added: restored, removed }, describe, source, "grants")];
}

function sentences(change: Difference, source: Source): ReactNode[] {
  if ("directives" in change) {
    const { directives } = change;
    const marks = lookAlikes(directives.removed, directives.added);
    return listSentences(directives, (item) => quoted(item, marks), source, "directives");
  }
  if ("grants" in change) return grantSentences(change.grants, source);
  const field = change.part === "Time to live" ? "lifetime" : change.part.toLowerCase();
  const marks = lookAlikes([change.before], [change.after]);
  return [
    <>
      Approving sets the {field} to {quoted(change.after, marks)}, replacing {quoted(change.before, marks)} that{" "}
      {source("set")}.
    </>,
  ];
}

/** Each line names what approval does and the revision whose change it reverses. */
export function ApprovalLosses({ changes }: { changes: ReturnType<typeof revisionLosses> }) {
  return (
    <ul className="list-disc space-y-2 pl-4 wrap-anywhere">
      {changes.flatMap(({ revision, terms }) => {
        const source: Source = (verb) => (
          <>
            <VisibleText text={revision["revised-by"]} /> {verb} in revision {revision.revision}
          </>
        );
        return (
          terms
            .flatMap((change) => sentences(change, source))
            // biome-ignore lint/suspicious/noArrayIndexKey: Identical losses may repeat and each sentence is static.
            .map((line, index) => <li key={`${revision.revision}-${index}`}>{line}</li>)
        );
      })}
    </ul>
  );
}
