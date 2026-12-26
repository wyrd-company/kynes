import { VisibleText } from "@/components/visible-text";
import type { OperatorChoice, TermsGrant } from "@/lib/api";

/** The grants of a token or a template, the operator choice first, each saying whether it is delegable in words. */
export function GrantList({
  operator,
  choice,
  grants,
}: {
  operator: string;
  choice: OperatorChoice | null;
  grants: TermsGrant[];
}) {
  const rows = [...(choice ? [{ name: "operator", value: operator, delegable: choice.delegable }] : []), ...grants];
  if (rows.length === 0) return <p className="text-muted-foreground text-sm">No grants</p>;
  return (
    <ul className="flex flex-col gap-1 text-sm">
      {rows.map((grant, index) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: a token's grants never reorder, and two may share a name.
        <li key={index} className="flex flex-wrap items-baseline gap-x-2">
          <span className="font-mono">
            <span className="font-semibold">{grant.name}</span>
            <span className="text-muted-foreground"> = </span>
            {grant.value === null ? (
              <span className="font-sans italic">left blank</span>
            ) : (
              <VisibleText text={grant.value} />
            )}
          </span>
          <span className={grant.delegable ? "text-success text-xs font-medium" : "text-muted-foreground text-xs"}>
            {grant.delegable ? "delegable" : "not delegable"}
          </span>
        </li>
      ))}
    </ul>
  );
}

export function DirectiveList({ directives }: { directives: string[] }) {
  if (directives.length === 0) return null;
  return (
    <ul className="flex list-disc flex-col gap-1 pl-5 text-sm">
      {directives.map((directive, index) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: a token's directives never reorder, and two may be the same.
        <li key={index}>
          <VisibleText text={directive} multiline />
        </li>
      ))}
    </ul>
  );
}
