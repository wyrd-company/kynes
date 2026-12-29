import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { CircleAlertIcon, PlusIcon } from "lucide-react";
import { type FocusEvent, useId, useState } from "react";
import { toast } from "sonner";
import { BackLink } from "@/components/back-link";
import { Field } from "@/components/field";
import { PageHeading, Section } from "@/components/page";
import { SteadyLabel } from "@/components/steady-label";
import { Hidden, useFieldErrors } from "@/components/terms-fields";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { RadioGroup, RadioGroupItem } from "@/components/ui/radio-group";
import { Textarea } from "@/components/ui/textarea";
import { VisibleText } from "@/components/visible-text";
import { api, describeError } from "@/lib/api";
import { CA_FIELDS, type CaForm, caErrors, caRefusal, emptyCaForm, toNewCa } from "@/lib/client-form";
import { clientCasQuery } from "@/lib/queries";
import { useStillHere } from "@/lib/still-here";

const SOURCES = [
  { value: "pasted", label: "Paste its public key" },
  { value: "url", label: "Fetch it from a URL" },
] as const;

/** The form that trusts a certificate authority. */
export function AddCaView() {
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  const here = useStillHere();
  const sourceId = useId();
  const [form, setForm] = useState(emptyCaForm);
  const { errors, register, show, left, changing } = useFieldErrors();

  const add = useMutation({
    mutationFn: (sent: CaForm) => api.addClientCa(toNewCa(sent)),
    onSuccess: async (ca) => {
      await queryClient.invalidateQueries({ queryKey: clientCasQuery.queryKey });
      toast.success(
        <span>
          Kynes now trusts <VisibleText text={ca.label} />.
        </span>,
      );
      if (here.current) await navigate({ to: "/clients" });
    },
    onError: (error, sent) => {
      if (here.current) show(caRefusal(error, sent), CA_FIELDS);
      else toast.error(`The CA was not added. ${describeError(error)}`, { duration: Infinity });
    },
  });

  function update(change: Partial<CaForm>, ...keys: string[]) {
    setForm({ ...form, ...change });
    changing(...keys);
  }
  const onLeave = (key: string) => (event: FocusEvent) => left(key, event, caErrors(form));

  function onSubmit(event: React.FormEvent) {
    event.preventDefault();
    if (add.isPending || show(caErrors(form), CA_FIELDS)) return;
    add.mutate(form);
  }

  return (
    <>
      <BackLink to="/clients">Back to clients</BackLink>
      <PageHeading title="Add CA" />
      <form noValidate onSubmit={onSubmit}>
        <fieldset disabled={add.isPending} className="flex min-w-0 flex-col gap-6">
          <Section
            description={
              <p>
                A client that signs with a certificate from this CA can submit requests under the name in its
                certificate, and nobody approves its key.
              </p>
            }
          >
            <div className="grid max-w-3xl gap-6">
              <Field label="Label" error={errors.label}>
                {(control) => (
                  <Input
                    {...control}
                    ref={register("label")}
                    value={form.label}
                    autoComplete="off"
                    placeholder="Workspace SSH CA"
                    onChange={(event) => update({ label: event.target.value }, "label")}
                    onBlur={onLeave("label")}
                  />
                )}
              </Field>
              <Hidden text={form.label} />
              <fieldset>
                <legend id={sourceId} className="mb-3 text-sm font-medium">
                  Public key
                </legend>
                <RadioGroup
                  aria-labelledby={sourceId}
                  value={form.source}
                  onValueChange={(source) => update({ source: source as CaForm["source"] }, "publicKey", "url")}
                  className="flex flex-wrap gap-2"
                >
                  {SOURCES.map(({ value, label }) => (
                    <Label
                      key={value}
                      htmlFor={`${sourceId}-${value}`}
                      className="has-[[data-state=checked]]:border-primary has-[[data-state=checked]]:bg-accent bg-card flex h-10 cursor-pointer items-center gap-2 rounded-md border px-3 text-base font-normal"
                    >
                      <RadioGroupItem id={`${sourceId}-${value}`} value={value} />
                      {label}
                    </Label>
                  ))}
                </RadioGroup>
              </fieldset>
              {form.source === "pasted" ? (
                <Field
                  label="OpenSSH public key"
                  hint="One line: the key's type and the key in base64."
                  error={errors.publicKey}
                >
                  {(control) => (
                    <Textarea
                      {...control}
                      ref={register("publicKey")}
                      value={form.publicKey}
                      autoComplete="off"
                      spellCheck={false}
                      className="font-mono break-all"
                      placeholder="ssh-ed25519 AAAA…"
                      onChange={(event) => update({ publicKey: event.target.value }, "publicKey")}
                      onBlur={onLeave("publicKey")}
                    />
                  )}
                </Field>
              ) : (
                <div className="grid gap-4">
                  <Field label="HTTPS URL" hint="It answers with one OpenSSH public key." error={errors.url}>
                    {(control) => (
                      <Input
                        {...control}
                        ref={register("url")}
                        type="url"
                        value={form.url}
                        autoComplete="off"
                        spellCheck={false}
                        className="font-mono"
                        placeholder="https://bao.example.com/v1/ssh/public_key"
                        onChange={(event) => update({ url: event.target.value }, "url")}
                        onBlur={onLeave("url")}
                      />
                    )}
                  </Field>
                  <Alert variant="warning">
                    <CircleAlertIcon aria-hidden />
                    <AlertTitle className="line-clamp-none">Trusting a URL accepts future keys</AlertTitle>
                    <AlertDescription>
                      <p>
                        Kynes fetches the key again when it meets a certificate from a key it does not know. Whoever can
                        change what this URL serves can replace the key, and no operator is asked.
                      </p>
                    </AlertDescription>
                  </Alert>
                </div>
              )}
              <Field
                label="Allowed principals (optional)"
                hint="The only client names its certificates may give, one on each line. Leave it empty to allow any."
                error={errors.principals}
              >
                {(control) => (
                  <Textarea
                    {...control}
                    ref={register("principals")}
                    value={form.principals}
                    autoComplete="off"
                    autoCapitalize="none"
                    spellCheck={false}
                    className="font-mono"
                    placeholder="build-box"
                    onChange={(event) => update({ principals: event.target.value }, "principals")}
                    onBlur={onLeave("principals")}
                  />
                )}
              </Field>
            </div>
          </Section>
          {errors.form && (
            <div ref={register("form")} tabIndex={-1} className="outline-none">
              <Alert variant="destructive">
                <CircleAlertIcon aria-hidden />
                <AlertTitle>The CA was not added</AlertTitle>
                <AlertDescription>
                  <p>{errors.form}</p>
                </AlertDescription>
              </Alert>
            </div>
          )}
          <div>
            <Button type="submit">
              <SteadyLabel
                icon={<PlusIcon aria-hidden />}
                labels={["Add CA", "Adding…"]}
                shown={add.isPending ? "Adding…" : "Add CA"}
              />
            </Button>
          </div>
        </fieldset>
      </form>
    </>
  );
}
