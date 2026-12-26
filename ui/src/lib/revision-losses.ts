import type { TemplateRevision, Terms } from "@/lib/api";
import { type Difference, type ListChange, lifetimeText, limitsText } from "@/lib/template-form";

const values: Record<string, (terms: Terms) => string> = {
  Label: ({ label }) => label,
  "Operator choice": ({ "operator-choice": choice }) =>
    choice ? (choice.delegable ? "Included, delegable" : "Included, not delegable") : "Not included",
  "Time to live": lifetimeText,
  "Voucher validity": ({ limits }) => limitsText({ limits: limits ? { ...limits, "max-tokens": null } : null }),
  "Voucher token limit": ({ limits }) =>
    limitsText({ limits: limits ? { ...limits, "valid-for-seconds": null } : null }),
};

/** A term can occur more than once. Its occurrence number lets us track each copy through history. */
function occurrences<Item>(items: Item[], identify: (item: Item) => string) {
  const counted = new Map<string, number>();
  return new Map(
    items.map((item, position) => {
      const key = identify(item);
      const number = (counted.get(key) ?? 0) + 1;
      counted.set(key, number);
      return [JSON.stringify([key, number]), { item, position }];
    }),
  );
}

/** Who introduced a value or ordering that still holds in the latest revision. */
function lastChange<Value>(history: Value[], held: (entry: Value) => boolean): number {
  let index = history.length - 1;
  while (index > 0 && held(history[index - 1])) index--;
  return index;
}

function listLosses<Item>(
  revisions: TemplateRevision[],
  draft: Terms,
  list: (terms: Terms) => Item[],
  identify: (item: Item) => string,
  found: (index: number, change: ListChange<Item>) => void,
) {
  const history = revisions.map((revision) => occurrences(list(revision), identify));
  const latest = history[history.length - 1];
  const approval = occurrences(list(draft), identify);
  const changes = new Map<number, ListChange<Item>>();
  function at(index: number) {
    const current = changes.get(index) ?? { removed: [], added: [], reordered: null };
    changes.set(index, current);
    return current;
  }
  for (const [key, { item }] of latest) {
    if (approval.has(key)) continue;
    const introduced = lastChange(history, (version) => version.has(key));
    if (introduced > 0) at(introduced).removed.push(item);
  }
  for (const [key, { item }] of approval) {
    if (latest.has(key)) continue;
    const removed = lastChange(history, (version) => !version.has(key));
    if (removed > 0) at(removed).added.push(item);
  }

  // A move is lost only when approval reverses the same pair that a newer revision moved.
  const shared = [...latest.keys()].filter((key) => approval.has(key));
  const moved = new Map<number, Set<string>>();
  for (const [index, left] of shared.entries()) {
    for (const right of shared.slice(index + 1)) {
      const inLatestOrder = (version: typeof latest) => {
        const a = version.get(left);
        const b = version.get(right);
        return a !== undefined && b !== undefined && a.position < b.position;
      };
      if (inLatestOrder(approval)) continue;
      const author = lastChange(history, inLatestOrder);
      if (author === 0) continue;
      const keys = moved.get(author) ?? new Set<string>();
      keys.add(left);
      keys.add(right);
      moved.set(author, keys);
    }
  }
  for (const [index, keys] of moved) {
    const change = at(index);
    change.previousOrder = [...latest].filter(([key]) => keys.has(key)).map(([, { item }]) => item);
    change.reordered = [...approval].filter(([key]) => keys.has(key)).map(([, { item }]) => item);
  }
  for (const [index, change] of changes) found(index, change);
}

/** The intervening changes that approval would undo, grouped by the revision that introduced them. */
export function revisionLosses(revisions: TemplateRevision[], draft: Terms) {
  if (revisions.length < 2) return [];
  const changes = revisions.map((revision) => ({ revision, terms: [] as Difference[] }));
  listLosses(
    revisions,
    draft,
    ({ directives }) => directives,
    (directive) => directive,
    (index, directives) => changes[index].terms.push({ part: "Directives", directives }),
  );
  listLosses(
    revisions,
    draft,
    ({ grants }) => grants,
    ({ name, value, delegable }) => JSON.stringify([name, value, delegable]),
    (index, grants) => changes[index].terms.push({ part: "Grants", grants }),
  );
  for (const [part, display] of Object.entries(values)) {
    const history = revisions.map(display);
    const latest = history[history.length - 1];
    const proposed = display(draft);
    if (proposed === latest) continue;
    const introduced = lastChange(history, (value) => value === latest);
    if (introduced > 0) changes[introduced].terms.push({ part, before: latest, after: proposed });
  }
  return changes.filter(({ terms }) => terms.length > 0).reverse();
}
