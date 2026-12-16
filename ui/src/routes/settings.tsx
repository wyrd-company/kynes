import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { PlusIcon, RotateCwIcon, XIcon } from "lucide-react";
import { useEffect, useState } from "react";
import { toast } from "sonner";
import { Field, FieldError } from "@/components/field";
import { PageHeading, Section } from "@/components/page";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { ApiError, api, describeError } from "@/lib/api";
import { grantNamesQuery } from "@/lib/queries";
import { sentence } from "@/lib/token-form";

const NAME = /^[a-z0-9][a-z0-9-]*$/;

/** Why `name` cannot be added to `names`, or nothing when it can. */
export function grantNameError(name: string, names: string[]): string | undefined {
  if (!name) return "Type a grant name.";
  if (!NAME.test(name))
    return "A grant name uses lower-case letters, digits and hyphens, and starts with a letter or a digit.";
  if (name === "operator")
    return "The operator choice is set on each token, so operator is not offered as a grant name.";
  if (names.includes(name)) return `${name} is already on the list.`;
  return undefined;
}

/** The shared list of grant names offered in the new-token form. */
export function SettingsView() {
  const names = useQuery(grantNamesQuery);
  return (
    <>
      <PageHeading title="Settings" />
      <Section
        title="Grant names"
        description={
          <p>
            The names offered for grant rows in the new-token form. Every operator shares this list. A name that is not
            on it can still be typed in the form.
          </p>
        }
      >
        {names.isPending ? (
          <div role="status" aria-busy="true" aria-label="Loading grant names" className="flex gap-2">
            <div className="bg-muted h-9 w-24 animate-pulse rounded-md" />
            <div className="bg-muted h-9 w-24 animate-pulse rounded-md" />
          </div>
        ) : names.isError ? (
          <Alert variant="destructive">
            <AlertTitle>The grant names could not be loaded</AlertTitle>
            <AlertDescription>
              <p>{describeError(names.error)}</p>
              <Button variant="outline" size="sm" className="mt-2" onClick={() => names.refetch()}>
                <RotateCwIcon aria-hidden />
                Try again
              </Button>
            </AlertDescription>
          </Alert>
        ) : (
          <GrantNamesEditor saved={names.data} />
        )}
      </Section>
    </>
  );
}

function GrantNamesEditor({ saved }: { saved: string[] }) {
  const queryClient = useQueryClient();
  const [draft, setDraft] = useState(saved);
  const [adding, setAdding] = useState("");
  const [addError, setAddError] = useState<string>();
  const [saveError, setSaveError] = useState<{ index?: number; message: string }>();
  const changed = JSON.stringify(draft) !== JSON.stringify(saved);

  // Another operator's save, read on refetch, replaces the list when there is nothing unsaved here.
  // biome-ignore lint/correctness/useExhaustiveDependencies: only a new saved list replaces the draft.
  useEffect(() => {
    if (!changed) setDraft(saved);
  }, [saved]);

  const save = useMutation({
    mutationFn: api.setGrantNames,
    onSuccess: (stored) => {
      queryClient.setQueryData(grantNamesQuery.queryKey, stored);
      setDraft(stored);
      setSaveError(undefined);
      toast.success("Saved the grant names.");
    },
    onError: (error) => {
      if (error instanceof ApiError && error.code === "invalid-request") {
        const index = /^names\[(\d+)\]/.exec(error.field ?? "")?.[1];
        setSaveError({ index: index === undefined ? undefined : Number(index), message: sentence(error.message) });
      } else {
        setSaveError({ message: describeError(error) });
      }
    },
  });

  function add(event: React.FormEvent) {
    event.preventDefault();
    const name = adding.trim();
    const error = grantNameError(name, draft);
    setAddError(error);
    if (error) return;
    setDraft([...draft, name]);
    setAdding("");
  }

  return (
    <div className="flex flex-col gap-6">
      {draft.length === 0 ? (
        <p className="text-muted-foreground">No names are offered. Operators type each grant name in the form.</p>
      ) : (
        <ul aria-label="Grant names" className="flex flex-wrap gap-2">
          {draft.map((name, index) => (
            <li key={name}>
              <span
                className={
                  saveError?.index === index
                    ? "border-destructive inline-flex h-9 items-center gap-1 rounded-md border pl-3 font-mono text-sm"
                    : "bg-muted inline-flex h-9 items-center gap-1 rounded-md border pl-3 font-mono text-sm"
                }
              >
                {name}
                <Button
                  type="button"
                  variant="ghost"
                  size="icon"
                  className="size-9"
                  aria-label={`Remove ${name}`}
                  onClick={() => {
                    setDraft(draft.filter((other) => other !== name));
                    setSaveError(undefined);
                  }}
                >
                  <XIcon aria-hidden />
                </Button>
              </span>
              {saveError?.index === index && <FieldError error={saveError.message} />}
            </li>
          ))}
        </ul>
      )}
      <form noValidate onSubmit={add} className="flex max-w-md items-start gap-2">
        <Field label="Add a name" error={addError} className="flex-1">
          {(control) => (
            <Input
              {...control}
              value={adding}
              autoComplete="off"
              spellCheck={false}
              className="font-mono"
              placeholder="review"
              onChange={(event) => {
                setAdding(event.target.value);
                setAddError(undefined);
              }}
            />
          )}
        </Field>
        <Button type="submit" variant="outline" className="mt-6">
          <PlusIcon aria-hidden />
          Add
        </Button>
      </form>
      {saveError && saveError.index === undefined && (
        <Alert variant="destructive">
          <AlertTitle>The grant names were not saved</AlertTitle>
          <AlertDescription>
            <p>{saveError.message}</p>
          </AlertDescription>
        </Alert>
      )}
      <div className="flex flex-wrap items-center gap-3 border-t pt-4">
        <Button onClick={() => save.mutate(draft)} disabled={!changed || save.isPending}>
          {save.isPending ? "Saving…" : "Save grant names"}
        </Button>
        {changed && (
          <>
            <Button variant="ghost" onClick={() => setDraft(saved)} disabled={save.isPending}>
              Discard changes
            </Button>
            <p role="status" className="text-warning text-sm">
              Unsaved changes
            </p>
          </>
        )}
      </div>
    </div>
  );
}
