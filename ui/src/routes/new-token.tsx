import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { PageHeading } from "@/components/page";
import { Signed, TokenEditor } from "@/components/token-editor";
import { api, type TokenEntry } from "@/lib/api";
import { tokensQuery, useMe } from "@/lib/queries";
import { emptyForm } from "@/lib/token-form";

/** One form that creates a token: fill it in, preview what will be signed, sign it, and copy the token. */
export function NewTokenView() {
  const [formKey, setFormKey] = useState(0);
  const [signed, setSigned] = useState<TokenEntry | null>(null);
  const me = useMe();
  const queryClient = useQueryClient();

  function startAgain() {
    setSigned(null);
    setFormKey((count) => count + 1);
  }

  if (signed) return <Signed entry={signed} operator={me.data?.operator ?? ""} onAnother={startAgain} />;

  return (
    <>
      <PageHeading title="New token" />
      <TokenEditor
        key={formKey}
        initialForm={emptyForm()}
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
