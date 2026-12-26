import { SourceMark } from "@/components/source-mark";
import { VisibleText } from "@/components/visible-text";
import type { OperatorChoice, TermsGrant } from "@/lib/api";
import type { Stretch } from "@/lib/visible";

/** The grants of a token or a template, the operator choice first, each saying whether it is delegable in words. */
export function GrantList({
  operator,
  choice,
  grants,
  exact,
  supplied,
}: {
  operator: string;
  choice: OperatorChoice | null;
  grants: TermsGrant[];
  /** The values that are beside one that can look the same, and where they differ. */
  exact?: Map<string, Stretch>;
  supplied?: ReadonlySet<string>;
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
              <VisibleText text={grant.value} exact={exact?.get(grant.value)} />
            )}
          </span>
          <span className={grant.delegable ? "text-success text-sm font-medium" : "text-muted-foreground text-sm"}>
            {grant.delegable ? "delegable" : "not delegable"}
          </span>
          {supplied?.has(choice && index === 0 ? "operator-choice" : `grants[${index - Number(Boolean(choice))}]`) ? (
            <SourceMark source="agent" />
          ) : supplied?.has(`grants[${index - Number(Boolean(choice))}].value`) ? (
            <SourceMark source="agent" label="Value from agent" />
          ) : null}
        </li>
      ))}
    </ul>
  );
}

export function DirectiveList({
  directives,
  exact,
  supplied,
}: {
  directives: string[];
  exact?: Map<string, Stretch>;
  supplied?: ReadonlySet<string>;
}) {
  if (directives.length === 0) return null;
  return (
    <ul className="flex list-disc flex-col gap-1 pl-5 text-sm">
      {directives.map((directive, index) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: a token's directives never reorder, and two may be the same.
        <li key={index}>
          <VisibleText text={directive} multiline exact={exact?.get(directive)} />
          {supplied?.has(`directives[${index}]`) && <SourceMark source="agent" />}
        </li>
      ))}
    </ul>
  );
}
