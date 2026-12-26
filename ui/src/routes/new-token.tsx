import { useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useState } from "react";
import { LoadedNow } from "@/components/loaded-now";
import { PageHeading } from "@/components/page";
import { SaveAsTemplate } from "@/components/save-as-template";
import { Signed, TokenEditor } from "@/components/token-editor";
import { api, type Template, type TokenEntry } from "@/lib/api";
import { templateQuery, tokensQuery, useMe } from "@/lib/queries";
import { emptyForm, type TokenForm } from "@/lib/token-form";

/** One form that creates a token: fill it in, or start from the template with the id `template`, preview what will be signed, sign it, and copy the token. */
export function NewTokenView({ template }: { template?: string }) {
  if (template === undefined) return <NewToken />;
  return (
    <LoadedNow
      query={templateQuery(template)}
      title="New token"
      missing={{
        title: "Template not found",
        text: "It has been deleted, or you cannot see it.",
        action: <Link to="/tokens/new">Start blank</Link>,
      }}
    >
      {(found) => <NewToken template={found} />}
    </LoadedNow>
  );
}

function NewToken({ template }: { template?: Template }) {
  const [start, setStart] = useState<{ form: TokenForm; template?: Template }>(() => ({ form: emptyForm(), template }));
  const [saving, setSaving] = useState<TokenForm | null>(null);
  const [signed, setSigned] = useState<TokenEntry | null>(null);
  const me = useMe();
  const queryClient = useQueryClient();

  function startAgain() {
    setSigned(null);
    setStart({ form: emptyForm() });
  }

  if (saving) return <SaveAsTemplate form={saving} back="Back to the token" onDone={() => setSaving(null)} />;

  if (signed) return <Signed entry={signed} operator={me.data?.operator ?? ""} onAnother={startAgain} />;

  return (
    <>
      <PageHeading title="New token" />
      <TokenEditor
        initialForm={start.form}
        initialTemplate={start.template}
        offersTemplates
        onSaveAsTemplate={(form) => {
          setStart({ form });
          setSaving(form);
        }}
        intro={
          <p>
            A token grants one thread, workflow or run your authority to do what it names, under the directives you
            give. You see exactly what you sign before you sign it.
          </p>
        }
        signFn={api.createToken}
        onSigned={(entry) => {
          setSigned(entry);
          void queryClient.invalidateQueries({ queryKey: ["tokens"] });
          queryClient.setQueryData(tokensQuery("live").queryKey, (old: TokenEntry[] | undefined) =>
            old ? [entry, ...old] : old,
          );
        }}
      />
    </>
  );
}
