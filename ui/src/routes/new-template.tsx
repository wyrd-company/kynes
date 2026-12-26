import { Link, useNavigate } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { BackLink } from "@/components/back-link";
import { LoadedNow } from "@/components/loaded-now";
import { PageHeading } from "@/components/page";
import { NewTemplateEditor } from "@/components/save-as-template";
import { tokenQuery } from "@/lib/queries";
import { emptyTemplateForm, formFromToken, type TemplateForm } from "@/lib/template-form";

/** A new template, blank or with what the operator's token with the id `token` holds. */
export function NewTemplateView({ token }: { token?: string }) {
  if (token === undefined)
    return (
      <NewTemplate initialForm={emptyTemplateForm()}>
        <p>
          A template saves what a token grants, so you can start the next one from it. It grants nothing by itself:
          every token made from it is signed on its own.
        </p>
      </NewTemplate>
    );
  return (
    <LoadedNow
      query={tokenQuery(token)}
      title="New template"
      missing={{
        title: "Token not found",
        text: "You have no token with that id.",
        action: <Link to="/tokens">See your tokens</Link>,
      }}
    >
      {(found) => (
        <NewTemplate initialForm={formFromToken(found)}>
          <p>
            The template keeps what the token holds, except who it is for. Empty the values that vary. The token stays
            as it is.
          </p>
        </NewTemplate>
      )}
    </LoadedNow>
  );
}

function NewTemplate({ initialForm, children }: { initialForm: TemplateForm; children: ReactNode }) {
  const navigate = useNavigate();
  return (
    <>
      <BackLink to="/templates">Back to templates</BackLink>
      <PageHeading title="New template" />
      <NewTemplateEditor
        initialForm={initialForm}
        intro={children}
        onSaved={({ id }) => void navigate({ to: "/templates/$id", params: { id } })}
      />
    </>
  );
}
