import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { KeyRoundIcon } from "lucide-react";
import { toast } from "sonner";
import { CopyButton } from "@/components/copy-button";
import { PageHeading, Section } from "@/components/page";
import { Button } from "@/components/ui/button";
import { api, describeError, type Me } from "@/lib/api";
import { meQuery, useMe } from "@/lib/queries";

/** The operator's signing key: its public half, or the one button that creates the keypair. */
export function KeyView() {
  const me = useMe();
  return (
    <>
      <PageHeading title="Key" />
      {me.data && (me.data["has-keypair"] && me.data["public-key"] ? <PublicKey me={me.data} /> : <CreateKeypair />)}
    </>
  );
}

function PublicKey({ me }: { me: Me }) {
  const key = me["public-key"] ?? "";
  return (
    <Section
      title="Your public key"
      description={
        <p>
          Tokens you issue are signed with your private key, which stays in Kynes's key store. Anyone can check them
          with this public key, which Kynes publishes without sign-in at{" "}
          <code className="font-mono text-sm">/api/public/operators/{me.operator}</code>.
        </p>
      }
    >
      <div className="flex flex-wrap items-center gap-3">
        <code data-testid="public-key" className="bg-muted rounded-md border px-3 py-2 font-mono text-sm break-all">
          {key}
        </code>
        <CopyButton value={key} label="public key" />
      </div>
    </Section>
  );
}

function CreateKeypair() {
  const queryClient = useQueryClient();
  const create = useMutation({
    mutationFn: api.createKeypair,
    onSuccess: (operator) => {
      queryClient.setQueryData(meQuery.queryKey, (me) =>
        me ? { ...me, "has-keypair": true, "public-key": operator["public-key"] } : me,
      );
      toast.success("Your keypair was created.");
    },
    onError: (error) => {
      // Another tab created it first: show it.
      void queryClient.invalidateQueries({ queryKey: meQuery.queryKey });
      toast.error(describeError(error), { duration: Infinity });
    },
  });
  return (
    <Section
      title="You have no signing key yet"
      description={
        <p>
          Create your keypair before you issue a token. Kynes keeps the private key in its key store and never shows it;
          you and anyone else can see the public key, which checks the tokens you sign. You have one keypair, and it
          cannot be replaced in this version.
        </p>
      }
    >
      <div className="flex flex-wrap items-center gap-4">
        <Button onClick={() => create.mutate()} disabled={create.isPending}>
          <KeyRoundIcon aria-hidden />
          {create.isPending ? "Creating keypair…" : "Create keypair"}
        </Button>
        <Link to="/tokens" className="text-primary text-sm underline-offset-4 hover:underline">
          Back to tokens
        </Link>
      </div>
    </Section>
  );
}
