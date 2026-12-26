import { UserIcon, UsersIcon } from "lucide-react";
import type { ReactNode } from "react";
import { SummaryRow } from "@/components/summary-row";
import { DirectiveList, GrantList } from "@/components/token-contents";
import { Badge } from "@/components/ui/badge";
import { VisibleText } from "@/components/visible-text";
import type { Template, TemplateRevision, Terms } from "@/lib/api";
import { type Difference, differences, type ListChange, lifetimeText, limitsText } from "@/lib/template-form";
import { formatDateTime } from "@/lib/time";
import { lookAlikes } from "@/lib/visible";

/** What stands for the operator's handle in a template, whose operator choice is for whoever signs. */
export const WHOEVER_SIGNS = "whoever signs";

export function ScopeBadge({ scope }: Pick<Template, "scope">) {
  return (
    <Badge variant={scope === "team" ? "info" : "secondary"}>
      {scope === "team" ? <UsersIcon aria-hidden /> : <UserIcon aria-hidden />}
      {scope === "team" ? "Team" : "Personal"}
    </Badge>
  );
}

/** Who a template of this scope reaches. */
export const SCOPE_MEANS = {
  personal: "Only you can see it.",
  team: "Every operator can read, change and delete it, and every configured client can read it.",
} as const;

/** Who saved a revision, and when. */
export function RevisedBy({ revision }: { revision: TemplateRevision }) {
  return (
    <>
      {revision["revised-by"]} on {formatDateTime(revision["revised-at"])}
    </>
  );
}

/** What a template holds. */
export function TermsSummary({ terms }: { terms: Terms }) {
  return (
    <dl className="grid gap-x-6 gap-y-2 sm:grid-cols-[8rem_1fr]">
      <SummaryRow term="Label">
        <VisibleText text={terms.label} />
      </SummaryRow>
      <SummaryRow term="Grants">
        <GrantList operator={WHOEVER_SIGNS} choice={terms["operator-choice"]} grants={terms.grants} />
      </SummaryRow>
      {terms.directives.length > 0 && (
        <SummaryRow term="Directives">
          <DirectiveList directives={terms.directives} />
        </SummaryRow>
      )}
      <SummaryRow term="Time to live">{lifetimeText(terms)}</SummaryRow>
      <SummaryRow term="Voucher limits">{limitsText(terms)}</SummaryRow>
    </dl>
  );
}

/** What changes from one content to another, or `same` when nothing does. */
export function TermsDifference({ before, after, same }: { before: Terms; after: Terms; same: string }) {
  const found = differences(before, after);
  if (found.length === 0) return <p>{same}</p>;
  return <TermsChanges changes={found} />;
}

/** A comparison whose changes have already been selected. */
export function TermsChanges({ changes }: { changes: Difference[] }) {
  return (
    <dl className="grid gap-x-6 gap-y-4 sm:grid-cols-[8rem_1fr]">
      {changes.map((difference) => (
        <SummaryRow key={difference.part} term={difference.part}>
          <Changed difference={difference} />
        </SummaryRow>
      ))}
    </dl>
  );
}

/** What changed in one part. Texts that differ and can look the same are marked where they do. */
function Changed({ difference }: { difference: Difference }) {
  if ("before" in difference) {
    const exact = lookAlikes([difference.before], [difference.after]);
    return (
      <div className="grid gap-2">
        <Side change="removed" word="Before">
          <VisibleText text={difference.before} exact={exact.get(difference.before)} />
        </Side>
        <Side change="added" word="After">
          <VisibleText text={difference.after} exact={exact.get(difference.after)} />
        </Side>
      </div>
    );
  }
  if ("grants" in difference) {
    const { removed, added } = difference.grants;
    const [before, after] = [removed, added].map((grants) => grants.flatMap(({ value }) => value ?? []));
    const exact = lookAlikes(before, after);
    return (
      <ListChanged
        change={difference.grants}
        show={(grants) => <GrantList operator={WHOEVER_SIGNS} choice={null} grants={grants} exact={exact} />}
      />
    );
  }
  const exact = lookAlikes(difference.directives.removed, difference.directives.added);
  return (
    <ListChanged
      change={difference.directives}
      show={(directives) => <DirectiveList directives={directives} exact={exact} />}
    />
  );
}

function ListChanged<Item>({
  change: { removed, added, reordered, previousOrder },
  show,
}: {
  change: ListChange<Item>;
  show: (items: Item[]) => ReactNode;
}) {
  return (
    <div className="grid gap-2">
      {removed.length > 0 && (
        <Side change="removed" word="Removed">
          {show(removed)}
        </Side>
      )}
      {added.length > 0 && (
        <Side change="added" word="Added">
          {show(added)}
        </Side>
      )}
      {previousOrder && (
        <Side change="other" word="Current order">
          {show(previousOrder)}
        </Side>
      )}
      {reordered && (
        <Side change="other" word="New order">
          {show(reordered)}
        </Side>
      )}
    </div>
  );
}

const SIDES = {
  removed: "border-destructive bg-danger-muted",
  added: "border-success bg-success-muted",
  other: "border-info bg-info-muted",
} as const;

/** One side of a change. Its word says which, and the colour repeats it. */
function Side({ change, word, children }: { change: keyof typeof SIDES; word: string; children: ReactNode }) {
  return (
    <div className={`text-foreground rounded-sm border-l-2 px-3 py-1.5 ${SIDES[change]}`}>
      <span className="text-sm font-medium">{word}</span>
      <div className="min-w-0 wrap-anywhere">{children}</div>
    </div>
  );
}
