import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { PlusIcon, RotateCwIcon } from "lucide-react";
import { useId } from "react";
import { PageHeading } from "@/components/page";
import { RevisedBy, WHOEVER_SIGNS } from "@/components/template-contents";
import { DirectiveList, GrantList } from "@/components/token-contents";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { VisibleText } from "@/components/visible-text";
import { describeError, type Template, type TemplateScope } from "@/lib/api";
import { templatesQuery, useMe } from "@/lib/queries";
import { lifetimeText, templateName } from "@/lib/template-form";

/** The operator's templates and the team's. */
export function TemplatesView() {
  const templates = useQuery(templatesQuery);
  const me = useMe();
  return (
    <>
      <PageHeading title="Templates">
        <NewTemplateButton />
      </PageHeading>
      {templates.isPending ? (
        <ListSkeleton />
      ) : templates.isError ? (
        <Alert variant="destructive">
          <AlertTitle>The templates could not be loaded</AlertTitle>
          <AlertDescription>
            <p>{describeError(templates.error)}</p>
            <Button variant="outline" size="sm" className="mt-2" onClick={() => templates.refetch()}>
              <RotateCwIcon aria-hidden />
              Try again
            </Button>
          </AlertDescription>
        </Alert>
      ) : templates.data.length === 0 ? (
        <EmptyList />
      ) : (
        <div className="flex flex-col gap-8">
          {(["team", "personal"] as const).map((scope) => (
            <ScopeList
              key={scope}
              scope={scope}
              templates={templates.data.filter((template) => template.scope === scope)}
              operator={me.data?.operator ?? ""}
            />
          ))}
        </div>
      )}
    </>
  );
}

function NewTemplateButton() {
  return (
    <Button asChild>
      <Link to="/templates/new">
        <PlusIcon aria-hidden />
        New template
      </Link>
    </Button>
  );
}

function EmptyList() {
  return (
    <div className="bg-card rounded-lg border px-6 py-10 text-center">
      <h2 className="text-lg font-semibold">No templates yet</h2>
      <p className="text-muted-foreground mx-auto mt-1 mb-4 max-w-prose">
        A template saves what a token grants, with what varies left blank, so you do not fill the same form in again.
        You can also save one from a token.
      </p>
      <NewTemplateButton />
    </div>
  );
}

function ListSkeleton() {
  return (
    <div role="status" aria-busy="true" aria-label="Loading templates" className="bg-card divide-y rounded-lg border">
      {[0, 1, 2].map((row) => (
        <div key={row} className="grid gap-3 p-4 md:grid-cols-[minmax(0,14rem)_minmax(0,1fr)_12rem_auto]">
          <div className="bg-muted h-5 w-40 animate-pulse rounded" />
          <div className="bg-muted h-5 w-64 animate-pulse rounded" />
          <div className="bg-muted h-5 w-32 animate-pulse rounded" />
          <div className="bg-muted h-8 w-24 animate-pulse rounded" />
        </div>
      ))}
    </div>
  );
}

const TITLES = { team: "Team templates", personal: "Your templates" } as const;
const WHO_SEES = {
  team: "Every operator can read, change and delete these, and every authenticated client can read them.",
  personal: "Only you can see these.",
} as const;
const NONE = { team: "The team has no templates.", personal: "You have no templates of your own." } as const;

function ScopeList({ scope, templates, operator }: { scope: TemplateScope; templates: Template[]; operator: string }) {
  const id = useId();
  return (
    <section aria-labelledby={id}>
      <h2 id={id} className="text-lg font-semibold">
        {TITLES[scope]}
      </h2>
      <p className="text-muted-foreground mb-3 text-sm">{templates.length === 0 ? NONE[scope] : WHO_SEES[scope]}</p>
      {templates.length > 0 && (
        <ul aria-labelledby={id} className="bg-card divide-y rounded-lg border">
          {templates.map((template) => (
            <TemplateItem key={template.id} template={template} operator={operator} />
          ))}
        </ul>
      )}
    </section>
  );
}

function TemplateItem({ template, operator }: { template: Template; operator: string }) {
  const headingId = useId();
  return (
    <li
      aria-labelledby={headingId}
      className="grid gap-x-6 wrap-anywhere gap-y-3 p-4 md:grid-cols-[minmax(0,14rem)_minmax(0,1fr)_12rem_auto]"
    >
      <div className="min-w-0">
        <h3 id={headingId} className="font-mono font-semibold">
          {templateName(template, operator)}
        </h3>
        <p className="text-muted-foreground mt-0.5 text-sm">
          <VisibleText text={template.label} />
        </p>
      </div>
      <div className="flex min-w-0 flex-col gap-2">
        <GrantList operator={WHOEVER_SIGNS} choice={template["operator-choice"]} grants={template.grants} />
        <DirectiveList directives={template.directives} />
      </div>
      <div className="text-sm">
        <p>Revision {template.revision}</p>
        <p className="text-muted-foreground">
          <RevisedBy revision={template} />
        </p>
        <p className="text-muted-foreground">{lifetimeText(template)}</p>
      </div>
      <div className="flex flex-wrap items-start gap-2 md:justify-end">
        <Button asChild variant="outline" size="sm">
          <Link to="/tokens/new" search={{ template: template.id }}>
            New token
          </Link>
        </Button>
        <Button asChild variant="outline" size="sm">
          <Link to="/templates/$id" params={{ id: template.id }}>
            Open
          </Link>
        </Button>
      </div>
    </li>
  );
}
